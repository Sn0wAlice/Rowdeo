//! The SQL behind the dashboard of a table.

use rowdeo_core::{
    Exploration, ExploreQuery, Filters, Result,
    explore::{
        BINS, DAY, Explored, LONGEST, MONDAY, MONTHS, Measure, SECONDS, Scope, VALUES, WEEK, pairs,
        step,
    },
    filter::Subject,
};
use rusqlite::types::Value;

use crate::{
    Connection, introspect,
    introspect::Table,
    script,
    value::{self, Affinity},
};

/// Up to this many rows and bytes, the whole table is read.
const WHOLE_ROWS: u32 = 1_000_000;
const WHOLE_BYTES: i64 = 512 << 20;
/// Otherwise, this many.
const SOME_ROWS: u32 = 100_000;
/// Where each row read counts, and each column reads them again.
const BILLED_ROWS: u32 = 10_000;

pub async fn plan(
    connection: &mut dyn Connection,
    relation: &str,
    query: &ExploreQuery,
) -> Result<Exploration> {
    let table = introspect::table(connection, relation).await?;
    let columns = columns(connection, &table).await?;
    let (scope, total) = scope(connection, &table, query.whole).await?;
    let mut from = format!("{}{}", table.name, query.condition());
    if let Scope::First { rows } = scope {
        // The same rows for all columns, whatever indexes there are.
        if !table.order.is_empty() {
            from.push_str(&format!(" ORDER BY {}", table.order.join(", ")));
        }
        from.push_str(&format!(" LIMIT {rows}"));
    }
    let narrow = query.narrow();
    let mut statements: Vec<_> = columns
        .iter()
        .map(|column| statement(column, &table.column(&column.name), &from, &narrow))
        .collect();
    statements.extend(correlation(&columns, &table, &from));
    Ok(Exploration {
        scope,
        total,
        columns,
        statements,
    })
}

/// For the filters of the columns.
pub async fn filters(connection: &mut dyn Connection, relation: &str) -> Result<Filters> {
    let table = introspect::table(connection, relation).await?;
    let subject = |column| {
        let Explored {
            name,
            type_name,
            measure,
        } = column;
        let mut expression = table.column(&name);
        if measure == Measure::Time {
            // As `datetime` reads them: the text of a date has many forms.
            expression = format!("datetime({expression})");
        }
        Subject::new(name, measure, expression, type_name)
    };
    let columns = columns(connection, &table).await?;
    Ok(Filters {
        subjects: columns.into_iter().map(subject).collect(),
        // In UTC, like CURRENT_TIMESTAMP.
        day: Some(|days| match days {
            0 => "date('now')".into(),
            days => format!("date('now', '{days} days')"),
        }),
        values: Some(script::values),
    })
}

/// The type of a column does not say what is in it, and there is none for dates: its first values do.
async fn columns(connection: &mut dyn Connection, table: &Table) -> Result<Vec<Explored>> {
    let look = |column: &introspect::Column| {
        let v = table.column(&column.name);
        let all = |condition: &str| format!("min(CASE WHEN {v} IS NOT NULL THEN {condition} END)");
        format!(
            "CASE WHEN {} THEN 'number' WHEN {} THEN 'time' WHEN {} THEN 'blob'
            WHEN count({v}) > 0 THEN 'value' END",
            all(&format!("typeof({v}) IN ('integer', 'real')")),
            all(&format!(
                "typeof({v}) = 'text' AND datetime({v}) IS NOT NULL
                AND {v} GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]*'"
            )),
            all(&format!("typeof({v}) = 'blob'")),
        )
    };
    let looks: Vec<_> = table.columns.iter().map(look).collect();
    let sql = format!(
        "SELECT {} FROM (SELECT * FROM {} LIMIT 1000)",
        looks.join(", "),
        table.name
    );
    let found = connection.query(&sql, vec![]).await?;
    let explored = |(column, found): (&introspect::Column, &Value)| {
        let declared = column.type_name.to_ascii_uppercase();
        let measure = match (value::text(found).as_deref(), column.affinity) {
            _ if declared.contains("JSON") => Measure::Other,
            (Some("number"), _) | (None, Affinity::Number) if !declared.contains("BOOL") => {
                Measure::Number
            }
            (Some("time"), _) => Measure::Time,
            (Some("blob"), _) | (None, Affinity::None) => Measure::Other,
            _ => Measure::Value,
        };
        Explored {
            name: column.name.clone(),
            type_name: column.type_name.clone(),
            measure,
        }
    };
    let found = found.first().into_iter().flatten();
    Ok(table.columns.iter().zip(found).map(explored).collect())
}

