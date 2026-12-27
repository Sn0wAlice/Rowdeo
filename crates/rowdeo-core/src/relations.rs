//! Links between tables: the foreign keys that the database declares, and those that the names of
//! the columns suggest. The drivers read the catalog, and what it means is decided here.

use serde::Serialize;

use crate::{Cell, Column, Driver, Error, Result, filter::Test};

/// A link of a table with another one, or with itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Relation {
    /// The other table, from the root.
    pub path: Vec<String>,
    /// The other table refers to this one. Otherwise this one refers to it.
    pub incoming: bool,
    /// Only the names suggest it: the database declares nothing. The user always sees it.
    pub guessed: bool,
    /// Columns of this table.
    pub columns: Vec<String>,
    /// Those of the other table, in the same order.
    pub others: Vec<String>,
}

/// As the catalog has it: `columns` of the table `from` refer to `others` of the table `to`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignKey {
    pub from: Vec<String>,
    pub columns: Vec<String>,
    pub to: Vec<String>,
    pub others: Vec<String>,
}

/// A column whose name ends with `id`, in any case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identifier {
    pub table: String,
    pub column: String,
    /// As the catalog writes it.
    pub type_name: String,
}

/// Catalogs have a row for each column of a key. Those of a key follow each other, in order, with
/// the same name.
pub fn foreign_keys(rows: impl IntoIterator<Item = (String, ForeignKey)>) -> Vec<ForeignKey> {
    let mut keys: Vec<(String, ForeignKey)> = vec![];
    for (name, row) in rows {
        match keys.last_mut() {
            Some((last, key)) if *last == name && key.from == row.from && key.to == row.to => {
                key.columns.extend(row.columns);
                key.others.extend(row.others);
            }
            _ => keys.push((name, row)),
        }
    }
    keys.into_iter().map(|(_, key)| key).collect()
}

/// The links of the table at `path`, declared ones first. `keys` and `identifiers` are those of all
/// the tables next to it.
pub fn relations(
    path: &[String],
    keys: &[ForeignKey],
    identifiers: &[Identifier],
) -> Vec<Relation> {
    let Some((table, parent)) = path.split_last() else {
        return vec![];
    };
    let mut relations = vec![];
    for key in keys {
        if key.from == path {
            relations.push(Relation {
                path: key.to.clone(),
                incoming: false,
                guessed: false,
                columns: key.columns.clone(),
                others: key.others.clone(),
            });
        }
        if key.to == path {
            relations.push(Relation {
                path: key.from.clone(),
                incoming: true,
                guessed: false,
                columns: key.others.clone(),
                others: key.columns.clone(),
            });
        }
    }
    let next_to_it = |table: &String| [parent, std::slice::from_ref(table)].concat();
    // What the database says of a column leaves nothing to guess.
    let is_free = |id: &Identifier| {
        let from = next_to_it(&id.table);
        let mut declared = keys.iter().filter(|key| key.from == from);
        !declared.any(|key| key.columns.contains(&id.column))
    };
    let guess = |incoming: bool, here: &Identifier, there: &Identifier| Relation {
        path: next_to_it(&there.table),
        incoming,
        guessed: true,
        columns: vec![here.column.clone()],
        others: vec![there.column.clone()],
    };
    for here in identifiers.iter().filter(|id| id.table == *table) {
        for there in identifiers {
            if suggests(here, there) && is_free(here) {
                relations.push(guess(false, here, there));
            }
            if suggests(there, here) && is_free(there) {
                relations.push(guess(true, here, there));
            }
        }
    }
    relations.sort_by_key(|relation| (relation.guessed, relation.incoming));
    relations
}

