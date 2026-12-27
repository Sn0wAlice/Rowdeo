//! The SQL behind the dashboard of a table.

use rowdeo_core::{
    Error, Exploration, ExploreQuery, Filters, Result,
    explore::{BINS, DAY, Explored, LONGEST, MONTHS, Measure, SECONDS, Scope, VALUES, pairs, step},
    filter::Subject,
};

use crate::{
    client::Client,
    introspect::{self, Field},
    quote,
    value::{literal, parts},
};

/// Up to this many rows and bytes, the whole table is read. MySQL and MariaDB take about 10 seconds
/// for each column of a million different values.
const WHOLE_ROWS: u32 = 200_000;
const WHOLE_BYTES: u64 = 512 << 20;
/// Otherwise, this many.
const SOME_ROWS: u32 = 100_000;

/// What sets the servers apart.
#[derive(Clone, Copy)]
struct Dialect {
    /// Asks to sort the values rather than to group them in memory.
    sorted: &'static str,
    /// Digits of the longest decimal type.
    digits: u32,
    /// Makes a DOUBLE of an expression.
    double: fn(&str) -> String,
    /// The first day of the calendar.
    origin: &'static str,
    /// Seconds from a Monday to that day.
    shift: u64,
    /// Seconds from that Monday to the year 10000.
    end: u64,
}

fn dialect(product: &str) -> Dialect {
    let mysql = Dialect {
        sorted: "SQL_BIG_RESULT",
        digits: 65,
        double: |sql| format!("CAST({sql} AS DOUBLE)"),
        origin: "0001-01-01",
        shift: 0,
        end: 315_537_897_600,
    };
    match product {
        // Nine days, for its bins of two days to start as those of the others.
        "singlestore" => Dialect {
            double: |sql| format!("({sql} * 1e0)"),
            origin: "1000-01-01",
            shift: 777_600,
            end: 284_013_302_400,
            ..mysql
        },
        "doris" | "starrocks" => Dialect {
            sorted: "",
            digits: 38,
            ..mysql
        },
        _ => mysql,
    }
}

struct Column {
    explored: Explored,
    /// SQL of its value.
    expression: String,
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Digits after the point.
    Exact(u32),
    Double,
    Date,
    Time,
    Value,
    Other,
}

impl Column {
    fn new(field: Field) -> Self {
        let mut expression = quote(&field.name);
        let (name, arguments) = parts(&field.type_name);
        let scale = arguments.split(',').nth(1);
        let kind = match &*name {
            // What BOOLEAN stands for.
            "tinyint" if arguments == "1" => Kind::Value,
            "tinyint" | "smallint" | "mediumint" | "int" | "integer" | "bigint" | "year" => {
                Kind::Exact(0)
            }
            "decimal" => Kind::Exact(scale.and_then(|s| s.trim().parse().ok()).unwrap_or(0)),
            "bit" => {
                expression = format!("({expression} + 0)");
                Kind::Exact(0)
            }
            "double" => Kind::Double,
            // No text says exactly what a FLOAT is worth, except as a DOUBLE.
            "float" => {
                expression = format!("({expression} + 0e0)");
                Kind::Double
            }
            "date" => Kind::Date,
            "datetime" | "timestamp" => Kind::Time,
            "boolean" | "char" | "varchar" | "tinytext" | "text" | "mediumtext" | "longtext"
            | "string" | "enum" | "set" | "time" | "uuid" | "inet4" | "inet6" | "ipv4" | "ipv6" => {
                Kind::Value
            }
            _ => Kind::Other,
        };
        Self {
            explored: Explored {
                name: field.name,
                type_name: field.type_name,
                measure: match kind {
                    Kind::Exact(_) | Kind::Double => Measure::Number,
                    Kind::Date | Kind::Time => Measure::Time,
                    Kind::Value => Measure::Value,
                    Kind::Other => Measure::Other,
                },
            },
            expression,
            kind,
        }
    }
}

