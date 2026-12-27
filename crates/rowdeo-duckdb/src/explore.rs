//! The SQL behind the dashboard of a table.

use rowdeo_core::{
    Exploration, ExploreQuery, Filters,
    explore::{
        BINS, DAY, Explored, LONGEST, MONDAY, MONTHS, Measure, SECONDS, Scope, VALUES, WEEK, pairs,
        step,
    },
    filter::{Subject, shifted},
};

use crate::{
    introspect::{Column, Table},
    quote,
    script::text_literal,
};

/// Up to this many rows, the whole table is read: columns are stored apart, and read fast.
const WHOLE_ROWS: u64 = 10_000_000;
/// The same for a data file, whose number of rows is unknown.
const WHOLE_BYTES: u64 = 256 << 20;
/// Otherwise, about this many.
const SOME_ROWS: u64 = 100_000;
/// Rows that DuckDB reads together.
const VECTOR: u64 = 2048;

pub fn plan(table: &Table, query: &ExploreQuery) -> Exploration {
    let first = Scope::First { rows: SOME_ROWS };
    let scope = match table.rows {
        _ if query.whole => Scope::Whole,
        Some(rows) if rows <= WHOLE_ROWS => Scope::Whole,
        Some(_) if table.has_rowid => Scope::Sample { rows: SOME_ROWS },
        None if table.bytes.is_some_and(|bytes| bytes <= WHOLE_BYTES) => Scope::Whole,
        _ => first,
    };
    let from = match (scope, table.rows) {
        // Not TABLESAMPLE: with several threads it does not pick the same rows twice, and all
        // columns must tell of the same ones.
        (Scope::Sample { rows }, Some(total)) => format!(
            "(SELECT * FROM {} WHERE (rowid // {VECTOR}) % {} = 0){}",
            table.name,
            total / rows,
            query.condition()
        ),
        (Scope::First { rows }, _) => {
            format!("{}{} LIMIT {rows}", table.name, query.condition())
        }
        _ => format!("{}{}", table.name, query.condition()),
    };
    let narrow = query.narrow();
    let columns: Vec<_> = table.columns.iter().map(explored).collect();
    let mut statements: Vec<_> = columns
        .iter()
        .map(|column| statement(column, &from, &narrow))
        .collect();
    statements.extend(correlation(&columns, &from));
    Exploration {
        scope,
        total: table.rows,
        columns,
        statements,
    }
}

/// For the filters of the columns.
pub fn filters(table: &Table) -> Filters {
    let subject = |column| {
        let column = explored(column);
        let compared = compared(&column);
        Subject::new(column.name, column.measure, compared, column.type_name)
    };
    Filters {
        subjects: table.columns.iter().map(subject).collect(),
        day: Some(|days| shifted("current_date", days)),
        values: None,
    }
}

/// SQL of its value, to compare it with dates that nanoseconds may not reach.
fn compared(column: &Explored) -> String {
    let name = quote(&column.name);
    match &*column.type_name {
        "TIMESTAMP_NS" => format!("{name}::TIMESTAMP"),
        _ => name,
    }
}

fn explored(column: &Column) -> Explored {
    let type_name = &*column.type_name;
    let measure = match type_name {
        _ if type_name.ends_with(']') => Measure::Other,
        _ if whole_number(type_name) || type_name.starts_with("DECIMAL(") => Measure::Number,
        "FLOAT" | "DOUBLE" => Measure::Number,
        "DATE" => Measure::Time,
        _ if type_name.starts_with("TIMESTAMP") => Measure::Time,
        "VARCHAR"
        | "BOOLEAN"
        | "UUID"
        | "TIME"
        | "TIME_NS"
        | "TIME WITH TIME ZONE"
        | "INTERVAL" => Measure::Value,
        _ if type_name.starts_with("ENUM(") => Measure::Value,
        _ => Measure::Other,
    };
    Explored {
        name: column.name.clone(),
        type_name: type_name.to_owned(),
        measure,
    }
}

fn whole_number(type_name: &str) -> bool {
    matches!(
        type_name,
        "TINYINT"
            | "SMALLINT"
            | "INTEGER"
            | "BIGINT"
            | "HUGEINT"
            | "UTINYINT"
            | "USMALLINT"
            | "UINTEGER"
            | "UBIGINT"
            | "UHUGEINT"
    )
}

