//! Data files as an import needs them: a CSV file keeps the text of its values, `007` and `1.50`
//! included, next to the types that they seem to have.

use std::{path::Path, sync::Arc};

use rowdeo_core::{Column, Error, Result, Session};

use crate::{
    DuckDbSession, PRODUCTS,
    connection::Connection,
    introspect, quote,
    script::text_literal,
    source::{Format, Source},
};

/// Numbers with more digits are not exact in a DOUBLE.
const EXACT_DIGITS: u32 = 15;
/// As many lines as DuckDB reads to guess the types of a long file.
const SAMPLE: u32 = 20_480;

pub struct DataFile {
    pub session: Arc<dyn Session>,
    /// Id of the product that reads it.
    pub product: &'static str,
    pub tables: Vec<DataTable>,
    /// Whether the first line of a CSV file holds the names.
    pub header: Option<bool>,
}

pub struct DataTable {
    pub name: String,
    /// With the types that the values seem to have.
    pub columns: Vec<Column>,
}

fn format(path: &str) -> Option<Format> {
    let name = path.to_ascii_lowercase();
    let name = name.strip_suffix(".gz").unwrap_or(&name);
    Some(match Path::new(name).extension()?.to_str()? {
        "csv" | "tsv" | "txt" | "tab" => Format::Csv,
        "parquet" | "pq" => Format::Parquet,
        "xlsx" | "xlsm" | "xlsb" | "xls" | "ods" => Format::Excel,
        "avro" => Format::Avro,
        "arrow" | "feather" | "ipc" => Format::Arrow,
        _ => return None,
    })
}

/// `header` is what the user says of the first line of a CSV file, when the guess is wrong.
pub async fn open(path: &str, header: Option<bool>) -> Result<DataFile> {
    let format = format(path).ok_or_else(|| {
        Error::Unsupported(
            "Rowdeo knows a file by the end of its name: csv, tsv, txt, xlsx, xlsm, xlsb, xls, ods, parquet, avro, arrow or feather.".into(),
        )
    })?;
    let (id, read_only) = match format {
        Format::Csv => ("csv", false),
        Format::Parquet => ("parquet", false),
        Format::Excel => ("excel", true),
        Format::Avro => ("avro", true),
        Format::Arrow => ("arrow", true),
    };
    let mut source = Source::new(path, read_only, Some(format))?;
    let mut guess = None;
    if format == Format::Csv {
        let found = Guess::read(&mut source, header).await?;
        guess = Some(found);
    }
    let source = Arc::new(source);
    let connection = Connection::open(source.clone())?;
    let mut tables = vec![];
    for node in introspect::root(&connection, &source).await? {
        let table = introspect::table(&connection, &source, "main", &node.name).await?;
        let columns = table.columns.into_iter().map(|column| Column {
            name: column.name,
            type_name: column.type_name,
        });
        tables.push(DataTable {
            name: node.name,
            columns: columns.collect(),
        });
    }
    let mut known = None;
    if let (Some(guess), [table]) = (guess, &mut tables[..]) {
        known = Some(guess.header);
        guess.types(&connection, &source, table).await?;
    }
    let product = PRODUCTS.iter().find(|product| product.id == id);
    Ok(DataFile {
        session: Arc::new(DuckDbSession {
            version: product.map_or("", |product| product.name).into(),
            source,
            read_only,
        }),
        product: id,
        tables,
        header: known,
    })
}

/// What DuckDB finds out about a CSV file.
struct Guess {
    header: bool,
    /// Name and type.
    columns: Vec<(String, String)>,
}