/// For the filters of the columns.
pub async fn filters(client: &mut Client, database: &str, table: &str) -> Result<Filters> {
    let fields = introspect::fields(client, database, table).await?;
    let subject = |field| {
        let Column {
            explored:
                Explored {
                    name,
                    type_name,
                    measure,
                },
            expression,
            ..
        } = Column::new(field);
        // It shows 0.1, and is not equal to it.
        let exact = parts(&type_name).0 != "float";
        let mut subject = Subject::new(name, measure, expression, type_name);
        subject.equals &= exact;
        subject
    };
    Ok(Filters {
        subjects: fields.into_iter().map(subject).collect(),
        day: Some(|days| match days {
            0 => "CURRENT_DATE".into(),
            days => format!("CURRENT_DATE + INTERVAL {days} DAY"),
        }),
        values: None,
    })
}

pub async fn plan(
    client: &mut Client,
    product: &str,
    database: &str,
    table: &str,
    query: &ExploreQuery,
) -> Result<Exploration> {
    let fields = introspect::fields(client, database, table).await?;
    let columns: Vec<_> = fields.into_iter().map(Column::new).collect();
    if columns.is_empty() {
        return Err(Error::Unsupported("this table has no columns".into()));
    }
    let name = format!("{}.{}", quote(database), quote(table));
    let (stored, scope, total) = scope(client, database, table, &name, query.whole).await?;
    let mut from = name;
    let mut end = String::new();
    if let Scope::First { rows } = scope {
        // The same rows for all columns, whatever indexes there are.
        let key = introspect::primary_key(client, database, table).await?;
        let mut key: Vec<_> = key.iter().map(|name| quote(name)).collect();
        if key.is_empty() && stored {
            match product {
                "mysql" | "mariadb" => from.push_str(" USE INDEX ()"),
                // What it adds to the tables without a key.
                "tidb" => key.push("_tidb_rowid".into()),
                // ponytail: any rows, maybe not the same for each column. Sorting would read
                // the whole table.
                _ => {}
            }
        }
        if !key.is_empty() {
            end = format!(" ORDER BY {}", key.join(", "));
        }
        end.push_str(&format!(" LIMIT {rows}"));
    }
    from.push_str(&query.condition());
    from.push_str(&end);
    let narrow = query.narrow();
    let dialect = dialect(product);
    let mut statements: Vec<_> = columns
        .iter()
        .map(|column| statement(column, dialect, &from, &narrow))
        .collect();
    statements.extend(correlation(&columns, dialect, &from));
    Ok(Exploration {
        scope,
        total,
        columns: columns.into_iter().map(|column| column.explored).collect(),
        statements,
    })
}

/// Whether it is a table and not a view, what to read, and how many rows there are.
/// The server's own estimate can be a day old: the rows are counted, up to the most that would all
/// be read.
// ponytail: the first rows rather than a sample, which MySQL cannot draw. Picking numbers at random
// would do for the tables whose key is a number without gaps.
async fn scope(
    client: &mut Client,
    database: &str,
    table: &str,
    name: &str,
    whole: bool,
) -> Result<(bool, Scope, Option<u64>)> {
    let sql = "SELECT TABLE_TYPE, TABLE_ROWS, DATA_LENGTH FROM information_schema.TABLES
        WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?";
    let path = [Some(database.into()), Some(table.into())];
    let (rows, _) = client.run(sql, &path).await?;
    let cell = |index: usize| rows.first().and_then(|row| row[index].as_deref());
    let number = |index: usize| cell(index).and_then(|text| text.parse::<u64>().ok());
    let first = Scope::First {
        rows: SOME_ROWS.into(),
    };
    // A view can take long to count.
    let view = cell(0).is_none_or(|kind| kind.contains("VIEW"));
    if view || whole {
        let total = number(1).filter(|_| !view);
        return Ok((!view, if whole { Scope::Whole } else { first }, total));
    }
    let most = match number(2) {
        Some(bytes) if bytes > WHOLE_BYTES => SOME_ROWS,
        _ => WHOLE_ROWS,
    };
    let sql = format!(
        "SELECT COUNT(*) FROM (SELECT 1 AS one FROM {name} LIMIT {}) counted",
        most + 1
    );
    let (counted, _) = client.run(&sql, &[]).await?;
    let counted = counted.first().and_then(|row| row[0].as_deref());
    let counted = counted.and_then(|text| text.parse::<u64>().ok());
    Ok(match counted {
        Some(rows) if rows <= most.into() => (true, Scope::Whole, Some(rows)),
        _ => (true, first, number(1).filter(|rows| *rows > most.into())),
    })
}