/// The five columns that `Exploration` describes. Everything after `g` works on the groups, so the
/// table is read once.
fn statement(column: &Explored, from: &str, narrow: &str) -> String {
    let name = quote(&column.name);
    let source = format!("(SELECT {name} AS v FROM {from})");
    if column.measure == Measure::Other {
        return format!(
            "WITH c AS (SELECT count(*) AS n, count(v) AS filled FROM {source})
            SELECT 'rows' AS part, NULL AS value, NULL AS upper, n AS count, NULL AS filter FROM c
            UNION ALL SELECT 'filled', NULL, NULL, filled, NULL FROM c"
        );
    }
    let condition = |operator: &str| text_literal(&format!("{narrow}{name} {operator} "));
    let equal = condition("=");
    let compared = compared(column);
    let from = text_literal(&format!("{narrow}{compared} >= "));
    let to = text_literal(&format!(" AND {compared} < "));
    let quoted = |sql: &str| format!("'''' || replace({sql}, '''', '''''') || ''''");
    let groups = format!(
        "WITH g AS MATERIALIZED (SELECT v, count(*) AS n FROM {source} GROUP BY v),
        c AS (SELECT COALESCE(sum(n), 0) AS n, COALESCE(sum(n) FILTER (v IS NOT NULL), 0) AS filled,
            count(v) AS different FROM g)"
    );
    let value = if whole_number(&column.type_name) {
        "v::VARCHAR".to_owned()
    } else {
        quoted("v::VARCHAR")
    };
    let common = format!(
        "SELECT 0 AS place, 'rows' AS part, NULL AS value, NULL AS upper, n::VARCHAR AS count, NULL AS filter FROM c
        UNION ALL SELECT 0, 'filled', NULL, NULL, filled::VARCHAR, NULL FROM c
        UNION ALL SELECT 0, 'distinct', NULL, NULL, different::VARCHAR, NULL FROM c
        UNION ALL SELECT row_number() OVER (ORDER BY n DESC, v::VARCHAR), 'value', left(v::VARCHAR, {LONGEST}),
            NULL, n::VARCHAR, CASE WHEN length(v::VARCHAR) <= {LONGEST} THEN {equal} || {value} END
            FROM (SELECT v, n FROM g WHERE v IS NOT NULL ORDER BY n DESC, v::VARCHAR LIMIT {VALUES})"
    );
    let ends =
        "UNION ALL SELECT 0, 'min', min(v)::VARCHAR, NULL, NULL, NULL FROM f HAVING count(v) > 0
        UNION ALL SELECT 0, 'max', max(v)::VARCHAR, NULL, NULL, NULL FROM f HAVING count(v) > 0";
    let all = |with: &str, parts: &str| {
        format!(
            "{groups} {with}
            SELECT part, value, upper, count, filter FROM ({common} {parts}) ORDER BY place"
        )
    };
    // Each bin from its lower bound to the next one, empty ones included. Rows are compared with the
    // bounds as the filter does it, so that it finds what was counted.
    let bins = |edge: &str| {
        format!(
            "e AS MATERIALIZED (SELECT k, low, lead(low) OVER (ORDER BY k) AS high
                FROM (SELECT k, {edge} AS low FROM t, range(first - 4, last + 6) r(k))),
            i AS MATERIALIZED (SELECT e.* FROM e, r WHERE e.high > r.low AND e.low <= r.high),
            b AS (SELECT k, sum(n) AS n FROM f ASOF JOIN i ON f.x >= i.low GROUP BY k)"
        )
    };
    let bin_rows = |bound: &dyn Fn(&str) -> String, text: &dyn Fn(&str) -> String| {
        format!(
            "UNION ALL SELECT 100 + row_number() OVER (ORDER BY k), 'bin', {low}, {high},
                COALESCE(b.n, 0)::VARCHAR, {from} || {} || {to} || {}
            FROM i LEFT JOIN b USING (k)",
            bound(&text("low")),
            bound(&text("high")),
            low = text("low"),
            high = text("high"),
        )
    };
    match column.measure {
        Measure::Number => {
            let whole = whole_number(&column.type_name);
            // What the values are compared as: nothing is lost, and it goes beyond the column.
            let exact = match column.type_name.split_once(',') {
                _ if whole => "HUGEINT".to_owned(),
                Some((_, scale)) => format!("DECIMAL(38,{scale}"),
                None => "DOUBLE".to_owned(),
            };
            // The bins are never narrower than what the column tells apart.
            let finest = match column.type_name.split_once(',') {
                _ if whole => "0".to_owned(),
                Some((_, scale)) => format!("-{}", scale.trim_end_matches(')')),
                None => "-300".to_owned(),
            };
            let place = |x: &str| {
                if whole {
                    format!("TRY_CAST({x} // step AS BIGINT)")
                } else {
                    format!("TRY_CAST(floor({x}::DOUBLE / step::DOUBLE) AS BIGINT)")
                }
            };
            let finite = if exact == "DOUBLE" {
                "isfinite(v)"
            } else {
                "v IS NOT NULL"
            };
            // A step is 1, 2, 5 or 10 (`m`) times a power of 10 (`e`).
            let with = format!(
                ", f AS MATERIALIZED (SELECT v, TRY_CAST(v AS {exact}) AS x, n FROM g WHERE {finite}),
                r AS MATERIALIZED (SELECT min(x) AS low, max(x) AS high,
                    (max(x)::DOUBLE - min(x)::DOUBLE) / {BINS} AS raw FROM f
                    HAVING max(abs(x::DOUBLE)) < 1e37),
                p AS (SELECT *, greatest(floor(log10(raw)), {finest})::INTEGER AS e FROM r WHERE raw > 0),
                w AS (SELECT *, CASE WHEN raw <= pow(10, e) THEN 1 WHEN raw <= 2 * pow(10, e) THEN 2
                    WHEN raw <= 5 * pow(10, e) THEN 5 ELSE 10 END AS m FROM p),
                s AS (SELECT *, (m || 'e' || e)::{exact} AS step FROM w),
                t AS MATERIALIZED (SELECT e, m, {} AS first, {} AS last FROM s),
                {}",
                place("low"),
                place("high"),
                bins(&format!("TRY_CAST((k::HUGEINT * m) || 'e' || e AS {exact})")),
            );
            let text = |x: &str| {
                if exact.starts_with("DECIMAL") && finest != "-0" {
                    format!("rtrim(rtrim({x}::VARCHAR, '0'), '.')")
                } else {
                    format!("{x}::VARCHAR")
                }
            };
            let bound = |sql: &str| {
                if whole {
                    sql.to_owned()
                } else {
                    format!("{sql} || '::{exact}'")
                }
            };
            let parts = format!(
                "{ends} UNION ALL SELECT 0, 'mean', (sum(x::DOUBLE * n) / sum(n))::VARCHAR, NULL, NULL, NULL
                    FROM f HAVING sum(n) = (SELECT filled FROM c) AND count(x) = count(v) AND count(v) > 0
                {}",
                bin_rows(&bound, &text)
            );
            all(&with, &parts)
        }
        Measure::Time => {
            let unit = if column.type_name == "DATE" { DAY } else { 1 };
            let seconds: Vec<_> = SECONDS.into_iter().filter(|step| *step >= unit).collect();
            // In the time zone of the session, like the values of the grid.
            let place = |x: &str| {
                format!(
                    "CASE WHEN seconds IS NOT NULL THEN floor((epoch({x}) + shift) / seconds)
                    ELSE floor((year({x}) * 12 + month({x}) - 1) / months) END::BIGINT"
                )
            };
            let edge = "CASE WHEN seconds IS NOT NULL
                THEN TIMESTAMP '1970-01-01' + to_seconds(k * seconds - shift)
                ELSE TIMESTAMP '0001-01-01' + to_months((k * months - 12)::INTEGER) END";
            let with = format!(
                ", f AS MATERIALIZED (SELECT v, v::TIMESTAMP AS x, n FROM g WHERE isfinite(v)),
                r AS MATERIALIZED (SELECT min(x) AS low, max(x) AS high,
                    epoch(max(x)) - epoch(min(x)) AS span FROM f
                    HAVING min(x) >= TIMESTAMP '0001-01-01' AND max(x) < TIMESTAMP '9000-01-01'),
                p AS (SELECT *, {} AS seconds, {} AS months FROM r WHERE span > 0),
                w AS (SELECT *, CASE WHEN seconds = {WEEK} THEN {MONDAY} ELSE 0 END AS shift FROM p),
                t AS MATERIALIZED (SELECT *, {} AS first, {} AS last FROM w),
                {}",
                step("span", &seconds, 1),
                step("span", &MONTHS, 30 * DAY),
                place("low"),
                place("high"),
                bins(edge),
            );
            let format = if unit == DAY {
                "%Y-%m-%d"
            } else {
                "%Y-%m-%d %H:%M:%S"
            };
            let text = |x: &str| format!("strftime({x}, '{format}')");
            all(&with, &format!("{ends} {}", bin_rows(&quoted, &text)))
        }
        Measure::Value | Measure::Other => all("", ""),
    }
}