/// `user_id` of any table suggests `id`, `_id` or `user_id`, of `user` or `users`.
fn suggests(from: &Identifier, to: &Identifier) -> bool {
    // A type of its own says as much as the end of the name: `author`, of type objectId.
    let whole = from.type_name == "objectId" && from.column != "_id";
    let Some(name) = without_id(&from.column).or_else(|| whole.then_some(&*from.column)) else {
        return false;
    };
    let (name, table) = (plain(name), plain(&to.table));
    let named = table == name
        || table
            .strip_prefix(&*name)
            .is_some_and(|end| end == "s" || end == "es")
        || name
            .strip_suffix('y')
            .is_some_and(|start| table == format!("{start}ies"));
    named
        && from.table != to.table
        && (to.column.eq_ignore_ascii_case("id") || to.column == "_id" || to.column == from.column)
        && family(&from.type_name) == family(&to.type_name)
}

/// `user` in `user_id`, `userId` and `UserID`. Not `pa` in `paid`.
fn without_id(column: &str) -> Option<&str> {
    let start = column.len().checked_sub(3)?;
    let end = column.get(start..)?;
    let name = if end.eq_ignore_ascii_case("_id") {
        &column[..start]
    } else if end.starts_with(|c: char| c.is_ascii_lowercase()) && matches!(&end[1..], "Id" | "ID")
    {
        &column[..=start]
    } else {
        return None;
    };
    (!name.is_empty()).then_some(name)
}

/// `order_item` and `OrderItem` are the same name.
fn plain(name: &str) -> String {
    name.replace('_', "").to_lowercase()
}

/// Types that can hold the same identifiers: a `bigint` often refers to an `int`.
fn family(type_name: &str) -> String {
    let mut name = &*type_name.to_lowercase();
    for around in ["lowcardinality(", "nullable("] {
        name = name.strip_prefix(around).unwrap_or(name);
    }
    let name = name.split([' ', '(', ')']).next().unwrap_or_default();
    let name = name.trim_end_matches(|c: char| c.is_ascii_digit());
    match name {
        "int" | "uint" | "integer" | "bigint" | "mediumint" | "smallint" | "tinyint" | "long"
        | "hugeint" => "integer".into(),
        _ if ["char", "text", "string"]
            .iter()
            .any(|text| name.contains(text)) =>
        {
            "text".into()
        }
        _ => name.into(),
    }
}

