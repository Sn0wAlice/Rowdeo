//! The SQL behind the dashboard of a table.

use std::collections::HashMap;

use rowdeo_core::{
    Error, Exploration, ExploreQuery, Node, Result,
    explore::{
        BINS, DAY, Explored, LONGEST, MONDAY, MONTHS, Measure, SECONDS, Scope, VALUES, WEEK, pairs,
        step,
    },
    filter::Subject,
};
use tokio_postgres::Client;

use crate::{edit, error, introspect, products::Flavor, qualified, quote};

/// Above this, or the `whole_rows` of the flavor, only some rows are read.
const WHOLE_BYTES: i64 = 512 << 20;
const SOME_ROWS: u64 = 100_000;

pub struct Column {
    pub explored: Explored,
    /// SQL of its value.
    pub expression: String,
    /// Its type, in lowercase.
    pub base: String,
    /// Smallest width of a bin: 1 for integers, a day for dates.
    pub unit: u32,
}

impl Column {
    /// For the filter of the column.
    pub fn subject(self) -> Subject {
        let Explored { name, measure, .. } = self.explored;
        // The words of the catalog are not those of the results.
        let type_name = match (measure, self.unit, &*self.base) {
            (Measure::Number, 1, _) => "int8",
            (Measure::Number, _, "numeric" | "decimal") => "numeric",
            (Measure::Time, DAY, _) => "date",
            (Measure::Time, ..) => "timestamp",
            _ => "text",
        };
        let mut subject = Subject::new(name, measure, self.expression, type_name.into());
        // The grid shows it with its currency, which is not a number.
        subject.equals &= self.base != "money";
        subject
    }
}

pub async fn plan(
    client: &Client,
    flavor: &Flavor,
    schema: &str,
    relation: &str,
    query: &ExploreQuery,
) -> Result<Exploration> {
    let columns = columns(client, flavor, schema, relation).await?;
    let (scope, total) = scope(client, flavor, schema, relation, query.whole).await?;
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
        let order = introspect::names(client, flavor.first, schema, relation).await?;
        if !order.is_empty() {
            let order: Vec<_> = order.iter().map(|name| quote(name)).collect();
            from.push_str(&format!(" ORDER BY {}", order.join(", ")));
        }
        from.push_str(&format!(" LIMIT {rows}"));
    }
    let narrow = query.narrow();
    let mut statements: Vec<_> = columns
        .iter()
        .map(|column| (flavor.statement)(flavor, column, &from, &narrow))
        .collect();
    if flavor.correlates {
        statements.extend(correlation(&columns, &from));
    }
    Ok(Exploration {
        scope,
        total: total.and_then(|total| total.try_into().ok()),
        columns: columns.into_iter().map(|column| column.explored).collect(),
        statements,
    })
}

