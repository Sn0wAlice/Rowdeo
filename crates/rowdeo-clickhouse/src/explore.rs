//! The SQL behind the dashboard of a table.

use nativeclick::Client;
use rowdeo_core::{
    Error, Exploration, ExploreQuery, Filters, Result,
    explore::{
        BINS, DAY, Explored, LONGEST, MONDAY, MONTHS, Measure, SECONDS, Scope, VALUES, WEEK, pairs,
        step,
    },
    filter::{Subject, shifted},
    search::Holds,
};

use crate::{edit, introspect, quote};

/// Above either of these, only some rows are read. Reading a column is cheap here.
const WHOLE_ROWS: u64 = 10_000_000;
const WHOLE_BYTES: u64 = 4 << 30;
const SOME_ROWS: u64 = 1_000_000;
/// Above, counting each value would take too much memory on the server, to find nothing frequent.
const MOST_VALUES: u32 = 1_000_000;

async fn columns(client: &Client, database: &str, table: &str) -> Result<Vec<Explored>> {
    let columns = introspect::readable_columns(client, database, table).await?;
    let explored = |(name, type_name): (String, String)| Explored {
        measure: measure(&type_name),
        name,
        type_name,
    };
    Ok(columns.into_iter().map(explored).collect())
}

/// For the filters of the columns.
pub async fn filters(client: &Client, database: &str, table: &str) -> Result<Filters> {
    let subject = |column| {
        let Explored {
            name,
            type_name,
            measure,
        } = column;
        let expression = quote(&name);
        Subject::new(name, measure, expression, type_name)
    };
    let columns = columns(client, database, table).await?;
    Ok(Filters {
        subjects: columns.into_iter().map(subject).collect(),
        day: Some(|days| shifted("today()", days)),
        values: None,
    })
}

pub async fn plan(
    client: &Client,
    database: &str,
    table: &str,
    query: &ExploreQuery,
) -> Result<Exploration> {
    let columns = columns(client, database, table).await?;
    if columns.is_empty() {
        return Err(Error::Unsupported("this table has no columns".into()));
    }
    let size = introspect::size(client, database, table).await?;
    let scope = if query.whole {
        Scope::Whole
    } else {
        match (size.rows, size.bytes) {
            (Some(rows), Some(bytes)) if rows <= WHOLE_ROWS && bytes <= WHOLE_BYTES => Scope::Whole,
            _ if size.sampled => Scope::Sample { rows: SOME_ROWS },
            _ => Scope::First { rows: SOME_ROWS },
        }
    };
    let mut from = format!("{}.{}", quote(database), quote(table));
    if let Scope::Sample { rows } = scope {
        from.push_str(&format!(" SAMPLE {rows}"));
    }
    from.push_str(&query.condition());
    if let Scope::First { rows } = scope {
        // Read in this order anyway. It makes every statement read the same rows.
        let key = introspect::sorting_key(client, database, table).await?;
        if !key.is_empty() {
            from.push_str(&format!(" ORDER BY {key}"));
        }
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
        total: size.rows,
        columns,
        statements,
    })
}

/// The type without what surrounds it.
fn plain(type_name: &str) -> &str {
    let mut plain = type_name;
    for around in ["LowCardinality(", "Nullable("] {
        if let Some(inside) = plain.strip_prefix(around) {
            plain = inside.strip_suffix(')').unwrap_or(inside);
        }
    }
    plain
}

/// For the search.
pub fn holds(type_name: &str) -> Holds {
    match measure(type_name) {
        Measure::Number => Holds::Number,
        Measure::Time => Holds::Time,
        _ if plain(type_name) == "Bool" || type_name.starts_with("AggregateFunction(") => {
            Holds::Nothing
        }
        _ => Holds::Text,
    }
}

fn measure(type_name: &str) -> Measure {
    let plain = plain(type_name);
    let name = plain.split('(').next().unwrap_or_default();
    match name.trim_end_matches(|c: char| c.is_ascii_digit()) {
        "Int" | "UInt" | "Float" | "BFloat" | "Decimal" => Measure::Number,
        "Date" | "DateTime" => Measure::Time,
        "String" | "FixedString" | "Enum" | "Bool" | "UUID" | "IPv" | "Time" => Measure::Value,
        _ => Measure::Other,
    }
}

