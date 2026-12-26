//! The SQL behind the dashboard of a table, for QuestDB: it has no `FILTER`, no `HAVING`, no
//! `VALUES` and no subquery that is a value.

use rowdeo_core::explore::{
    BINS, DAY, LONGEST, MONDAY, MONTHS, Measure, SECONDS, VALUES, WEEK, step,
};

use crate::{edit, explore::Column};

/// Seconds since 1970, rounded down.
const EPOCH: &str = "floor(x::long / 1000000.0)::long";

pub fn statement(column: &Column, from: &str, narrow: &str) -> String {
    let Column {
        expression, base, ..
    } = column;
    let source = format!("(SELECT {expression} AS v FROM {from}) s");
    if column.explored.measure == Measure::Other {
        // Arrays do not compare with NULL.
        let filled = if base.ends_with(']') {
            "array_count(v) > 0"
        } else {
            "v IS NOT NULL"
        };
        return format!(
            "WITH c AS (SELECT count(*) AS n, sum(CASE WHEN {filled} THEN 1 ELSE 0 END) AS filled FROM {source})
            SELECT 'rows' AS part, NULL::varchar AS \"value\", NULL::varchar AS upper, n::varchar AS count,
                NULL::varchar AS filter FROM c
            UNION ALL SELECT 'filled', NULL::varchar, NULL::varchar, coalesce(filled, 0)::varchar, NULL::varchar FROM c"
        );
    }
    let condition = |operator: &str| {
        let start = format!("{narrow}{expression}{operator} ");
        edit::literal(&Some(start))
    };
    let text = match &**base {
        "timestamp" => "to_str(v, 'yyyy-MM-dd HH:mm:ss.SSSUUU')",
        "timestamp_ns" => "to_str(v, 'yyyy-MM-dd HH:mm:ss.SSSUUUNNN')",
        "date" => "to_str(v, 'yyyy-MM-dd HH:mm:ss.SSS')",
        _ => "v::varchar",
    };
    let quoted = "'''' || replace(txt, '''', '''''') || ''''";
    // As a number, a FLOAT is not equal to what it is written as.
    let (equal, literal) = match &**base {
        "boolean" => (condition(" ="), "txt".to_owned()),
        "float" => (condition("::varchar ="), quoted.to_owned()),
        base if base.starts_with("decimal") => (condition(" ="), "txt || 'm'".to_owned()),
        _ => (condition(" ="), quoted.to_owned()),
    };
    let row = |place: &str, part: &str, value: &str, upper: &str, count: &str, filter: &str| {
        let cell = |sql: &str| {
            let sql = if sql.is_empty() { "NULL" } else { sql };
            format!("({sql})::varchar")
        };
        format!(
            "SELECT ({place})::long AS place, '{part}' AS part, {} AS \"value\", {} AS upper, {} AS count, {} AS filter",
            cell(value),
            cell(upper),
            cell(count),
            cell(filter)
        )
    };
    let mut with = format!(
        "WITH g AS (SELECT v, count(*) AS n FROM {source} GROUP BY v),
        f AS (SELECT v, n, {text} AS txt FROM g WHERE v IS NOT NULL),
        c AS (SELECT coalesce(sum(n), 0) AS n, coalesce(sum(CASE WHEN v IS NOT NULL THEN n ELSE 0 END), 0) AS filled,
            coalesce(sum(CASE WHEN v IS NOT NULL THEN 1 ELSE 0 END), 0) AS different FROM g),
        most AS (SELECT row_number() OVER (ORDER BY n DESC, txt) AS place, n, txt
            FROM (SELECT n, txt FROM f ORDER BY n DESC, txt LIMIT {VALUES}))"
    );
    let filter = format!("CASE WHEN length(txt) <= {LONGEST} THEN {equal} || {literal} END");
    let mut parts = vec![
        row("0", "rows", "", "", "n", "") + " FROM c",
        row("0", "filled", "", "", "filled", "") + " FROM c",
        row("0", "distinct", "", "", "different", "") + " FROM c",
        row(
            "place",
            "value",
            &format!("left(txt, {LONGEST})"),
            "",
            "n",
            &filter,
        ) + " FROM most",
    ];
    // Counts the rows from each lower bound to the next one, empty bins included. The bin of a
    // value comes from a division, then `low` and `high`, exact, have the last word.
    let mut bins = |k: &str, low: &dyn Fn(&str) -> String, value: &str, quote: &str| {
        let (first, last) = ("min(k) AS first", "max(k) AS last");
        with.push_str(&format!(
            ", a AS (SELECT t.*, x, n, {k} AS k FROM f1 CROSS JOIN t),
            b AS (SELECT k, sum(n) AS n FROM (SELECT n,
                CASE WHEN {value} < {} THEN k - 1 WHEN {value} >= {} THEN k + 1 ELSE k END AS k FROM a) GROUP BY k),
            e AS (SELECT {first}, {last} FROM b),
            i AS (SELECT t.*, i, first + i AS k FROM e CROSS JOIN t
                CROSS JOIN (SELECT x - 1 AS i FROM long_sequence({})) WHERE first + i <= last),
            d AS (SELECT i.i AS i, b.n AS n, {} AS low, {} AS high FROM i LEFT JOIN b ON b.k = i.k)",
            compared(&low("k"), quote),
            compared(&low("k + 1"), quote),
            BINS + 3,
            low("i.k"),
            low("i.k + 1"),
        ));
        let filter = format!(
            "{} || {quote} || low || {quote} || {} || {quote} || high || {quote}",
            condition(" >="),
            edit::literal(&Some(format!(" AND {expression} < ")))
        );
        parts.push(row("100 + i", "bin", "low", "high", "coalesce(n, 0)", &filter) + " FROM d");
    };
    match column.explored.measure {
        Measure::Number => {
            // A step is 1, 2 or 5 times a power of 10, and a bound is written `15E-1`.
            let whole = column.unit == 1;
            bins(
                "floor(x / size)::long",
                &|k| format!("((({k}) * m) || 'E' || e)"),
                "x",
                "''",
            );
            let steps = format!(
                ", f1 AS (SELECT v::double AS x, n FROM f),
                r AS (SELECT max(x) / {BINS} - min(x) / {BINS} AS raw FROM f1),
                p AS (SELECT raw, {} AS e FROM r WHERE raw > 0),
                w AS (SELECT e, raw / ('1E' || e)::double AS part FROM p),
                m AS (SELECT e, CASE WHEN part <= 1 THEN 1 WHEN part <= 2 THEN 2 WHEN part <= 5 THEN 5 ELSE 10 END AS m FROM w),
                t AS (SELECT e, m, (m || 'E' || e)::double AS size FROM m), a AS",
                if whole { "CASE WHEN raw < 1 THEN 0 ELSE floor(log(raw))::int END" } else { "floor(log(raw))::int" }
            );
            with = with.replacen(", a AS", &steps, 1);
            parts.push(row("0", "mean", "sum(v::double * n) / sum(n)", "", "", "") + " FROM f");
        }
        Measure::Time => {
            let seconds: Vec<_> = SECONDS.into_iter().collect();
            let seconds = step("span", &seconds, 1);
            let months = step("span", &MONTHS, 30 * DAY);
            let k = format!(
                "floor(CASE WHEN seconds IS NOT NULL THEN ({EPOCH} + shift) / seconds::double
                    ELSE (year(x) * 12 + month(x) - 1) / months::double END)::long"
            );
            bins(
                &k,
                &|k| {
                    format!(
                        "to_str(CASE WHEN seconds IS NOT NULL
                        THEN ((({k}) * seconds - shift) * 1000000)::timestamp
                        ELSE dateadd('M', (({k}) * months - 12)::int, '0001-01-01'::timestamp) END, 'yyyy-MM-dd HH:mm:ss')"
                    )
                },
                "x",
                "''''",
            );
            let steps = format!(
                ", f1 AS (SELECT v::timestamp AS x, n FROM f),
                r AS (SELECT min(x) AS low, max(x) AS high, (max(x)::long - min(x)::long) / 1000000.0 AS span FROM f1),
                p AS (SELECT {seconds} AS seconds, {months} AS months FROM r
                    WHERE span > 0 AND low >= '0001-01-01' AND high < '9999-12-31'),
                t AS (SELECT seconds, months, CASE WHEN seconds = {WEEK} THEN {MONDAY} ELSE 0 END AS shift FROM p), a AS"
            );
            with = with.replacen(", a AS", &steps, 1);
        }
        Measure::Value | Measure::Other => {}
    }
    if column.explored.measure != Measure::Value {
        // The lowest and the highest, written as the values are.
        for (part, order) in [("min", ""), ("max", "DESC")] {
            with.push_str(&format!(
                ", {part}s AS (SELECT txt FROM f ORDER BY v {order} LIMIT 1)"
            ));
            parts.push(row("0", part, "txt", "", "", "") + &format!(" FROM {part}s"));
        }
    }
    format!(
        "{with}
        SELECT part, \"value\", upper, count, filter FROM ({}) ORDER BY place",
        parts.join(" UNION ALL ")
    )
}

/// A bound, as the type of the values.
fn compared(bound: &str, quote: &str) -> String {
    let to = if quote == "''" { "double" } else { "timestamp" };
    format!("({bound})::{to}")
}
