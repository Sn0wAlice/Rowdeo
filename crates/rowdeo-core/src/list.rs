//! Gives a list of values to a statement that says `IN (:ids)`: one parameter for each, which the
//! driver then binds like any other.

use crate::{
    Cell, Dialect, Error, Result, Session, Values,
    lex::{Kind, Token, tokens},
};

/// More would be a job for a join: the server reads the whole statement again at each run.
pub const MAX_VALUES: usize = 1000;

/// The statement with a parameter for each value, and the values by name.
pub fn spread(
    session: &dyn Session,
    dialect: Dialect,
    statement: &str,
    lists: &[(String, Vec<String>)],
) -> Result<(String, Values)> {
    let refuse = |why: String| Err(Error::Unsupported(why));
    // ClickHouse has marks of its own.
    if ["SELECT :a", "SELECT {a:String}"].map(|sql| session.parameters(sql).is_empty()) == [true; 2]
    {
        return refuse("Rowdeo cannot give values to the queries of this database yet.".into());
    }
    let mut sql = statement.to_owned();
    let mut given: Values = vec![];
    for (name, values) in lists {
        if values.is_empty() || values.len() > MAX_VALUES {
            return refuse(format!(
                "A list has 1 to {MAX_VALUES} values, and :{name} has {}.",
                values.len()
            ));
        }
        let names = session.parameters(&sql);
        if !names.contains(name) {
            return refuse(format!(
                "The query does not use the values of \"{name}\"\nWrite IN ({}) where they go.",
                example(session, name)
            ));
        }
        // No other parameter may already have the name of one of these.
        let mut stem = format!("{name}_");
        while names.iter().any(|known| known.starts_with(&stem)) {
            stem.push('_');
        }
        sql = replace(&sql, dialect, name, |mark, at| {
            let marks = (1..=values.len()).map(|n| {
                let (before, after) = (&mark[..at], &mark[at + name.len()..]);
                format!("{before}{stem}{n}{after}")
            });
            marks.collect::<Vec<_>>().join(", ")
        });
        // In any other place, several values would mean something else, or nothing.
        if session.parameters(&sql).contains(name) {
            return refuse(format!(
                "\"{name}\" is a list of values\nIt only goes in IN ({}), alone between the brackets.",
                example(session, name)
            ));
        }
        let values = values.iter().enumerate();
        given.extend(values.map(|(n, value)| -> (String, Cell) {
            (format!("{stem}{}", n + 1), Some(value.clone()))
        }));
    }
    Ok((sql, given))
}

/// How a parameter is written there.
fn example(session: &dyn Session, name: &str) -> String {
    match session.parameters("SELECT :a").is_empty() {
        // ClickHouse, which wants the type of one value.
        true => format!("{{{name}:Int64}}"),
        false => format!(":{name}"),
    }
}

/// `write` gets the whole mark, `:ids` or `{ids:Int64}`, and where the name starts in it.
fn replace(
    sql: &str,
    dialect: Dialect,
    name: &str,
    write: impl Fn(&str, usize) -> String,
) -> String {
    let code: Vec<_> = tokens(sql, dialect).filter(Token::is_code).collect();
    let (mut out, mut at) = (String::new(), 0);
    for (index, word) in code.iter().enumerate() {
        let [Some(before), Some(open)] = [index.checked_sub(2), index.checked_sub(1)]
            .map(|index| index.and_then(|index| code.get(index)))
        else {
            continue;
        };
        if open.text != "(" || !before.is(&["IN"]) {
            continue;
        }
        let Some(named) = code.get(index + 1).filter(|next| next.kind == Kind::Word) else {
            continue;
        };
        let last = match word.text {
            ":" if named.at == word.end() => index + 1,
            "{" => match code[index..].iter().position(|token| token.text == "}") {
                Some(length) => index + length,
                None => continue,
            },
            _ => continue,
        };
        if named.text != name || code.get(last + 1).is_none_or(|token| token.text != ")") {
            continue;
        }
        let (start, end) = (word.at, code[last].end());
        out.push_str(&sql[at..start]);
        out.push_str(&write(&sql[start..end], named.at - start));
        at = end;
    }
    out.push_str(&sql[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two(sql: &str) -> String {
        replace(sql, Dialect::default(), "ids", |mark, at| {
            let (before, after) = (&mark[..at], &mark[at + 3..]);
            format!("{before}a{after}, {before}b{after}")
        })
    }

    #[test]
    fn puts_a_list_between_the_brackets_of_in() {
        for (sql, expected) in [
            ("a IN (:ids)", "a IN (:a, :b)"),
            (
                "a not in(\n :ids /* x */ ) and b in (:ids)",
                "a not in(\n :a, :b /* x */ ) and b in (:a, :b)",
            ),
            ("a IN ({ids:Int64})", "a IN ({a:Int64}, {b:Int64})"),
            (
                "a IN ({ids : Decimal(9, 2)})",
                "a IN ({a : Decimal(9, 2)}, {b : Decimal(9, 2)})",
            ),
        ] {
            assert_eq!(two(sql), expected);
        }
        // Anywhere else, it stays, and `spread` refuses it.
        for sql in [
            "a = :ids",
            "a IN (1, :ids)",
            "a IN (:ids, 1)",
            "a IN (:ids + 1)",
            "a IN (:ids_2)",
            "f(:ids)",
            "(a, b) IN ((1, :ids))",
            "a IN (':ids')",
            "a IN (: ids)",
            "a IN ({ids:Int64} + 1)",
        ] {
            assert_eq!(two(sql), sql);
        }
    }
}