pub async fn columns(
    client: &Client,
    flavor: &Flavor,
    schema: &str,
    relation: &str,
) -> Result<Vec<Column>> {
    let nodes = introspect::columns(client, flavor, schema, relation).await?;
    // A domain is measured like the type it is made of, and only the catalog tells an enum.
    let mut known = HashMap::new();
    if let Some(types) = flavor.types {
        let sql = types(&edit::literal(&Some(relation.to_owned())));
        let rows = client.query(&sql, &[&schema, &relation]).await;
        for row in &rows.map_err(error)? {
            let of: (String, Option<String>, Option<String>) = (row.get(0), row.get(1), row.get(2));
            known.insert(of.0, (of.1, of.2));
        }
    }
    let column = |node: Node| {
        let detail = node.detail.unwrap_or_default();
        let type_name = detail
            .strip_suffix(" not null")
            .unwrap_or(&detail)
            .to_owned();
        let (base, category) = known.remove(&node.name).unwrap_or_default();
        let base = base.unwrap_or_else(|| {
            let short = type_name.split('(').next().unwrap_or_default();
            short.trim().to_lowercase()
        });
        let mut expression = quote(&node.name);
        let (measure, unit) = match (&*base, category.as_deref()) {
            (
                "int2" | "int4" | "int8" | "byte" | "short" | "int" | "long" | "smallint"
                | "integer" | "bigint" | "tinyint",
                _,
            ) => (Measure::Number, 1),
            (
                "float4" | "float8" | "float" | "double" | "numeric" | "real" | "double precision"
                | "decimal",
                _,
            ) => (Measure::Number, 0),
            ("money", _) => {
                expression.push_str("::numeric");
                (Measure::Number, 0)
            }
            ("date", _) => (Measure::Time, DAY),
            (
                "timestamp"
                | "timestamptz"
                | "timestamp_ns"
                | "timestamp without time zone"
                | "timestamp with time zone",
                _,
            ) => (Measure::Time, 1),
            // Booleans, enums, network addresses, texts, and times without a date.
            (
                "uuid" | "boolean" | "text" | "character varying" | "character" | "varchar"
                | "string" | "symbol" | "char" | "ipv4",
                _,
            )
            | ("time without time zone" | "time with time zone" | "time", _)
            | (_, Some("B" | "E" | "I" | "S" | "T" | "D")) => (Measure::Value, 0),
            // `IS NULL` is also true of a composite value that only has NULL inside.
            (_, Some("C")) => {
                expression.push_str("::text");
                (Measure::Other, 0)
            }
            // QuestDB does not mix decimals with the other numbers.
            (base, _) if base.starts_with("decimal(") => (Measure::Value, 0),
            _ => (Measure::Other, 0),
        };
        Column {
            explored: Explored {
                name: node.name,
                type_name,
                measure,
            },
            expression,
            base,
            unit,
        }
    };
    let columns: Vec<_> = nodes.into_iter().map(column).collect();
    if columns.is_empty() {
        return Err(Error::Unsupported("this table has no columns".into()));
    }
    Ok(columns)
}

/// What to read, and about how many rows there are.
async fn scope(
    client: &Client,
    flavor: &Flavor,
    schema: &str,
    relation: &str,
    whole: bool,
) -> Result<(Scope, Option<i64>)> {
    let first = Scope::First { rows: SOME_ROWS };
    let Some(sql) = flavor.size else {
        let sql = format!(
            "SELECT count(*) FROM (SELECT 1 AS one FROM {} LIMIT {}) counted",
            qualified(schema, relation),
            flavor.whole_rows + 1
        );
        let row = client.query_one(&sql, &[]).await.map_err(error)?;
        let rows: i64 = row.get(0);
        return Ok(if rows <= flavor.whole_rows {
            (Scope::Whole, Some(rows))
        } else if whole {
            (Scope::Whole, None)
        } else {
            (first, None)
        });
    };
    let row = client.query_one(sql, &[&schema, &relation]).await;
    let row = row.map_err(error)?;
    let stored: Option<bool> = row.get(0);
    let (rows, bytes): (Option<i64>, Option<i64>) = (row.get(1), row.get(2));
    let total = rows.filter(|_| stored == Some(true));
    let scope = match total {
        _ if whole => Scope::Whole,
        Some(rows) if rows <= flavor.whole_rows && bytes <= Some(WHOLE_BYTES) => Scope::Whole,
        Some(_) => Scope::Sample { rows: SOME_ROWS },
        // Its size is unknown, and it cannot be sampled.
        None => first,
    };
    Ok((scope, total))
}

/// A table of the numbers from 0, under the name `slots`.
fn slots(count: usize) -> String {
    let rows: Vec<_> = (0..count).map(|i| format!("({i})")).collect();
    format!("(VALUES {}) slots (i)", rows.join(", "))
}

