//! The SQL behind the dashboard of a table.

use rowdeo_core::{
    Error, Exploration, ExploreQuery, Result,
    explore::{
        BINS, DAY, Explored, LONGEST, MONDAY, MONTHS, Measure, SECONDS, Scope, VALUES, WEEK, pairs,
        step,
    },
};
use tokio_postgres::Client;

use crate::{edit, error, qualified, quote};

/// Above either of these, a sample is read instead.
const WHOLE_ROWS: i64 = 1_000_000;
const WHOLE_BYTES: i64 = 512 << 20;
const SOME_ROWS: u32 = 100_000;

struct Column {
    explored: Explored,
    /// SQL of its value.
    expression: String,
    /// Smallest width of a bin: 1 for integers, a day for dates.
    unit: u32,
}

pub async fn plan(
    client: &Client,
    schema: &str,
    relation: &str,
    query: &ExploreQuery,
) -> Result<Exploration> {
    let columns = columns(client, schema, relation).await?;
    let (scope, total) = scope(client, schema, relation, query.whole).await?;
    let mut from = qualified(schema, relation);
    if let (Scope::Sample { rows }, Some(total)) = (scope, total) {
        // Whole pages, hence cheap; always the same ones, so that all columns tell of the same rows.
        let percent = (100.0 * rows as f64 / total as f64).clamp(0.000_001, 100.0);
        from.push_str(&format!(
            " TABLESAMPLE SYSTEM ({percent:.6}) REPEATABLE (1)"
        ));
    }
    from.push_str(&query.condition());
    if let Scope::First { rows } = scope {
        from.push_str(&format!(" LIMIT {rows}"));
    }
    let narrow = query.narrow();
    let mut statements: Vec<_> = columns
        .iter()
        .map(|column| statement(column, &from, &narrow))
        .collect();
    statements.extend(correlation(&columns, &from));
    Ok(Exploration {
        scope,
        total: total.and_then(|total| total.try_into().ok()),
        columns: columns.into_iter().map(|column| column.explored).collect(),
        statements,
    })
}

async fn columns(client: &Client, schema: &str, relation: &str) -> Result<Vec<Column>> {
    // A domain is measured like the type it is made of.
    let sql = "SELECT a.attname::text, pg_catalog.format_type(a.atttypid, a.atttypmod),
            COALESCE(b.typname, t.typname)::text, t.typcategory::text
        FROM pg_catalog.pg_attribute a
        JOIN pg_catalog.pg_class c ON c.oid = a.attrelid
        JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
        JOIN pg_catalog.pg_type t ON t.oid = a.atttypid
        LEFT JOIN pg_catalog.pg_type b ON b.oid = t.typbasetype
        WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped
        ORDER BY a.attnum";
    let rows = client.query(sql, &[&schema, &relation]).await;
    let column = |row: &tokio_postgres::Row| {
        let name: String = row.get(0);
        let mut expression = quote(&name);
        let (measure, unit) = match (row.get(2), row.get(3)) {
            ("int2" | "int4" | "int8", _) => (Measure::Number, 1),
            ("float4" | "float8" | "numeric", _) => (Measure::Number, 0),
            ("money", _) => {
                expression.push_str("::numeric");
                (Measure::Number, 0)
            }
            ("date", _) => (Measure::Time, DAY),
            ("timestamp" | "timestamptz", _) => (Measure::Time, 1),
            // Booleans, enums, network addresses, texts, and times without a date.
            ("uuid", _) | (_, "B" | "E" | "I" | "S" | "T" | "D") => (Measure::Value, 0),
            _ => (Measure::Other, 0),
        };
        Column {
            explored: Explored {
                name,
                type_name: row.get(1),
                measure,
            },
            expression,
            unit,
        }
    };
    let columns: Vec<_> = rows.map_err(error)?.iter().map(column).collect();
    if columns.is_empty() {
        return Err(Error::Unsupported("this table has no columns".into()));
    }
    Ok(columns)
}