/// A table of the numbers from 0, under the name `slots`.
fn slots(count: usize) -> String {
    let rows: Vec<_> = (1..count)
        .map(|i| format!(" UNION ALL SELECT {i}"))
        .collect();
    format!("(SELECT 0 AS i{}) slots", rows.concat())
}

/// Without this character at its end. StarRocks has no `TRIM(TRAILING ...)`.
fn without(character: &str, text: &str) -> String {
    format!("REPLACE(RTRIM(REPLACE({text}, '{character}', ' ')), ' ', '{character}')")
}

/// Makes an expression out of another one.
type Sql = Box<dyn Fn(&str) -> String>;

/// The five columns that `Exploration` describes. Grouping many values in memory, as MySQL would
/// rather do, takes ten times longer than sorting them (`SQL_BIG_RESULT`). `g` has the groups, and is
/// named as few times as possible: MariaDB reads the table again each time.
fn statement(column: &Column, dialect: Dialect, from: &str, narrow: &str) -> String {
    let Dialect {
        sorted,
        digits,
        double,
        origin,
        shift,
        end,
    } = dialect;
    let Column {
        expression, kind, ..
    } = column;
    let source = format!("(SELECT {expression} AS v FROM {from}) s");
    if *kind == Kind::Other {
        return format!(
            "SELECT CASE i WHEN 0 THEN 'rows' ELSE 'filled' END AS part, NULL AS value, NULL AS upper,
                CASE i WHEN 0 THEN n ELSE filled END AS count, NULL AS filter
            FROM (SELECT COUNT(*) AS n, COUNT(v) AS filled FROM {source}) c CROSS JOIN {}",
            slots(2)
        );
    }
    let text = |sql: &str| literal(&Some(sql.to_owned()));
    let quoted = |sql: &str| {
        format!(r"CONCAT('''', REPLACE(REPLACE({sql}, '\\', '\\\\'), '''', ''''''), '''')")
    };
    let is_number = column.explored.measure == Measure::Number;
    let value = match is_number {
        true => "CAST(v AS CHAR)".to_owned(),
        false => quoted("CAST(v AS CHAR)"),
    };
    // Those that can be measured: no zero dates, nor numbers near the limits of DOUBLE.
    let sound = match kind {
        Kind::Double => "v BETWEEN -1e300 AND 1e300".to_owned(),
        Kind::Date | Kind::Time => format!("v >= '{origin}'"),
        _ => "v IS NOT NULL".to_owned(),
    };
    let measured = !matches!(kind, Kind::Value);
    let (low, high, mean) = match (measured, is_number) {
        (false, _) => ("NULL", "NULL", "NULL".to_owned()),
        (_, false) => ("MIN(x)", "MAX(x)", "NULL".to_owned()),
        (_, true) => (
            "MIN(x)",
            "MAX(x)",
            format!(
                "CASE WHEN COUNT(v) = COUNT(x) THEN SUM({} * n) / SUM(n) END",
                double("x")
            ),
        ),
    };
    let head = format!(
        "WITH g AS (SELECT v, n, CASE WHEN {sound} THEN v END AS x
            FROM (SELECT {sorted} v, COUNT(*) AS n FROM {source} GROUP BY v) h),
        c AS (SELECT COALESCE(SUM(n), 0) AS n, COALESCE(SUM(CASE WHEN v IS NOT NULL THEN n END), 0) AS filled,
            COUNT(v) AS different, {low} AS low, {high} AS high, {mean} AS mean FROM g)"
    );
    // Newer servers cannot compare with a zero date.
    let readable = match kind {
        Kind::Date | Kind::Time => "AND x IS NOT NULL",
        _ => "",
    };
    let parts = format!(
        "SELECT i AS place, CASE i WHEN 0 THEN 'rows' WHEN 1 THEN 'filled' WHEN 2 THEN 'distinct'
                WHEN 3 THEN 'min' WHEN 4 THEN 'max' ELSE 'mean' END AS part,
            CASE i WHEN 3 THEN CAST(low AS CHAR) WHEN 4 THEN CAST(high AS CHAR)
                WHEN 5 THEN CAST(mean AS CHAR) END AS value, NULL AS upper,
            CASE i WHEN 0 THEN n WHEN 1 THEN filled WHEN 2 THEN different END AS count, NULL AS filter
        FROM c CROSS JOIN {} WHERE i < 3 OR i < 5 AND low IS NOT NULL OR i = 5 AND mean IS NOT NULL
        UNION ALL SELECT 9 + place, 'value', LEFT(CAST(v AS CHAR), {LONGEST}), NULL, n,
            CASE WHEN CHAR_LENGTH(CAST(v AS CHAR)) <= {LONGEST} {readable} THEN CONCAT({}, {value}) END
        FROM (SELECT v, x, n, ROW_NUMBER() OVER (ORDER BY n DESC, v) AS place FROM (
            SELECT v, x, n FROM g WHERE v IS NOT NULL ORDER BY n DESC, v LIMIT {VALUES}) most) ranked",
        slots(6),
        text(&format!("{narrow}{expression} = "))
    );
    let (steps, k, shown): (_, Sql, Sql) = match kind {
        Kind::Value | Kind::Other => {
            return format!(
                "{head} SELECT part, value, upper, count, filter FROM ({parts}) parts ORDER BY place"
            );
        }
        Kind::Exact(_) | Kind::Double => {
            // A step is 1, 2, 5 or 10 (`m`) times a power of 10 (`e`). Its multiples are read from
            // their text, as they are in the filter.
            let least = match kind {
                Kind::Exact(scale) => Some(*scale),
                _ => None,
            };
            let typed = move |sql: &str| match least {
                Some(scale) => format!("CAST({sql} AS DECIMAL({digits}, {scale}))"),
                None => format!("({sql} + 0e0)"),
            };
            let scale = least.unwrap_or(0);
            let edge = move |k: &str| {
                let sql = format!("CONCAT(CAST(({k}) * m AS CHAR), 'e', e)");
                typed(&sql)
            };
            // Never below the last digit of the column.
            let floor = match kind {
                Kind::Exact(scale) => format!("raw <= 1e-{scale}"),
                _ => "FALSE".into(),
            };
            let steps = format!(
                "p AS (SELECT low, high, raw, CASE WHEN {floor} THEN -{scale}
                    ELSE CAST(FLOOR(LOG10(raw)) AS SIGNED) END AS e
                    FROM (SELECT low, high, (high - low) / {BINS}e0 AS raw FROM (SELECT {} AS low, {} AS high FROM c) d) r
                    WHERE raw > 0),
                q AS (SELECT low, high, e, CASE WHEN {floor} OR raw <= CONCAT('1e', e) + 0e0 THEN 1
                    WHEN raw <= CONCAT('2e', e) + 0e0 THEN 2 WHEN raw <= CONCAT('5e', e) + 0e0 THEN 5
                    ELSE 10 END AS m FROM p),
                w AS (SELECT low, high, e, m, {} AS step FROM q)",
                typed("low"),
                typed("high"),
                edge("1"),
            );
            let k = {
                move |x: &str| {
                    let x = typed(x);
                    if least.is_some() {
                        // Exact: a multiple of the step is divided. DIV stops at 64 bits.
                        return format!(
                            "(CAST(({x} - {x} % step) / step AS DECIMAL({digits}, 0))
                            - CASE WHEN {x} % step < 0 THEN 1 ELSE 0 END)"
                        );
                    }
                    let near = format!("CAST(FLOOR({x} / step) AS SIGNED)");
                    // Close to a bound, the division may round to the other side of it.
                    format!(
                        "CASE WHEN ABS({x} / step - ROUND({x} / step)) > 1e-6 THEN {near}
                        ELSE {near} - CASE WHEN {x} < {} THEN 1 ELSE 0 END
                            + CASE WHEN {x} >= {} THEN 1 ELSE 0 END END",
                        edge(&near),
                        edge(&format!("{near} + 1")),
                    )
                }
            };
            let shown = {
                move |k: &str| {
                    let text = format!("CAST({} AS CHAR)", edge(k));
                    format!(
                        "CASE WHEN {text} LIKE '%.%' AND {text} NOT LIKE '%e%'
                        THEN {} ELSE {text} END",
                        without(".", &without("0", &text))
                    )
                }
            };
            (steps, Box::new(k), Box::new(shown))
        }
        Kind::Date | Kind::Time => {
            let unit = if *kind == Kind::Date { DAY } else { 1 };
            let seconds: Vec<_> = SECONDS.into_iter().filter(|step| *step >= unit).collect();
            // From a Monday, so that weeks start on one, and without anything before it.
            let since = move |x: &str| {
                format!("(TIMESTAMPDIFF(SECOND, '{origin} 00:00:00', {x}) + {shift})")
            };
            let steps = format!(
                "p AS (SELECT low, high, TIMESTAMPDIFF(SECOND, low, high) AS span FROM c),
                w AS (SELECT low, high, {} AS seconds, {} AS months FROM p WHERE span > 0)",
                step("span", &seconds, 1),
                step("span", &MONTHS, 30 * DAY),
            );
            let k = move |x: &str| {
                format!(
                    "CASE WHEN seconds IS NOT NULL THEN {} DIV seconds
                    ELSE (YEAR({x}) * 12 + MONTH({x}) - 1) DIV months END",
                    since(x)
                )
            };
            // After the year 9999, there is no bound to write. StarRocks does not add so many seconds.
            let shown = move |k: &str| {
                format!(
                    "CASE WHEN seconds IS NULL THEN CASE WHEN ({k}) * months < 120000 THEN CONCAT(
                        LPAD(CAST(GREATEST(({k}) * months DIV 12, 1) AS CHAR), 4, '0'), '-',
                        LPAD(CAST(({k}) * months % 12 + 1 AS CHAR), 2, '0'), '-01') END
                    WHEN ({k}) * seconds < {end} THEN LEFT(DATE_FORMAT(
                        DATE_ADD(DATE_ADD(CAST('{origin} 00:00:00' AS DATETIME),
                            INTERVAL ((({k}) * seconds - {shift}) DIV {DAY}) DAY),
                            INTERVAL ((({k}) * seconds - {shift}) % {DAY}) SECOND), '%Y-%m-%d %H:%i:%s'),
                        CASE WHEN seconds >= {DAY} THEN 10 ELSE 19 END) END"
                )
            };
            (steps, Box::new(k), Box::new(shown))
        }
    };
    let bound = |sql: &str| {
        if is_number {
            sql.to_owned()
        } else {
            quoted(sql)
        }
    };
    let filter = format!(
        "CONCAT({}, {}, COALESCE(CONCAT({}, {}), ''))",
        text(&format!("{narrow}{expression} >= ")),
        bound("lower_bound"),
        text(&format!(" AND {expression} < ")),
        bound("upper_bound"),
    );
    // Each bin from its lower bound to the next one, empty ones included.
    format!(
        "{head}, {steps},
        t AS (SELECT w.*, {} AS first_bin, {} AS last_bin FROM w),
        b AS (SELECT k, SUM(n) AS n FROM (SELECT {} AS k, n FROM g CROSS JOIN w WHERE x IS NOT NULL) a GROUP BY k),
        j AS (SELECT i, first_bin + i AS k, {} AS lower_bound, {} AS upper_bound
            FROM t CROSS JOIN {} WHERE first_bin + i <= last_bin)
        SELECT part, value, upper, count, filter FROM ({parts}
            UNION ALL SELECT 100 + i, 'bin', lower_bound,
                COALESCE(upper_bound, '9999-12-31 23:59:59'), COALESCE(b.n, 0), {filter}
            FROM j LEFT JOIN b ON b.k = j.k) parts ORDER BY place",
        k("low"),
        k("high"),
        k("x"),
        shown("first_bin + i"),
        shown("first_bin + i + 1"),
        slots(BINS as usize + 2),
    )
}

