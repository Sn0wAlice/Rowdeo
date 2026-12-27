//! The SQL behind the dashboard of a table. Each statement is one SELECT, for the cursors.

use rowdeo_core::{
    Error, Exploration, ExploreQuery, Filters, Result,
    explore::{BINS, DAY, Explored, LONGEST, MONTHS, Measure, SECONDS, Scope, VALUES, pairs, step},
    filter::Subject,
};

use crate::{
    Path,
    client::Client,
    introspect::{self, Field},
    quote,
    script::text,
};

/// Up to this many rows and bytes, the whole table is read.
const WHOLE_ROWS: u64 = 200_000;
const WHOLE_BYTES: u64 = 512 << 20;
/// Otherwise, about this many.
const SOME_ROWS: u64 = 100_000;

const EMPTY: &str = "CAST(NULL AS nvarchar(max))";

struct Column {
    explored: Explored,
    /// SQL of its value.
    expression: String,
    kind: Kind,
    /// Its type stops at the first years, or counts in minutes.
    legacy: bool,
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
        let kind = match &*field.base {
            "tinyint" | "smallint" | "int" | "bigint" => Kind::Exact(0),
            "decimal" | "numeric" => Kind::Exact(field.scale),
            "money" | "smallmoney" => {
                // Its text has two digits after the point, out of four.
                expression = format!("CONVERT(decimal(19, 4), {expression})");
                Kind::Exact(4)
            }
            "float" => Kind::Double,
            // No text says exactly what it is worth, except as a double.
            "real" => {
                expression = format!("CONVERT(float, {expression})");
                Kind::Double
            }
            "date" => Kind::Date,
            "datetime" | "smalldatetime" | "datetime2" => Kind::Time,
            "datetimeoffset" => {
                expression = format!("SWITCHOFFSET({expression}, '+00:00')");
                Kind::Time
            }
            "bit" | "char" | "varchar" | "nchar" | "nvarchar" | "time" | "uniqueidentifier" => {
                Kind::Value
            }
            _ => Kind::Other,
        };
        Self {
            legacy: matches!(&*field.base, "datetime" | "smalldatetime"),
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
pub async fn filters(client: &mut Client, path: Path<'_>) -> Result<Filters> {
    let subject = |field: Field| {
        // It shows 0.1, and is not equal to it.
        let exact = field.base != "real";
        let type_name = field.base.clone();
        let Column {
            explored: Explored { name, measure, .. },
            expression,
            ..
        } = Column::new(field);
        let mut subject = Subject::new(name, measure, expression, type_name);
        subject.equals &= exact;
        subject
    };
    let fields = introspect::fields(client, path).await?;
    Ok(Filters {
        subjects: fields.into_iter().map(subject).collect(),
        day: Some(|days| format!("DATEADD(day, {days}, CAST(GETDATE() AS date))")),
        values: None,
    })
}

/// Where the rows come from.
struct Source {
    /// Goes after SELECT.
    top: String,
    /// Goes after FROM.
    from: String,
    narrow: String,
}

pub async fn plan(
    client: &mut Client,
    path: Path<'_>,
    query: &ExploreQuery,
) -> Result<Exploration> {
    let fields = introspect::fields(client, path).await?;
    let columns: Vec<_> = fields.into_iter().map(Column::new).collect();
    let size = introspect::size(client, path).await?;
    let (Some((table, total, bytes)), false) = (size, columns.is_empty()) else {
        return Err(Error::Unsupported("this table has no columns".into()));
    };
    let (mut top, mut from) = (String::new(), path.name());
    let small = total.is_some_and(|rows| rows <= WHOLE_ROWS)
        && bytes.is_none_or(|bytes| bytes <= WHOLE_BYTES);
    let scope = if query.whole || table && small {
        Scope::Whole
    } else if table {
        // The same pages for all columns.
        from.push_str(&format!(" TABLESAMPLE ({SOME_ROWS} ROWS) REPEATABLE (1)"));
        Scope::Sample { rows: SOME_ROWS }
    } else {
        // ponytail: any rows, maybe not the same for each column. Sorting would read the whole view.
        top = format!("TOP ({SOME_ROWS}) ");
        Scope::First { rows: SOME_ROWS }
    };
    from.push_str(&query.condition());
    let source = Source {
        top,
        from,
        narrow: query.narrow(),
    };
    let mut statements: Vec<_> = columns.iter().map(|c| statement(c, &source)).collect();
    statements.extend(correlation(&columns, &source));
    Ok(Exploration {
        scope,
        total: total.filter(|_| table),
        columns: columns.into_iter().map(|column| column.explored).collect(),
        statements,
    })
}

/// A table of the numbers from 0, under the name `slots`.
fn slots(count: usize) -> String {
    let rows: Vec<_> = (0..count).map(|i| format!("({i})")).collect();
    format!(
        "(SELECT i FROM (VALUES {}) list (i)) slots",
        rows.join(", ")
    )
}

/// Without the zeros that end the decimals.
fn trimmed(sql: &str) -> String {
    format!(
        "REPLACE(RTRIM(REPLACE(REPLACE(RTRIM(REPLACE({sql}, '0', ' ')), ' ', '0'), '.', ' ')), ' ', '.')"
    )
}

/// The shortest text that gives the same double, out of those that the server writes: 6 digits, some
/// decimals, then 16 and 17 digits. FORMAT would do better, but it loads .NET.
pub fn double_text(sql: &str) -> String {
    let decimals = |count: u32| trimmed(&format!("LTRIM(STR({sql}, 40, {count}))"));
    format!(
        "(SELECT TOP (1) t FROM (VALUES (1, CONVERT(nvarchar(40), {sql})), (2, {}), (3, {}),
            (4, CONVERT(nvarchar(40), {sql}, 2)), (5, CONVERT(nvarchar(40), {sql}, 3))) texts (place, t)
        WHERE TRY_CONVERT(float, t) = {sql} ORDER BY place)",
        decimals(4),
        decimals(12),
    )
}

