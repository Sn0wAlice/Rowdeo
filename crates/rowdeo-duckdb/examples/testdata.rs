//! Builds the files of the debug window: `cargo run -p rowdeo-duckdb --example testdata`.

use std::{
    error::Error,
    fs::{self, File},
    path::Path,
};

use arrow_avro::writer::AvroWriter;
use arrow_ipc::writer::FileWriter;
use rust_xlsxwriter::{ExcelDateTime, Format, Workbook};

fn main() -> Result<(), Box<dyn Error>> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/duckdb");
    let folder = folder.canonicalize()?;
    let file = folder.join("rowdeo.duckdb");
    for suffix in ["", ".wal"] {
        fs::remove_file(folder.join(format!("rowdeo.duckdb{suffix}"))).ok();
    }
    let connection = duckdb::Connection::open(&file)?;
    connection.execute_batch(&fs::read_to_string(folder.join("init.sql"))?)?;
    for (table, name) in [("customers", "customers.csv"), ("orders", "orders.parquet")] {
        let to = folder.join(name).display().to_string().replace('\'', "''");
        connection.execute_batch(&format!("COPY {table} TO '{to}'"))?;
    }

    let mut orders = connection.prepare("FROM orders")?;
    let rows: Vec<_> = orders.query_arrow([])?.collect();
    let schema = rows[0].schema();
    let mut arrow = FileWriter::try_new(File::create(folder.join("orders.arrow"))?, &schema)?;
    let avro = File::create(folder.join("orders.avro"))?;
    let mut avro = AvroWriter::new(avro, schema.as_ref().clone())?;
    for rows in &rows {
        arrow.write(rows)?;
        avro.write(rows)?;
    }
    arrow.finish()?;
    avro.finish()?;

    let mut book = Workbook::new();
    let sheet = book.add_worksheet().set_name("customers")?;
    sheet.write_row(0, 0, ["id", "name", "email"])?;
    let mut customers = connection.prepare("FROM customers")?;
    let mut rows = customers.query([])?;
    let mut line = 0;
    while let Some(row) = rows.next()? {
        line += 1;
        sheet.write(line, 0, row.get::<_, i32>(0)?)?;
        sheet.write(line, 1, row.get::<_, String>(1)?)?;
        sheet.write(line, 2, row.get::<_, Option<String>>(2)?)?;
    }
    let sheet = book.add_worksheet().set_name("orders")?;
    sheet.write_row(0, 0, ["id", "customer_id", "amount", "created_at"])?;
    let date = Format::new().set_num_format("yyyy-mm-dd hh:mm");
    let sql = "SELECT id, customer_id, amount::DOUBLE, strftime(created_at, '%Y-%m-%dT%H:%M:%S')
        FROM orders";
    let mut orders = connection.prepare(sql)?;
    let mut rows = orders.query([])?;
    let mut line = 0;
    while let Some(row) = rows.next()? {
        line += 1;
        sheet.write(line, 0, row.get::<_, i32>(0)?)?;
        sheet.write(line, 1, row.get::<_, i32>(1)?)?;
        sheet.write(line, 2, row.get::<_, f64>(2)?)?;
        let created = ExcelDateTime::parse_from_str(&row.get::<_, String>(3)?)?;
        sheet.write_with_format(line, 3, &created, &date)?;
    }
    book.save(folder.join("shop.xlsx"))?;
    println!("{}", folder.display());
    Ok(())
}