impl Guess {
    /// Makes `source` read the file as it was understood, without changing the values.
    async fn read(source: &mut Source, header: Option<bool>) -> Result<Self> {
        // Any database will do, and this one never opens the file.
        let connection = Connection::open(Arc::new(source.empty()))?;
        let options = match header {
            Some(header) => format!(", header = {header}"),
            None => String::new(),
        };
        let whole = if source.is_small() {
            ", sample_size = -1"
        } else {
            ""
        };
        let sql = format!(
            "SELECT \"Delimiter\", \"Quote\", \"Escape\", \"Comment\", SkipRows::VARCHAR,
                HasHeader::VARCHAR, DateFormat, TimestampFormat, to_json(\"Columns\")::VARCHAR
            FROM sniff_csv({}{options}{whole})",
            source.literal()?
        );
        let rows = connection.query(&sql, vec![]).await?;
        let mut row = rows.into_iter().next().unwrap_or_default().into_iter();
        let mut next = || row.next().flatten().unwrap_or_default();
        let characters = ["delim", "quote", "escape", "comment"].map(|name| {
            let value = next();
            // As DuckDB writes a character that the file does not use.
            let value = if value == "(empty)" { "" } else { &value };
            format!("{name} = {}", text_literal(value))
        });
        let skip = next();
        let header = next() == "true";
        let formats = ["dateformat", "timestampformat"].map(|name| (name, next()));
        #[derive(serde::Deserialize)]
        struct Found {
            name: String,
            #[serde(rename = "type")]
            type_name: String,
        }
        let columns: Vec<Found> = serde_json::from_str(&next())
            .map_err(|_| Error::Unsupported("Rowdeo could not find columns in this file".into()))?;
        let mut read = format!(
            "read_csv({}, auto_detect = false, {}, skip = {skip}, header = {header}, allow_quoted_nulls = false",
            source.literal()?,
            characters.join(", ")
        );
        for (name, format) in formats {
            if !format.is_empty() {
                read.push_str(&format!(", {name} = {}", text_literal(&format)));
            }
        }
        let types = columns.iter().map(|column| {
            // Their text may put the day or the month first: DuckDB knows which.
            let is_time = column.type_name == "DATE" || column.type_name.starts_with("TIMESTAMP");
            let type_name = if is_time {
                &column.type_name
            } else {
                "VARCHAR"
            };
            format!(
                "{}: {}",
                text_literal(&column.name),
                text_literal(type_name)
            )
        });
        let types: Vec<_> = types.collect();
        source.csv = Some(format!("{read}, columns = {{{}}})", types.join(", ")));
        let columns = columns.into_iter().map(|c| (c.name, c.type_name));
        Ok(Self {
            header,
            columns: columns.collect(),
        })
    }

    /// Codes that look like numbers stay texts, and so do the numbers too long to be exact.
    async fn types(
        self,
        connection: &Connection,
        source: &Source,
        table: &mut DataTable,
    ) -> Result<()> {
        let limit = if source.is_small() {
            String::new()
        } else {
            format!(" LIMIT {SAMPLE}")
        };
        let is_number = |type_name: &str| matches!(type_name, "BIGINT" | "DOUBLE");
        let measures = self.columns.iter().map(|(name, type_name)| {
            if !is_number(type_name) {
                return "NULL, NULL".into();
            }
            let name = quote(name);
            format!(
                "bool_or(regexp_matches({name}, '^\\s*[+-]?0[0-9]'))::VARCHAR,
                max(length(regexp_replace({name}, '[eE].*|[^0-9]', '', 'g')))::VARCHAR"
            )
        });
        let sql = format!(
            "SELECT {} FROM (FROM {}{limit})",
            measures.collect::<Vec<_>>().join(", "),
            quote(&table.name)
        );
        let rows = connection.query(&sql, vec![]).await?;
        let found = rows.into_iter().next().unwrap_or_default();
        let columns = table.columns.iter_mut().zip(self.columns);
        for ((column, (_, type_name)), found) in columns.zip(found.chunks(2)) {
            let is_code = found[0].as_deref() == Some("true");
            let digits = found[1].as_deref().and_then(|digits| digits.parse().ok());
            column.type_name = match &*type_name {
                name if is_number(name) && is_code => "VARCHAR".into(),
                "DOUBLE" if digits.unwrap_or(0) > EXACT_DIGITS => "DECIMAL".into(),
                _ => type_name,
            };
        }
        Ok(())
    }
}