/// SQLite keeps no count of the rows: they are counted, up to the most that would all be read.
// ponytail: the first rows rather than a sample, which SQLite cannot draw. Picking row numbers at
// random would do for the tables whose numbers have no gaps.
async fn scope(
    connection: &mut dyn Connection,
    table: &Table,
    whole: bool,
) -> Result<(Scope, Option<u64>)> {
    let some = if connection.is_billed() {
        BILLED_ROWS
    } else {
        SOME_ROWS
    };
    let first = Scope::First { rows: some.into() };
    // A view can take long to count, and what is behind a virtual table is unknown.
    if whole || table.order.is_empty() {
        return Ok((if whole { Scope::Whole } else { first }, None));
    }
    // That of the file: SQLite does not tell the size of each table.
    let sql = "SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()";
    let most = if connection.is_billed() {
        BILLED_ROWS
    } else if number(connection, sql).await? <= WHOLE_BYTES {
        WHOLE_ROWS
    } else {
        SOME_ROWS
    };
    let sql = format!(
        "SELECT count(*) FROM (SELECT 1 FROM {} LIMIT {most} + 1)",
        table.name
    );
    let rows = number(connection, &sql).await?;
    Ok(if rows <= i64::from(most) {
        (Scope::Whole, rows.try_into().ok())
    } else {
        (first, None)
    })
}

async fn number(connection: &mut dyn Connection, sql: &str) -> Result<i64> {
    let rows = connection.query(sql, vec![]).await?;
    Ok(match rows.first().map(Vec::as_slice) {
        Some([Value::Integer(number)]) => *number,
        _ => i64::MAX,
    })
}

/// D1 takes five terms at most: beyond, they go in groups.
fn union(mut terms: Vec<String>) -> String {
    while terms.len() > 5 {
        let group = |terms: &[String]| match terms {
            [only] => only.clone(),
            _ => format!("SELECT * FROM ({})", terms.join(" UNION ALL ")),
        };
        terms = terms.chunks(5).map(group).collect();
    }
    terms.join(" UNION ALL ")
}

fn literal(text: String) -> String {
    value::literal(&Value::Text(text))
}