/// The five columns that `Exploration` describes. Everything after `g` works on the groups, so the
/// table is read once.
pub fn statement(flavor: &Flavor, column: &Column, from: &str, narrow: &str) -> String {
    let Column {
        expression, unit, ..
    } = column;
    let source = format!("(SELECT {expression} AS v FROM {from}) s");
    if column.explored.measure == Measure::Other {
        return format!(
            "WITH c AS (SELECT count(*) AS n, count(v) AS filled FROM {source})
            SELECT 'rows' AS part, NULL AS \"value\", NULL AS upper, n::text AS count, NULL AS filter
            FROM c UNION ALL SELECT 'filled', NULL, NULL, filled::text, NULL FROM c"
        );
    }
    // Written by the server, from the values it has.
    let condition = |operator: &str| {
        let start = format!("{narrow}{expression} {operator} ");
        edit::literal(&Some(start))
    };
    let equal = condition("=");
    let value = (flavor.literal)("v::text");
    let groups = format!(
        "WITH g AS (SELECT v, count(*) AS n FROM {source} GROUP BY v),
        c AS (SELECT COALESCE(sum(n), 0) AS n, COALESCE(sum(n) FILTER (WHERE v IS NOT NULL), 0) AS filled,
            count(*) FILTER (WHERE v IS NOT NULL) AS different FROM g)"
    );
    let common = format!(
        "SELECT 0::bigint AS place, 'rows' AS part, NULL AS \"value\", NULL AS upper, n::text AS count, NULL AS filter FROM c
        UNION ALL SELECT 0::bigint, 'filled', NULL, NULL, filled::text, NULL FROM c
        UNION ALL SELECT 0::bigint, 'distinct', NULL, NULL, different::text, NULL FROM c
        UNION ALL SELECT row_number() OVER (ORDER BY n DESC, v::text), 'value', left(v::text, {LONGEST}), NULL, n::text,
            CASE WHEN length(v::text) <= {LONGEST} THEN {equal} || {value} END
            FROM (SELECT v, n FROM g WHERE v IS NOT NULL ORDER BY n DESC, v::text LIMIT {VALUES}) most"
    );
    let ends =
        "UNION ALL SELECT 0::bigint, 'min', min(v)::text, NULL, NULL, NULL FROM g HAVING min(v) IS NOT NULL
        UNION ALL SELECT 0::bigint, 'max', max(v)::text, NULL, NULL, NULL FROM g HAVING max(v) IS NOT NULL";
    // `+ 0`, or H2 looks for each bin in the table again.
    // Each bin from its lower bound to the next one, empty ones included.
    let bins = |low: &str, high: &str, quoted: bool| {
        let bound = |sql: &str| {
            if quoted {
                (flavor.literal)(sql)
            } else {
                sql.to_owned()
            }
        };
        let (from, to) = (
            condition(">="),
            edit::literal(&Some(format!(" AND {expression} < "))),
        );
        format!(
            "UNION ALL SELECT (100 + i)::bigint, 'bin', {low}, {high}, COALESCE(b.n, 0)::text,
                {from} || {} || {to} || {}
            FROM (SELECT t.*, i, first + i AS k FROM t CROSS JOIN {} WHERE first + i <= last) s
            LEFT JOIN b ON b.bin + 0 = s.k",
            bound(low),
            bound(high),
            slots(BINS as usize + 2),
        )
    };
    let exact = flavor.exact;
    // With a value beyond, no bins and no mean, rather than those of the other values.
    let within = flavor.highest.map(|highest| {
        format!(
            "JOIN (SELECT max(v) AS most, min(v) AS least FROM g
                WHERE v::text NOT IN ('NaN', 'Infinity', '-Infinity')) ends
            ON most < {highest} AND least > -{highest}"
        )
    });
    let within = within.unwrap_or_default();
    // The outer query puts the parts in order.
    let all = |with: &str, parts: &str| {
        format!(
            "{groups} {with}
            SELECT part, \"value\", upper, count, filter FROM ({common} {parts}) parts ORDER BY place"
        )
    };
    match column.explored.measure {
        Measure::Number => {
            // In a type that is exact and never overflows. A step is 1, 2 or 5 times a power of 10.
            let edge = |k: &str| {
                // Some servers write 1E+25, whose last zeros count.
                let text = format!("(({k}) * step)::text");
                format!(
                    "CASE WHEN {text} LIKE '%.%' AND {text} NOT LIKE '%E%' THEN rtrim(rtrim({text}, '0'), '.') ELSE {text} END"
                )
            };
            let bins = bins(
                &format!("({})", edge("k")),
                &format!("({})", edge("k + 1")),
                false,
            );
            let with = format!(
                ", f AS (SELECT v::{exact} AS x, n FROM g {within}
                    WHERE v IS NOT NULL AND v::text NOT IN ('NaN', 'Infinity', '-Infinity')),
                r AS (SELECT min(x) AS low, max(x) AS high, (max(x) - min(x)) / {BINS} AS raw FROM f),
                p AS (SELECT low, high, raw, ('1E' || floor(log(raw))::int)::{exact} AS ten
                    FROM r WHERE raw > 0),
                w AS (SELECT low, high, greatest({unit}, ten * CASE WHEN raw <= ten THEN 1
                    WHEN raw <= 2 * ten THEN 2 WHEN raw <= 5 * ten THEN 5 ELSE 10 END) AS step FROM p),
                t AS (SELECT step, floor(low / step) AS first, floor(high / step) AS last FROM w),
                b AS (SELECT floor(x / step) AS bin, sum(n) AS n FROM f CROSS JOIN t GROUP BY 1)"
            );
            let parts = format!(
                "{ends} UNION ALL SELECT 0::bigint, 'mean', (sum(x * f.n) / sum(f.n))::text, NULL, NULL, NULL FROM f
                    HAVING sum(f.n) = (SELECT filled FROM c)
                {bins}"
            );
            all(&with, &parts)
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
                    THEN timestamp '1970-01-01' + (({k}) * seconds - shift)::float8 * interval '1' second
                    ELSE timestamp '0001-01-01' + (({k}) * months - 12)::float8 * interval '1' month
                    END, '{format}')"
                )
            };
            let bins = bins(&edge("k"), &edge("k + 1"), true);
            // In the time zone of the session, like the values of the grid.
            let k = |x: &str| {
                format!(
                    "floor(CASE WHEN seconds IS NOT NULL
                    THEN (extract(epoch FROM {x})::{exact} + shift) / seconds
                    ELSE (extract(year FROM {x}) * 12 + extract(month FROM {x}) - 1)::{exact} / months
                    END)"
                )
            };
            let (first, last, this) = (k("low"), k("high"), k("x"));
            let with = format!(
                ", f AS (SELECT v::timestamp AS x, n FROM g WHERE v IS NOT NULL AND v::text NOT IN ('infinity', '-infinity')),
                r AS (SELECT min(x) AS low, max(x) AS high,
                    extract(epoch FROM max(x) - min(x)) AS span FROM f),
                p AS (SELECT low, high, {seconds} AS seconds, {months} AS months FROM r
                    WHERE span > 0 AND low >= '0001-01-01' AND extract(year FROM high) < 10000),
                w AS (SELECT *, CASE WHEN seconds = {WEEK} THEN {MONDAY} ELSE 0 END AS shift FROM p),
                t AS (SELECT *, {first} AS first, {last} AS last FROM w),
                b AS (SELECT {this} AS bin, sum(n) AS n FROM f CROSS JOIN t GROUP BY 1)"
            );
            all(&with, &format!("{ends} {bins}"))
        }
        Measure::Value | Measure::Other => all("", ""),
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
        format!("CASE WHEN {sql} >= -1e150 AND {sql} <= 1e150 THEN {sql}::float8 END")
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
            let name = |index: usize| edit::literal(&Some(explored[index].name.clone()));
            format!(
                "SELECT {} AS a, {} AS b, r{i} AS r FROM c",
                name(*a),
                name(*b)
            )
        })
        .collect();
    Some(format!(
        "WITH c AS (SELECT {} FROM (SELECT * FROM {from}) s)
        SELECT 'correlation' AS part, a AS \"value\", b AS upper, r::text AS count, NULL AS filter
        FROM ({}) p WHERE r IS NOT NULL ORDER BY abs(r) DESC LIMIT 1",
        measures.join(", "),
        rows.join(" UNION ALL ")
    ))
}