/// SQL for `TableQuery::filter`: the rows of the other table that go with a row of this one.
/// `columns` have the names of the other table, and the types of the values of `row`.
pub fn condition(driver: &dyn Driver, columns: &[Column], row: &[Cell]) -> Result<String> {
    if columns.is_empty() || columns.len() != row.len() {
        return Err(Error::Unsupported(
            "the row does not match its columns".into(),
        ));
    }
    let equal = |(column, value): (&Column, &Cell)| {
        if value.is_none() {
            return Err(Error::Unsupported("NULL refers to no row".into()));
        }
        let test = Test::Equal {
            value: value.clone().unwrap_or_default(),
        };
        // Its links have one column: only guesses have none declared.
        if let Some(written) = driver.condition(&column.name, &column.type_name, &test) {
            return written;
        }
        let literal = driver.literal(&column.type_name, value)?;
        Ok(format!("{} = {literal}", driver.quote(&column.name)))
    };
    let conditions: Result<Vec<_>> = columns.iter().zip(row).map(equal).collect();
    Ok(conditions?.join(" AND "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(table: &str) -> Vec<String> {
        vec!["shop".into(), table.into()]
    }

    fn key(from: &str, columns: &[&str], to: &str, others: &[&str]) -> ForeignKey {
        let owned = |names: &[&str]| names.iter().map(ToString::to_string).collect();
        ForeignKey {
            from: path(from),
            columns: owned(columns),
            to: path(to),
            others: owned(others),
        }
    }

    fn id(table: &str, column: &str, type_name: &str) -> Identifier {
        Identifier {
            table: table.into(),
            column: column.into(),
            type_name: type_name.into(),
        }
    }

    /// `>` refers to, `<` is referred to by, `?` is a guess.
    fn describe(relations: &[Relation]) -> Vec<String> {
        let one = |relation: &Relation| {
            format!(
                "{}{}{} {}={}",
                if relation.guessed { "?" } else { "" },
                if relation.incoming { "<" } else { ">" },
                relation.path[1],
                relation.columns.join(","),
                relation.others.join(","),
            )
        };
        relations.iter().map(one).collect()
    }

    #[test]
    fn gathers_the_columns_of_a_key() {
        let rows = [
            ("a", key("x", &["b"], "y", &["d"])),
            ("a", key("x", &["a"], "y", &["c"])),
            // Another table may use the same name.
            ("a", key("z", &["a"], "y", &["c"])),
            ("b", key("z", &["a"], "y", &["c"])),
        ];
        let keys = foreign_keys(rows.map(|(name, key)| (name.to_owned(), key)));
        assert_eq!(keys.len(), 3);
        assert_eq!(keys[0], key("x", &["b", "a"], "y", &["d", "c"]));
    }

    #[test]
    fn tells_what_is_declared_from_what_is_guessed() {
        let keys = [
            key("orders", &["customer_id"], "customers", &["id"]),
            key("customers", &["sponsor_id"], "customers", &["id"]),
        ];
        let ids = [
            id("customers", "id", "bigint"),
            id("customers", "sponsor_id", "bigint"),
            id("orders", "id", "bigint"),
            id("orders", "customer_id", "integer"),
            id("visits", "id", "bigint"),
            id("visits", "customer_id", "bigint"),
            id("visits", "order_id", "bigint"),
            id("visits", "country_id", "uuid"),
            id("countries", "id", "bigint"),
        ];
        let of = |table: &str| describe(&relations(&path(table), &keys, &ids));
        assert_eq!(
            of("customers"),
            [
                ">customers sponsor_id=id",
                "<orders id=customer_id",
                "<customers id=sponsor_id",
                "?<visits id=customer_id"
            ]
        );
        assert_eq!(
            of("orders"),
            [">customers customer_id=id", "?<visits id=order_id"]
        );
        // Not the country: its type is another one.
        assert_eq!(
            of("visits"),
            ["?>customers customer_id=id", "?>orders order_id=id"]
        );
        assert_eq!(relations(&[], &keys, &ids), []);
    }

    #[test]
    fn reads_the_names_in_every_style() {
        for (column, table, target) in [
            ("user_id", "user", "id"),
            ("user_id", "users", "user_id"),
            ("userId", "Users", "id"),
            ("UserID", "users", "Id"),
            ("USER_ID", "USERS", "ID"),
            ("box_id", "boxes", "id"),
            ("order_category_id", "OrderCategories", "id"),
            ("userId", "users", "_id"),
        ] {
            let (from, to) = (id("t", column, "int"), id(table, target, "BIGINT(20)"));
            assert!(suggests(&from, &to), "{column} {table}.{target}");
        }
        for (column, table, target) in [
            ("paid", "pa", "id"),
            ("PAID", "PA", "ID"),
            ("_id", "s", "id"),
            ("id", "ids", "id"),
            ("é_id", "e", "id"),
            ("user_id", "users", "group_id"),
            ("user_id", "users_old", "id"),
        ] {
            let (from, to) = (id("t", column, "int"), id(table, target, "int"));
            assert!(!suggests(&from, &to), "{column} {table}.{target}");
        }
        let author = |type_name| {
            (
                id("posts", "author", type_name),
                id("authors", "_id", type_name),
            )
        };
        for (type_name, expected) in [("objectId", true), ("int", false)] {
            let (from, to) = author(type_name);
            assert_eq!(suggests(&from, &to), expected);
        }
    }

    #[test]
    fn compares_types_that_can_hold_the_same_values() {
        for (a, b) in [
            ("bigint unsigned", "int"),
            ("Nullable(UInt64)", "Int32"),
            ("LowCardinality(Nullable(String))", "FixedString(3)"),
            ("character varying(20)", "text"),
            ("", ""),
        ] {
            assert_eq!(family(a), family(b), "{a} {b}");
        }
        for (a, b) in [("interval", "integer"), ("point", "int"), ("uuid", "text")] {
            assert_ne!(family(a), family(b), "{a} {b}");
        }
    }
}