/// The five columns that `Exploration` describes. Everything after `g` works on the groups, so the
/// table is read once.
fn statement(column: &Explored, sql: &str, from: &str, narrow: &str) -> String {
    if column.measure == Measure::Other {
        return format!(
            "WITH c AS (SELECT count(*) AS n, count(v) AS filled FROM (SELECT {sql} AS v FROM {from}))
            SELECT 'rows' AS part, NULL AS value, NULL AS upper, n AS count, NULL AS filter FROM c
            UNION ALL SELECT 'filled', NULL, NULL, filled, NULL FROM c"
        );
    }
    let groups = format!(
        "WITH RECURSIVE g AS MATERIALIZED (
            SELECT v, count(*) AS n FROM (SELECT {sql} AS v FROM {from}) GROUP BY v),
        c AS (SELECT COALESCE(sum(n), 0) AS n, count(v) AS different,
            COALESCE(sum(n) FILTER (WHERE v IS NOT NULL), 0) AS filled FROM g)"
    );
    // `quote` stops at a zero character.
    let mut parts = vec![
        "SELECT 'rows' AS part, NULL AS value, NULL AS upper, n AS count, NULL AS filter FROM c"
            .to_owned(),
        "SELECT 'filled', NULL, NULL, filled, NULL FROM c".into(),
        "SELECT 'distinct', NULL, NULL, different, NULL FROM c".into(),
    ];
    parts.push(format!(
        "SELECT * FROM (SELECT 'value', CASE typeof(v) WHEN 'text' THEN substr(v, 1, {LONGEST})
                WHEN 'blob' THEN quote(substr(v, 1, {LONGEST} / 2)) ELSE v END, NULL, n,
            CASE WHEN length(v) <= {LONGEST} AND (typeof(v) <> 'text' OR instr(v, char(0)) = 0)
                THEN {} || quote(v) END
            FROM g WHERE v IS NOT NULL ORDER BY n DESC, v LIMIT {VALUES})",
        literal(format!("{narrow}{sql} = "))
    ));
    // Each bin of `b` from its lower bound to the next one, empty ones included.
    let every = "i AS (SELECT min(k) AS k, max(k) AS last FROM b GROUP BY NULL
        UNION ALL SELECT k + 1, last FROM i WHERE k < last)";
    match column.measure {
        Measure::Number => {
            // A step is 1, 2, 5 or 10 (`m`) times a power of 10 (`e`). Where it is an integer, all
            // is exact. Elsewhere the bounds are the numbers that their text reads as, so that a
            // filter finds what was counted.
            let whole = "e BETWEEN 0 AND 17";
            let edge = |k: &str| {
                format!(
                    "CASE WHEN {whole} THEN ({k}) * step
                    ELSE CAST((({k}) * m) || 'e' || e AS REAL) END"
                )
            };
            let text = |k: &str| {
                format!(
                    "CASE WHEN {whole} THEN CAST(({k}) * step AS TEXT)
                    WHEN e BETWEEN -15 AND -1 THEN rtrim(rtrim(
                        printf('%.*f', -e, ({k}) * m / CAST('1e' || -e AS REAL)), '0'), '.')
                    ELSE (({k}) * m) || 'e' || e END"
                )
            };
            let (low, high) = (text("k"), text("k + 1"));
            let (from, to) = (
                literal(format!("{narrow}{sql} >= ")),
                literal(format!(" AND {sql} < ")),
            );
            parts.extend([
                "SELECT 'min', min(x), NULL, NULL, NULL FROM f GROUP BY NULL".into(),
                "SELECT 'max', max(x), NULL, NULL, NULL FROM f GROUP BY NULL".into(),
                "SELECT 'mean', sum(x * 1.0 * n) / sum(n), NULL, NULL, NULL FROM f
                    GROUP BY NULL HAVING sum(n) = (SELECT filled FROM c)"
                    .into(),
                format!(
                    "SELECT * FROM (SELECT 'bin', {low}, {high}, COALESCE(b.n, 0),
                    {from} || {low} || {to} || {high}
                    FROM i CROSS JOIN t LEFT JOIN b USING (k) ORDER BY k)"
                ),
            ]);
            format!(
                "{groups},
                f AS (SELECT v AS x, n FROM g
                    WHERE typeof(v) IN ('integer', 'real') AND v BETWEEN -1e300 AND 1e300),
                r AS (SELECT (max(x) - min(x)) / {BINS}.0 AS raw, max(typeof(x) = 'real') AS real FROM f),
                p AS (SELECT raw, real OR raw > 1 AS fine,
                    CAST(substr(printf('%e', raw), instr(printf('%e', raw), 'e') + 1) AS INTEGER) AS e
                    FROM r WHERE raw > 0),
                w AS (SELECT CASE WHEN NOT fine THEN 0 ELSE e END AS e,
                    CASE WHEN NOT fine THEN 1 WHEN raw <= CAST('1e' || e AS REAL) THEN 1
                        WHEN raw <= CAST('2e' || e AS REAL) THEN 2
                        WHEN raw <= CAST('5e' || e AS REAL) THEN 5 ELSE 10 END AS m FROM p),
                t AS MATERIALIZED (SELECT e, m, CASE WHEN {whole} THEN CAST(CAST(m || 'e' || e AS REAL) AS INTEGER)
                    ELSE CAST(m || 'e' || e AS REAL) END AS step FROM w),
                j AS (SELECT x, n, e, m, step,
                    CASE WHEN typeof(x) = 'integer' AND {whole} THEN x / step - (x % step < 0)
                        ELSE CAST(x / step AS INTEGER) - (x < 0) END AS k FROM f CROSS JOIN t),
                b AS MATERIALIZED (SELECT k - (x < {}) + (x >= {}) AS k, sum(n) AS n FROM j GROUP BY 1),
                {every} {}",
                edge("k"),
                edge("k + 1"),
                union(parts),
            )
        }
        Measure::Time => {
            // Compared as `datetime` reads them: the text of a date has many forms.
            let read = format!("datetime({sql})");
            let days: Vec<_> = SECONDS.into_iter().filter(|step| *step >= DAY).collect();
            let edge = |k: &str| {
                format!(
                    "CASE WHEN seconds >= {DAY} THEN date(({k}) * seconds - shift, 'unixepoch')
                    WHEN seconds IS NOT NULL THEN datetime(({k}) * seconds - shift, 'unixepoch')
                    WHEN ({k}) * months < 120000
                        THEN printf('%04d-%02d-01', ({k}) * months / 12, ({k}) * months % 12 + 1) END"
                )
            };
            let (low, high) = (edge("k"), edge("k + 1"));
            let (from, to) = (
                literal(format!("{narrow}{read} >= ")),
                literal(format!(" AND {read} < ")),
            );
            // After the year 9999, there is no bound to write.
            parts.extend([
                "SELECT 'min', min(d), NULL, NULL, NULL FROM f GROUP BY NULL".into(),
                "SELECT 'max', max(d), NULL, NULL, NULL FROM f GROUP BY NULL".into(),
                format!(
                    "SELECT * FROM (SELECT 'bin', {low}, COALESCE({high}, '9999-12-31 23:59:59'),
                    COALESCE(b.n, 0), {from} || quote({low}) || COALESCE({to} || '''' || ({high}) || '''', '')
                    FROM i CROSS JOIN t LEFT JOIN b USING (k) ORDER BY k)"
                ),
            ]);
            format!(
                "{groups},
                f AS MATERIALIZED (SELECT datetime(v) AS d,
                    CAST(strftime('%s', datetime(v)) AS INTEGER) AS x, n
                    FROM g WHERE datetime(v) IS NOT NULL AND datetime(v) >= '0000'),
                r AS (SELECT max(x) - min(x) AS span, min(d LIKE '% 00:00:00') AS daily FROM f),
                p AS (SELECT CASE WHEN daily THEN {} ELSE {} END AS seconds, {} AS months
                    FROM r WHERE span > 0),
                t AS MATERIALIZED (SELECT *, CASE WHEN seconds = {WEEK} THEN {MONDAY} ELSE 0 END AS shift FROM p),
                j AS (SELECT n, CASE WHEN seconds IS NOT NULL THEN x + shift
                    ELSE substr(d, 1, 4) * 12 + substr(d, 6, 2) - 1 END AS at,
                    COALESCE(seconds, months) AS width FROM f CROSS JOIN t),
                b AS MATERIALIZED (SELECT at / width - (at % width < 0) AS k, sum(n) AS n FROM j GROUP BY 1),
                {every} {}",
                step("span", &days, 1),
                step("span", &SECONDS, 1),
                step("span", &MONTHS, 30 * DAY),
                union(parts),
            )
        }
        Measure::Value | Measure::Other => format!("{groups} {}", union(parts)),
    }
}