/// The two columns that move together the most.
fn correlation(columns: &[Explored], from: &str) -> Option<String> {
    let pairs = pairs(columns);
    if pairs.is_empty() {
        return None;
    }
    // Beyond this, the squares overflow.
    let value = |index: usize| {
        let sql = quote(&columns[index].name);
        format!("CASE WHEN {sql}::DOUBLE BETWEEN -1e150 AND 1e150 THEN {sql}::DOUBLE END")
    };
    let measures: Vec<_> = pairs
        .iter()
        .enumerate()
        .map(|(i, (a, b))| {
            let (a, b) = (value(*a), value(*b));
            format!("CASE WHEN count({a} + {b}) >= 30 THEN corr({a}, {b}) END AS r{i}")
        })
        .collect();
    let rows: Vec<_> = pairs
        .iter()
        .enumerate()
        .map(|(i, (a, b))| {
            let name = |index: usize| text_literal(&columns[index].name);
            format!(
                "SELECT {} AS a, {} AS b, r{i} AS r FROM c",
                name(*a),
                name(*b)
            )
        })
        .collect();
    Some(format!(
        "WITH c AS MATERIALIZED (SELECT {} FROM (SELECT * FROM {from}))
        SELECT 'correlation' AS part, a AS value, b AS upper, r::VARCHAR AS count, NULL AS filter
        FROM ({}) WHERE isfinite(r) ORDER BY abs(r) DESC LIMIT 1",
        measures.join(", "),
        rows.join(" UNION ALL ")
    ))
}