/// The five columns that `Exploration` describes. The server copies a named subquery to each place
/// that uses it, and analyses every copy: `c` and `w`, which have a single row, become the column
/// `t` as soon as they are read.
fn statement(column: &Explored, from: &str, narrow: &str) -> String {
    let name = quote(&column.name);
    let plain = plain(&column.type_name);
    // Its totals, more named subqueries, what else to say of the totals, and more parts.
    let build = |totals: &str, ctes: &str, said: &str, more: &str| {
        format!(
            "WITH s AS (SELECT {name} AS v FROM {from}), (SELECT ({totals}) FROM s) AS c {ctes}
            SELECT * FROM (
                SELECT p.1 AS part, p.2 AS value, CAST(NULL AS Nullable(String)) AS upper,
                    p.3 AS count, CAST(NULL AS Nullable(String)) AS filter
                FROM (SELECT arrayJoin([('rows', NULL, toString(t.1)), ('filled', NULL, toString(t.2))
                    {said}]) AS p FROM (SELECT c AS t))
                WHERE p.2 IS NOT NULL OR p.3 IS NOT NULL
                {more})"
        )
    };
    if column.measure == Measure::Other {
        return build("count(), countIf(isNotNull(v))", "", "", "");
    }
    let literal = |text: String| edit::literal(&Some(text));
    let start = |operator: &str| literal(format!("{narrow}{name} {operator} "));
    let text = if plain.starts_with("FixedString") {
        "toStringCutToZero(assumeNotNull(v))"
    } else {
        "toString(assumeNotNull(v))"
    };
    let distinct = ", ('distinct', NULL, toString(t.3))";
    let values = format!(
        "UNION ALL SELECT 'value', leftUTF8(t, {LONGEST}), NULL, toString(n),
            if(lengthUTF8(t) <= {LONGEST} AND isValidUTF8(t), concat({}, '\\'',
                replaceAll(replaceAll(t, '\\\\', '\\\\\\\\'), '\\'', '\\\\\\''), '\\''), NULL)
        FROM (SELECT {text} AS t, count() AS n FROM s WHERE isNotNull(v) AND c.3 <= {MOST_VALUES}
            GROUP BY t ORDER BY n DESC, t LIMIT {VALUES})",
        start("=")
    );
    let common = "count(), countIf(isNotNull(v)), uniq(v)";
    if column.measure == Measure::Value {
        return build(common, "", distinct, &values);
    }
    let ends = format!(
        "{distinct}, ('min', if(t.2 > 0, t.4, NULL), NULL), ('max', if(t.2 > 0, t.5, NULL), NULL)"
    );
    // Each bin from its lower bound to the next one, empty ones included. `k` numbers them,
    // and `t.1` says whether there are any. Only the last upper bound can be past the end of what
    // the type can hold.
    let bins = |edge: &dyn Fn(&str) -> String, quote: &str, past: &str| {
        format!(
            "UNION ALL SELECT 'bin', low, high, toString(n), concat({}, {quote}, low, {quote},
                if({past}, '', concat({}, {quote}, high, {quote})))
            FROM (SELECT k, n, {} AS low, {} AS high FROM (
                SELECT arrayJoin(range(arrayMin(ks), arrayMax(ks) + 1)) AS k,
                    ns[indexOf(ks, k)] AS n, w AS t
                FROM (SELECT groupArray(k) AS ks, groupArray(n) AS ns
                    FROM (SELECT k, count() AS n FROM points GROUP BY k)))
                WHERE t.1 > 0) ORDER BY k",
            start(">="),
            literal(format!(" AND {name} < ")),
            edge("k"),
            edge("(k + 1)"),
        )
    };
    let common = format!("{common}, toString(min(v)), toString(max(v))");
    if column.measure == Measure::Number {
        let integer = plain.starts_with("Int") || plain.starts_with("UInt");
        // The step is `m` (1, 2, 5 or 10) times 10 to the power `e`: `t.2`, `t.3`, and `t.4` for 10
        // to the power of `e` without its sign. Multiplying and dividing by whole numbers keeps 0.3
        // from being 0.30000000000000004.
        let edge = |k: &str| format!("if(t.3 < 0, {k} * t.2 / t.4, {k} * t.2 * t.4)");
        let least = if integer { "raw < 1" } else { "0" };
        let ctes = format!(
            ", numbers AS (SELECT toFloat64(assumeNotNull(v)) AS x FROM s
                WHERE isNotNull(v) AND isFinite(x)),
            (SELECT (ok, m, e, p) FROM (
                SELECT ok, m, e, exp10(abs(e)) AS p FROM (
                    SELECT toUInt8(high > low) AS ok, high > low AND NOT ({least}) AS wide,
                        if(wide, power, 0) AS e, raw / exp10(power) AS ratio,
                        multiIf(NOT wide OR ratio <= 1, 1, ratio <= 2, 2, ratio <= 5, 5, 10) AS m
                    FROM (SELECT low, high, high / {BINS} - low / {BINS} AS raw,
                        floor(log10(raw)) AS power
                        FROM (SELECT min(x) AS low, max(x) AS high FROM numbers))))) AS w,
            points AS (SELECT toInt64(k0 + ({} <= x) - ({} > x)) AS k FROM (
                SELECT x, t, floor(if(t.3 < 0, x * t.4 / t.2, x / (t.2 * t.4))) AS k0
                FROM (SELECT x, w AS t FROM numbers)))",
            edge("(k0 + 1)"),
            edge("k0"),
        );
        let text = |k: &str| format!("toString({})", edge(k));
        return build(
            &format!("{common}, avg(toFloat64(v))"),
            &ctes,
            &format!("{ends}, ('mean', if(t.2 > 0 AND isFinite(t.6), toString(t.6), NULL), NULL)"),
            &format!("{values} {}", bins(&text, "''", "0")),
        );
    }
    let day = !plain.starts_with("DateTime");
    let unit = if day { DAY } else { 1 };
    let steps: Vec<_> = SECONDS.into_iter().filter(|step| *step >= unit).collect();
    // On the clock of the column, like the values of the grid.
    let clock = if day {
        "toInt64(toInt32(toDate32(d))) * 86400"
    } else {
        "toInt64(toDateTime64(d, 0)) + timeZoneOffset(d)"
    };
    // The steps in seconds, or else in months, and what the seconds are shifted by.
    let edge = |k: &str| {
        let seconds = if day {
            format!("toDate32('1970-01-01') + toIntervalDay(intDiv({k} * t.2 - t.4, 86400))")
        } else {
            format!(
                "toDateTime64('1970-01-01 00:00:00', 0, 'UTC') + toIntervalSecond({k} * t.2 - t.4)"
            )
        };
        format!(
            "if(t.2 > 0, toString({seconds}), concat(leftPad(toString(intDiv({k} * t.3, 12)), 4, '0'),
                '-', leftPad(toString({k} * t.3 % 12 + 1), 2, '0'), '-01{}'))",
            if day { "" } else { " 00:00:00" }
        )
    };
    let ctes = format!(
        ", times AS (SELECT ({clock}, toInt64(toYear(d)) * 12 + toMonth(d) - 1) AS x
            FROM (SELECT assumeNotNull(v) AS d FROM s WHERE isNotNull(v))),
        (SELECT (ok, seconds, months, shift) FROM (
            SELECT toUInt8(high.1 > low.1) AS ok, ifNull({}, 0) AS seconds, ifNull({}, 1) AS months,
                if(seconds = {WEEK}, {MONDAY}, 0) AS shift
            FROM (SELECT min(x) AS low, max(x) AS high, high.1 - low.1 AS span FROM times))) AS w,
        points AS (SELECT toInt64(floor(if(t.2 > 0, (x.1 + t.4) / t.2, x.2 / t.3))) AS k
            FROM (SELECT x, w AS t FROM times))",
        step("span", &steps, 1),
        step("span", &MONTHS, 30 * DAY),
    );
    let greatest = match plain.split('(').next() {
        Some("Date") => "2149-06-06",
        Some("DateTime" | "DateTime32") => "2106-02-07 06:28:15",
        _ => "2299-12-31 23:59:59",
    };
    let bins = bins(&edge, "'\\''", &format!("high > '{greatest}'"));
    build(&common, &ctes, &ends, &format!("{values} {bins}"))
}