/// The two columns that move together the most. SQLite has no function for that.
fn correlation(columns: &[Explored], table: &Table, from: &str) -> Option<String> {
    let pairs = pairs(columns);
    let mut used: Vec<_> = pairs.iter().flat_map(|(a, b)| [*a, *b]).collect();
    used.sort_unstable();
    used.dedup();
    if used.is_empty() {
        return None;
    }
    let list = |one: &dyn Fn(usize) -> String| {
        let all: Vec<_> = used.iter().map(|index| one(*index)).collect();
        all.join(", ")
    };
    // Beyond this, the squares overflow.
    let values = list(&|i| {
        let sql = table.column(&columns[i].name);
        format!(
            "CASE WHEN typeof({sql}) IN ('integer', 'real') AND {sql} BETWEEN -1e150 AND 1e150
            THEN {sql} * 1.0 END AS v{i}"
        )
    });
    let means = list(&|i| format!("avg(v{i}) AS m{i}"));
    // Around the mean, so that no digit is lost.
    let centered = list(&|i| format!("v{i} - m{i} AS x{i}"));
    let sums = pairs.iter().map(|(a, b)| {
        let sum = |what: &str| {
            format!("sum(CASE WHEN x{a} IS NOT NULL AND x{b} IS NOT NULL THEN {what} END)")
        };
        format!(
            "SELECT {} AS a, {} AS b, count(x{a} + x{b}) AS n, {} AS sa, {} AS sb,
                {} AS aa, {} AS bb, {} AS ab FROM x",
            literal(columns[*a].name.clone()),
            literal(columns[*b].name.clone()),
            sum(&format!("x{a}")),
            sum(&format!("x{b}")),
            sum(&format!("x{a} * x{a}")),
            sum(&format!("x{b} * x{b}")),
            sum(&format!("x{a} * x{b}")),
        )
    });
    let sums: Vec<_> = sums.collect();
    Some(format!(
        "WITH RECURSIVE s AS MATERIALIZED (SELECT {values} FROM {from}),
        m AS MATERIALIZED (SELECT {means} FROM s),
        x AS MATERIALIZED (SELECT {centered} FROM s CROSS JOIN m),
        p AS ({}),
        q AS (SELECT a, b, n * ab - sa * sb AS ab, n * aa - sa * sa AS aa, n * bb - sb * sb AS bb
            FROM p WHERE n >= 30),
        best AS MATERIALIZED (SELECT a, b, ab, ab / aa * ab / bb AS square FROM q
            WHERE aa > 0 AND bb > 0 ORDER BY square DESC LIMIT 1),
        -- The square root by Newton's method: SQLite may be built without `sqrt`.
        root (y, i) AS (SELECT 1.0, 0 UNION ALL
            SELECT (y + square / y) / 2, i + 1 FROM root CROSS JOIN best WHERE i < 40)
        SELECT 'correlation' AS part, a AS value, b AS upper,
            CASE WHEN ab < 0 THEN -y ELSE y END AS count, NULL AS filter
        FROM best CROSS JOIN root WHERE i = 40",
        union(sums)
    ))
}