/// Makes an expression out of another one.
type Sql = Box<dyn Fn(&str) -> String>;

/// The five columns that `Exploration` describes. `g` has the groups.
fn statement(column: &Column, source: &Source) -> String {
    let Column {
        expression, kind, ..
    } = column;
    let Source { top, from, narrow } = source;
    let source = format!("(SELECT {top}{expression} AS v FROM {from}) s");
    if *kind == Kind::Other {
        return format!(
            "SELECT IIF(i = 0, 'rows', 'filled') AS part, {EMPTY} AS value, {EMPTY} AS upper,
                IIF(i = 0, n, filled) AS count, {EMPTY} AS filter
            FROM (SELECT COUNT_BIG(*) AS n, COALESCE(SUM(CONVERT(bigint, IIF(v IS NULL, 0, 1))), 0) AS filled
                FROM {source}) c CROSS JOIN {}",
            slots(2)
        );
    }
    let is_number = column.explored.measure == Measure::Number;
    let written: Sql = match kind {
        Kind::Double => Box::new(double_text),
        Kind::Date | Kind::Time => Box::new(|sql| format!("CONVERT(nvarchar(40), {sql}, 121)")),
        _ => Box::new(|sql| format!("CONVERT(nvarchar(max), {sql})")),
    };
    // Written once, as `t`.
    let shown = "t";
    let value = match kind {
        Kind::Exact(_) => shown.to_owned(),
        // Without an exponent, it would be a decimal.
        Kind::Double => format!("CONCAT({shown}, IIF({shown} LIKE '%e%', '', 'e0'))"),
        // The language of the user could swap the month and the day.
        _ if column.legacy => format!("CONCAT('''', REPLACE({shown}, ' ', 'T'), '''')"),
        Kind::Date | Kind::Time => format!("CONCAT('''', {shown}, '''')"),
        _ => format!("CONCAT('N''', REPLACE({shown}, '''', ''''''), '''')"),
    };
    // No numbers near the limits of a double: their sum would be an error.
    let sound = match kind {
        Kind::Double => "v BETWEEN -1e290 AND 1e290",
        _ => "v IS NOT NULL",
    };
    let typed = match kind {
        Kind::Exact(scale) => format!("CONVERT(decimal(38, {scale}), v)"),
        _ => "v".to_owned(),
    };
    let measured = *kind != Kind::Value;
    let (low, high, mean) = match (measured, is_number) {
        (false, _) => ("NULL", "NULL", "CAST(NULL AS float)"),
        (_, false) => ("MIN(x)", "MAX(x)", "CAST(NULL AS float)"),
        (_, true) => (
            "MIN(x)",
            "MAX(x)",
            "CASE WHEN COUNT(v) = COUNT(x) THEN SUM(CONVERT(float, x) * n) / SUM(n) END",
        ),
    };
    let head = format!(
        "WITH g AS (SELECT v, n, CASE WHEN {sound} THEN {typed} END AS x
            FROM (SELECT v, COUNT_BIG(*) AS n FROM {source} GROUP BY v) h),
        c AS (SELECT COALESCE(SUM(n), 0) AS n, COALESCE(SUM(IIF(v IS NULL, 0, n)), 0) AS filled,
            COUNT_BIG(v) AS different, {low} AS low, {high} AS high, {mean} AS mean FROM g)"
    );
    // LEN leaves out the spaces at the end. A `\\` at the end of a line would be lost.
    let parts = format!(
        "SELECT i AS place, CASE i WHEN 0 THEN 'rows' WHEN 1 THEN 'filled' WHEN 2 THEN 'distinct'
                WHEN 3 THEN 'min' WHEN 4 THEN 'max' ELSE 'mean' END AS part,
            CASE i WHEN 3 THEN {} WHEN 4 THEN {} WHEN 5 THEN {} END AS value, {EMPTY} AS upper,
            CASE i WHEN 0 THEN n WHEN 1 THEN filled WHEN 2 THEN different END AS count, {EMPTY} AS filter
        FROM c CROSS JOIN {} WHERE i < 3 OR i < 5 AND low IS NOT NULL OR i = 5 AND mean IS NOT NULL
        UNION ALL SELECT 9 + place, 'value', LEFT({shown}, {LONGEST}), {EMPTY}, n,
            CASE WHEN DATALENGTH({shown}) <= {LONGEST} * 2 AND {shown} NOT LIKE '%\\[' + CHAR(10) + CHAR(13) + ']%'
                THEN CONCAT({}, {value}) END
        FROM (SELECT TOP ({VALUES}) v, n, ROW_NUMBER() OVER (ORDER BY n DESC, v) AS place
            FROM g WHERE v IS NOT NULL ORDER BY n DESC, v) most CROSS APPLY (SELECT {} AS t) texts",
        if measured { written("low") } else { EMPTY.into() },
        if measured { written("high") } else { EMPTY.into() },
        double_text("mean"),
        slots(6),
        text(&format!("{narrow}{expression} = ")),
        written("v")
    );
    let bins = match kind {
        Kind::Value | Kind::Other => {
            return format!(
                "{head} SELECT part, value, upper, count, filter FROM ({parts}) parts ORDER BY place"
            );
        }
        Kind::Exact(_) | Kind::Double => numbers(*kind),
        Kind::Date | Kind::Time => times(*kind),
    };
    let bound = |sql: &str| match (is_number, column.legacy) {
        (true, _) if *kind == Kind::Double => {
            format!("CONCAT({sql}, IIF({sql} LIKE '%e%', '', 'e0'))")
        }
        (true, _) => sql.to_owned(),
        (_, true) => format!("CONCAT('CONVERT(datetime2, ''', {sql}, ''')')"),
        _ => format!("CONCAT('''', {sql}, '''')"),
    };
    let filter = format!(
        "CONCAT({}, {}, CASE WHEN upper_bound IS NOT NULL THEN CONCAT({}, {}) END)",
        text(&format!("{narrow}{expression} >= ")),
        bound("lower_bound"),
        text(&format!(" AND {expression} < ")),
        bound("upper_bound"),
    );
    // Each bin from its lower bound to the next one, empty ones included.
    format!(
        "{head}, {bins}
        SELECT part, value, upper, count, filter FROM ({parts}
            UNION ALL SELECT 100 + j.i, 'bin', lower_bound,
                COALESCE(upper_bound, '9999-12-31 23:59:59'), COALESCE(b.n, 0), {filter}
            FROM j LEFT JOIN b ON b.i = j.i) parts ORDER BY place"
    )
}