/// The two columns that move together the most. No function for that in MySQL.
fn correlation(columns: &[Column], dialect: Dialect, from: &str) -> Option<String> {
    let explored: Vec<_> = columns
        .iter()
        .map(|column| column.explored.clone())
        .collect();
    let pairs = pairs(&explored);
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
    // Beyond 1e150, the squares overflow. StarRocks reads a literal that long as a whole number.
    let values = list(&|i| {
        let sql = (dialect.double)(&columns[i].expression);
        format!("CASE WHEN LOG10(ABS({sql}) + 1) < 150 THEN {sql} END AS v{i}")
    });
    let means = list(&|i| format!("AVG(v{i}) AS m{i}"));
    // Around the mean, so that no digit is lost.
    let centered = list(&|i| format!("v{i} - m{i} AS x{i}"));
    let measures = pairs.iter().enumerate().map(|(p, (a, b))| {
        let both = format!("x{a} IS NOT NULL AND x{b} IS NOT NULL");
        let sum = |what: &str| format!("SUM(CASE WHEN {both} THEN {what} END)");
        let n = format!("COUNT(x{a} + x{b})");
        let (sa, sb) = (sum(&format!("x{a}")), sum(&format!("x{b}")));
        let spread =
            |x: usize, s: &str| format!("SQRT({n} * {} - {s} * {s})", sum(&format!("x{x} * x{x}")));
        format!(
            "CASE WHEN {n} >= 30 THEN ({n} * {} - {sa} * {sb})
                / NULLIF({}, 0) / NULLIF({}, 0) END AS r{p}",
            sum(&format!("x{a} * x{b}")),
            spread(*a, &sa),
            spread(*b, &sb),
        )
    });
    let measures: Vec<_> = measures.collect();
    let choose = |one: &dyn Fn(usize) -> String| {
        let cases = (0..pairs.len()).map(|p| format!(" WHEN {p} THEN {}", one(p)));
        format!("CASE i{} END", cases.collect::<String>())
    };
    let name = |index: usize| literal(&Some(explored[index].name.clone()));
    Some(format!(
        "WITH s AS (SELECT {values} FROM {from}),
        x AS (SELECT {centered} FROM s CROSS JOIN (SELECT {means} FROM s) m),
        r AS (SELECT {} FROM x),
        p AS (SELECT {} AS a, {} AS b, {} AS r FROM r CROSS JOIN {})
        SELECT 'correlation' AS part, a AS value, b AS upper, CAST(r AS CHAR) AS count, NULL AS filter
        FROM p WHERE r IS NOT NULL ORDER BY ABS(r) DESC LIMIT 1",
        measures.join(", "),
        choose(&|p| name(pairs[p].0)),
        choose(&|p| name(pairs[p].1)),
        choose(&|p| format!("r{p}")),
        slots(pairs.len()),
    ))
}