/// What to read, and about how many rows there are. Partitions count for their parent.
async fn scope(
    client: &Client,
    schema: &str,
    relation: &str,
    whole: bool,
) -> Result<(Scope, Option<i64>)> {
    // As the planner does: the rows per page of the last ANALYZE, times the pages of today.
    // Before the first ANALYZE, rows of 100 bytes.
    let sql = "WITH RECURSIVE parts AS (
            SELECT c.oid FROM pg_catalog.pg_class c
            JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
            WHERE n.nspname = $1 AND c.relname = $2
            UNION
            SELECT i.inhrelid FROM pg_catalog.pg_inherits i JOIN parts ON i.inhparent = parts.oid
        )
        SELECT bool_and(c.relkind IN ('r', 'p', 'm')),
            sum(CASE WHEN c.relpages > 0 AND c.reltuples > 0
                THEN c.reltuples / c.relpages * size / current_setting('block_size')::int
                ELSE size / 100 END)::int8,
            sum(size)::int8
        FROM parts JOIN pg_catalog.pg_class c ON c.oid = parts.oid
        CROSS JOIN LATERAL (
            SELECT CASE WHEN c.relkind IN ('r', 'm')
                THEN COALESCE(pg_catalog.pg_relation_size(c.oid), 0) ELSE 0 END AS size
        ) s";
    let row = client.query_one(sql, &[&schema, &relation]).await;
    let row = row.map_err(error)?;
    let stored: Option<bool> = row.get(0);
    let (rows, bytes): (Option<i64>, Option<i64>) = (row.get(1), row.get(2));
    let total = rows.filter(|_| stored == Some(true));
    let scope = match total {
        _ if whole => Scope::Whole,
        Some(rows) if rows <= WHOLE_ROWS && bytes <= Some(WHOLE_BYTES) => Scope::Whole,
        Some(_) => Scope::Sample {
            rows: SOME_ROWS.into(),
        },
        // A view or a foreign table: its size is unknown, and it cannot be sampled.
        None => Scope::First {
            rows: SOME_ROWS.into(),
        },
    };
    Ok((scope, total))
}

/// The five columns that `Exploration` describes. Everything after `g` works on the groups, so the
/// table is read once.
fn statement(column: &Column, from: &str, narrow: &str) -> String {
    let Column {
        expression, unit, ..
    } = column;
    let source = format!("(SELECT {expression} AS v FROM {from}) s");
    if column.explored.measure == Measure::Other {
        return format!(
            "WITH c AS (SELECT count(*) AS n, count(v) AS filled FROM {source})
            SELECT 'rows' AS part, NULL AS value, NULL AS upper, n::text AS count, NULL AS filter
            FROM c UNION ALL SELECT 'filled', NULL, NULL, filled::text, NULL FROM c"
        );
    }
    // Written by the server, from the values it has.
    let condition = |operator: &str| {
        let start = format!("{narrow}{expression} {operator} ");
        edit::literal(&Some(start))
    };
    let equal = condition("=");
    let groups = format!(
        "WITH g AS (SELECT v, count(*) AS n FROM {source} GROUP BY v),
        c AS (SELECT COALESCE(sum(n), 0) AS n, COALESCE(sum(n) FILTER (WHERE v IS NOT NULL), 0) AS filled,
            count(*) FILTER (WHERE v IS NOT NULL) AS different FROM g)"
    );
    let common = format!(
        "SELECT 'rows' AS part, NULL AS value, NULL AS upper, n::text AS count, NULL AS filter FROM c
        UNION ALL SELECT 'filled', NULL, NULL, filled::text, NULL FROM c
        UNION ALL SELECT 'distinct', NULL, NULL, different::text, NULL FROM c
        UNION ALL (SELECT 'value', left(v::text, {LONGEST}), NULL, n::text,
            CASE WHEN length(v::text) <= {LONGEST} THEN {equal} || quote_literal(v::text) END
            FROM g WHERE v IS NOT NULL ORDER BY n DESC, v::text LIMIT {VALUES})"
    );
    let ends =
        "UNION ALL SELECT 'min', min(v)::text, NULL, NULL, NULL FROM g HAVING min(v) IS NOT NULL
        UNION ALL SELECT 'max', max(v)::text, NULL, NULL, NULL FROM g HAVING max(v) IS NOT NULL";
    // Each bin from its lower bound to the next one, empty ones included.
    let bins = |low: &str, high: &str, quoted: bool| {
        let bound = |sql: &str| {
            if quoted {
                format!("quote_literal({sql})")
            } else {
                sql.to_owned()
            }
        };
        let (from, to) = (
            condition(">="),
            edit::literal(&Some(format!(" AND {expression} < "))),
        );
        format!(
            "UNION ALL (SELECT 'bin', {low}, {high}, COALESCE(b.n, 0)::text,
                {from} || {} || {to} || {}
            FROM t CROSS JOIN generate_series(first, last) k LEFT JOIN b USING (k) ORDER BY k)",
            bound(low),
            bound(high),
        )
    };
    match column.explored.measure {
        Measure::Number => {
            // In numeric, which is exact and never overflows. A step is 1, 2 or 5 times a power of 10.
            let edge = |k: &str| {
                let text = format!("(({k}) * step)::text");
                format!(
                    "CASE WHEN {text} LIKE '%.%' THEN rtrim(rtrim({text}, '0'), '.') ELSE {text} END"
                )
            };
            let bins = bins(
                &format!("({})", edge("k")),
                &format!("({})", edge("k + 1")),
                false,
            );
            format!(
                "{groups},
                f AS (SELECT v::numeric AS x, n FROM g
                    WHERE v IS NOT NULL AND v::text NOT IN ('NaN', 'Infinity', '-Infinity')),
                r AS (SELECT min(x) AS low, max(x) AS high, (max(x) - min(x)) / {BINS} AS raw FROM f),
                p AS (SELECT low, high, raw, power(10::numeric, floor(log(raw))) AS ten
                    FROM r WHERE raw > 0),
                w AS (SELECT low, high, greatest({unit}, ten * CASE WHEN raw <= ten THEN 1
                    WHEN raw <= 2 * ten THEN 2 WHEN raw <= 5 * ten THEN 5 ELSE 10 END) AS step FROM p),
                t AS (SELECT step, floor(low / step) AS first, floor(high / step) AS last FROM w),
                b AS (SELECT floor(x / step) AS k, sum(n) AS n FROM f CROSS JOIN t GROUP BY 1)
                {common} {ends}
                UNION ALL SELECT 'mean', (sum(x * f.n) / sum(f.n))::text, NULL, NULL, NULL FROM f
                    HAVING sum(f.n) = (SELECT filled FROM c)
                {bins}"
            )
        }
        Measure::Time => {
            let seconds: Vec<_> = SECONDS.into_iter().filter(|step| step >= unit).collect();
            let seconds = step("span", &seconds, 1);
            let months = step("span", &MONTHS, 30 * DAY);
            let format = if *unit == DAY {
                "YYYY-MM-DD"
            } else {
                "YYYY-MM-DD HH24:MI:SS"
            };
            let edge = |k: &str| {
                format!(
                    "to_char(CASE WHEN seconds IS NOT NULL
                    THEN timestamp '1970-01-01' + (({k}) * seconds - shift)::float8 * interval '1 second'
                    ELSE timestamp '0001-01-01' + (({k}) * months - 12)::float8 * interval '1 month'
                    END, '{format}')"
                )
            };
            let bins = bins(&edge("k"), &edge("k + 1"), true);
            // In the time zone of the session, like the values of the grid.
            let k = |x: &str| {
                format!(
                    "floor(CASE WHEN seconds IS NOT NULL
                    THEN (extract(epoch FROM {x})::numeric + shift) / seconds
                    ELSE (extract(year FROM {x}) * 12 + extract(month FROM {x}) - 1)::numeric / months
                    END)"
                )
            };
            let (first, last, this) = (k("low"), k("high"), k("x"));
            format!(
                "{groups},
                f AS (SELECT v::timestamp AS x, n FROM g WHERE v IS NOT NULL AND isfinite(v)),
                r AS (SELECT min(x) AS low, max(x) AS high,
                    extract(epoch FROM max(x) - min(x)) AS span FROM f),
                p AS (SELECT low, high, {seconds} AS seconds, {months} AS months FROM r
                    WHERE span > 0 AND low >= '0001-01-01' AND high < '10000-01-01'),
                w AS (SELECT *, CASE WHEN seconds = {WEEK} THEN {MONDAY} ELSE 0 END AS shift FROM p),
                t AS (SELECT *, {first} AS first, {last} AS last FROM w),
                b AS (SELECT {this} AS k, sum(n) AS n FROM f CROSS JOIN t GROUP BY 1)
                {common} {ends} {bins}"
            )
        }
        Measure::Value | Measure::Other => format!("{groups} {common}"),
    }
}