/// The bins of numbers: `j` has their bounds, and `b` the rows of each.
///
/// A step is 1, 2 or 5 (`m`) times a power of 10 (`e`). Decimals can have more digits than a bin
/// number: their bounds are the first one, `base`, plus as many steps as needed, all exact. Those of
/// doubles are read from their text, as they are in the filter.
fn numbers(kind: Kind) -> String {
    let Kind::Exact(scale) = kind else {
        // Close to a bound, the division may round to the other side of it.
        let edge =
            |k: &str| format!("TRY_CONVERT(float, CONCAT(CONVERT(bigint, {k}) * m, 'e', e))");
        let bins = bins_of(
            &edge("(base + i)"),
            &format!(
                "CASE WHEN ABS(x / step) < 1e6 AND ABS(x / step - ROUND(x / step, 0)) > 1e-6 THEN 0
                    WHEN x < {} THEN -1 WHEN x >= {} THEN 1 ELSE 0 END + FLOOR(x / step) - base",
                edge("FLOOR(x / step)"),
                edge("(FLOOR(x / step) + 1)"),
            ),
            &double_text("lo"),
            &double_text("hi"),
        );
        // Far from zero, a double would not tell two bounds apart.
        return format!(
            "{}, w AS (SELECT {} FROM (SELECT low, high, e, m, step, CONVERT(bigint, FLOOR(low / step)) - 1 AS base
                FROM (SELECT low, high, e, m, TRY_CONVERT(float, CONCAT(m, 'e', e)) AS step FROM q) s) s), {bins}",
            steps(
                "1 = 0",
                0,
                "1e300",
                "AND ABS(low) < raw * 1e15 AND ABS(high) < raw * 1e15"
            ),
            once(&["low", "high", "e", "m", "step", "base"])
        );
    };
    let text = |edge: &str| {
        let text = format!("CONVERT(nvarchar(50), {edge})");
        if scale == 0 { text } else { trimmed(&text) }
    };
    let bins = bins_of(
        "base + SUM(IIF(i = 0, 0, one)) OVER (ORDER BY i ROWS UNBOUNDED PRECEDING)",
        "ROUND(CONVERT(float, x - base - (x - base) % one) / CONVERT(float, one), 0)",
        &text("lo"),
        &text("hi"),
    );
    // Never below the last digit of the column, nor past the limits of the type.
    let steps = steps(
        &format!("raw <= 1e-{scale}"),
        scale,
        &format!("5e{}", 37 - i64::from(scale)),
        "",
    );
    format!(
        "{steps}, w AS (SELECT {} FROM (SELECT low, high, one, low - low % one - IIF(low % one < 0, one, 0) AS base
            FROM q CROSS APPLY (SELECT TRY_CONVERT(decimal(38, {scale}), IIF(e < 0,
                CONCAT('0.', REPLICATE('0', -e - 1), m), CONCAT(m, REPLICATE('0', e)))) AS one) o) s), {bins}",
        once(&["low", "high", "one", "base"])
    )
}