/// The two columns that move together the most.
fn correlation(columns: &[Explored], from: &str) -> Option<String> {
    let pairs = pairs(columns);
    if pairs.is_empty() {
        return None;
    }
    let measures: Vec<_> = pairs
        .iter()
        .map(|(a, b)| {
            let [x, y] = [a, b].map(|index| format!("toFloat64({})", quote(&columns[*index].name)));
            let [a, b] = [a, b].map(|index| edit::literal(&Some(columns[*index].name.clone())));
            let both = format!("ifNull(isFinite({x}) AND isFinite({y}), 0)");
            format!(
                "({a}, {b}, if(countIf({both}) >= 30, ifNull(corrIf({x}, {y}, {both}), nan), nan))"
            )
        })
        .collect();
    Some(format!(
        "SELECT 'correlation' AS part, p.1 AS value, p.2 AS upper, toString(p.3) AS count,
            CAST(NULL AS Nullable(String)) AS filter
        FROM (SELECT arrayJoin([{}]) AS p FROM (SELECT * FROM {from}))
        WHERE isFinite(p.3) ORDER BY abs(p.3) DESC LIMIT 1",
        measures.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_what_is_inside_a_type() {
        for (type_name, expected) in [
            ("UInt64", Measure::Number),
            ("Nullable(Decimal(18, 4))", Measure::Number),
            ("DateTime64(3, 'UTC')", Measure::Time),
            ("Date32", Measure::Time),
            ("LowCardinality(Nullable(String))", Measure::Value),
            ("Enum8('sad' = -1)", Measure::Value),
            ("IPv6", Measure::Value),
            ("Array(UInt64)", Measure::Other),
            ("AggregateFunction(sum, UInt64)", Measure::Other),
            ("Map(String, UInt64)", Measure::Other),
        ] {
            assert_eq!(measure(type_name), expected, "{type_name}");
        }
    }
}