/// The two columns that move together the most.
fn correlation(columns: &[Column], from: &str) -> Option<String> {
    let explored: Vec<_> = columns
        .iter()
        .map(|column| column.explored.clone())
        .collect();
    let pairs = pairs(&explored);
    if pairs.is_empty() {
        return None;
    }
    // Beyond this, the squares overflow. NaN is above everything.
    let value = |index: usize| {
        let sql = &columns[index].expression;
        format!("CASE WHEN {sql} BETWEEN -1e150 AND 1e150 THEN {sql}::float8 END")
    };
    let measures: Vec<_> = pairs
        .iter()
        .enumerate()
        .map(|(i, (a, b))| {
            let (a, b) = (value(*a), value(*b));
            format!("CASE WHEN regr_count({a}, {b}) >= 30 THEN corr({a}, {b}) END AS r{i}")
        })
        .collect();
    let rows: Vec<_> = pairs
        .iter()
        .enumerate()
        .map(|(i, (a, b))| {
            let name = |index: usize| edit::literal(&Some(explored[index].name.clone()));
            format!("({}, {}, r{i})", name(*a), name(*b))
        })
        .collect();
    Some(format!(
        "SELECT 'correlation' AS part, a AS value, b AS upper, r::text AS count, NULL AS filter
        FROM (SELECT {} FROM (SELECT * FROM {from}) s) c
        CROSS JOIN LATERAL (VALUES {}) p (a, b, r)
        WHERE r IS NOT NULL ORDER BY abs(r) DESC LIMIT 1",
        measures.join(", "),
        rows.join(", ")
    ))
}