/// `q` has the step, which is never `under` the least one. There are no bins for numbers of `most` or
/// more, nor for those that `near` leaves out.
fn steps(under: &str, scale: u32, most: &str, near: &str) -> String {
    let power = |digit: u32| format!("raw <= CONVERT(float, CONCAT('{digit}e', e))");
    format!(
        "p AS (SELECT low, high, raw, IIF({under}, -{scale}, CONVERT(int, FLOOR(LOG10(raw)))) AS e
            FROM (SELECT low, high, CASE WHEN ABS(CONVERT(float, low)) < {most}
                AND ABS(CONVERT(float, high)) < {most} THEN CONVERT(float, high - low) / {BINS} END AS raw
                FROM c) r
            WHERE raw > 0 {near}),
        q AS (SELECT {} FROM (SELECT low, high, IIF(m = 10, 1, m) AS m, IIF(m = 10, e + 1, e) AS e
            FROM (SELECT low, high, e, CASE WHEN {under} OR {} THEN 1
                WHEN {} THEN 2 WHEN {} THEN 5 ELSE 10 END AS m FROM p) s) s)",
        once(&["low", "high", "m", "e"]),
        power(1),
        power(2),
        power(5),
    )
}

/// The only row of a table. Without an aggregate, the server works out its columns again for each value
/// that it compares with them. Without bins, they are all NULL: hence TRY_CONVERT, since the text of
/// a step would then be no number.
fn once(columns: &[&str]) -> String {
    let columns: Vec<_> = columns.iter().map(|c| format!("MAX({c}) AS {c}")).collect();
    columns.join(", ")
}

/// `edge` is the lower bound of the bin `i`, and `bin` the one of `x`.
fn bins_of(edge: &str, bin: &str, lower: &str, upper: &str) -> String {
    let slots = slots(BINS as usize + 5);
    format!(
        "l AS (SELECT low, high, i, {edge} AS lo FROM w CROSS JOIN {slots}),
        j AS (SELECT i, {lower} AS lower_bound, {upper} AS upper_bound
            FROM (SELECT low, high, i, lo, LEAD(lo) OVER (ORDER BY i) AS hi FROM l) l
            WHERE hi > low AND lo <= high),
        b AS (SELECT i, SUM(n) AS n FROM (SELECT CONVERT(int, {bin}) AS i, n
            FROM g CROSS JOIN w WHERE x IS NOT NULL) a GROUP BY i)"
    )
}

/// The same for dates. The calendar of the server starts on a Monday, so weeks do too.
fn times(kind: Kind) -> String {
    /// Seconds from the first day to the year 10000.
    const END: u64 = 315_537_897_600;
    let unit = if kind == Kind::Date { DAY } else { 1 };
    let seconds: Vec<_> = SECONDS.into_iter().filter(|step| *step >= unit).collect();
    let steps = format!(
        "p AS (SELECT low, high, DATEDIFF_BIG(second, low, high) AS span FROM c),
        w AS (SELECT low, high, {} AS seconds, {} AS months FROM p WHERE span > 0)",
        step("span", &seconds, 1),
        step("span", &MONTHS, 30 * DAY),
    );
    let k = |x: &str| {
        format!(
            "CASE WHEN seconds IS NOT NULL
                THEN DATEDIFF_BIG(second, CONVERT(datetime2, '0001-01-01'), CONVERT(datetime2, {x})) / seconds
                ELSE CONVERT(bigint, YEAR({x}) * 12 + MONTH({x}) - 1) / months END"
        )
    };
    // After the year 9999, there is no bound to write.
    let shown = |k: &str| {
        format!(
            "CASE WHEN seconds IS NULL THEN CASE WHEN {k} * months < 120000 THEN CONVERT(nvarchar(40),
                    DATEFROMPARTS(IIF({k} * months < 12, 1, {k} * months / 12), {k} * months % 12 + 1, 1), 121) END
                WHEN {k} * seconds < {END} THEN LEFT(CONVERT(nvarchar(40),
                    DATEADD(second, {k} * seconds % {DAY}, DATEADD(day, {k} * seconds / {DAY},
                        CONVERT(datetime2(0), '0001-01-01'))), 120), IIF(seconds >= {DAY}, 10, 19)) END"
        )
    };
    format!(
        "{steps},
        t AS (SELECT w.*, {} AS first_bin, {} AS last_bin FROM w),
        b AS (SELECT i, SUM(n) AS n FROM (SELECT {} - first_bin AS i, n
            FROM g CROSS JOIN t WHERE x IS NOT NULL) a GROUP BY i),
        j AS (SELECT i, {} AS lower_bound, {} AS upper_bound
            FROM t CROSS JOIN {} WHERE first_bin + i <= last_bin)",
        k("low"),
        k("high"),
        k("x"),
        shown("(first_bin + i)"),
        shown("(first_bin + i + 1)"),
        slots(BINS as usize + 2),
    )
}

/// The two columns that move together the most. T-SQL has no function for that.
fn correlation(columns: &[Column], source: &Source) -> Option<String> {
    let explored: Vec<_> = columns.iter().map(|c| c.explored.clone()).collect();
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
    // Beyond, the sums of squares overflow.
    let values = list(&|i| {
        let sql = format!("CONVERT(float, {})", columns[i].expression);
        format!("CASE WHEN {sql} BETWEEN -1e70 AND 1e70 THEN {sql} END AS v{i}")
    });
    let means = list(&|i| format!("AVG(v{i}) AS m{i}"));
    // Around the mean, so that no digit is lost.
    let centered = list(&|i| format!("v{i} - m{i} AS x{i}"));
    let measures = pairs.iter().enumerate().map(|(p, (a, b))| {
        let both = format!("x{a} IS NOT NULL AND x{b} IS NOT NULL");
        let sum = |what: &str| format!("SUM(CASE WHEN {both} THEN {what} END)");
        let n = format!("CONVERT(float, COUNT_BIG(x{a} + x{b}))");
        let (sa, sb) = (sum(&format!("x{a}")), sum(&format!("x{b}")));
        // Rounding can make it a little less than zero.
        let spread = |x: usize, s: &str| {
            format!(
                "SQRT(ABS({n} * {} - {s} * {s}))",
                sum(&format!("x{x} * x{x}"))
            )
        };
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
    let name = |index: usize| text(&explored[index].name);
    let Source { top, from, .. } = source;
    Some(format!(
        "WITH s AS (SELECT {top}{values} FROM {from}),
        x AS (SELECT {centered} FROM s CROSS JOIN (SELECT {means} FROM s) m),
        r AS (SELECT {} FROM x),
        p AS (SELECT {} AS a, {} AS b, {} AS r FROM r CROSS JOIN {})
        SELECT TOP (1) 'correlation' AS part, a AS value, b AS upper,
            CONVERT(nvarchar(40), CONVERT(decimal(9, 6), r)) AS count, {EMPTY} AS filter
        FROM p WHERE ABS(r) <= 1.000001 ORDER BY ABS(r) DESC",
        measures.join(", "),
        choose(&|p| name(pairs[p].0)),
        choose(&|p| name(pairs[p].1)),
        choose(&|p| format!("r{p}")),
        slots(pairs.len()),
    ))
}
