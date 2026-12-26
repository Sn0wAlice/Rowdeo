//! Rows that go to a file as they come from the server.

use std::{
    fs,
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use rowdeo_core::{Cell, Column, Driver, Error, Result, Target};
use serde::Deserialize;
use tempfile::NamedTempFile;

use crate::{
    excel::Sheets,
    format::{Format, Writer, kinds},
    parquet::Spool,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileFormat {
    Excel,
    Parquet,
    #[serde(untagged)]
    Text(Format),
}

/// A file being written. It only takes its name in `finish`: until then the file that had this
/// name is untouched, and dropping this leaves nothing behind.
pub struct Export {
    path: PathBuf,
    file: BufWriter<NamedTempFile>,
    content: Content,
}

enum Content {
    Text(Box<Writer>),
    Excel(Box<Sheets>),
    Parquet(Spool),
}

impl Export {
    pub fn create(
        path: &Path,
        format: FileFormat,
        driver: Arc<dyn Driver>,
        target: Option<Target>,
        columns: Vec<Column>,
        title: &str,
    ) -> Result<Self> {
        let kinds = kinds(driver.as_ref(), &columns);
        let mut content = match format {
            FileFormat::Excel => Content::Excel(Box::new(Sheets::new(&columns, kinds)?)),
            FileFormat::Parquet => Content::Parquet(Spool::new(&columns, &kinds).map_err(error)?),
            FileFormat::Text(format) => Content::Text(Box::new(Writer::new(
                driver, format, target, columns, title,
            ))),
        };
        // Through a link, so that it stays one.
        let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        let mut file = BufWriter::new(create_beside(&path).map_err(error)?);
        if let Content::Text(writer) = &mut content {
            file.write_all(writer.start().as_bytes()).map_err(error)?;
        }
        Ok(Self {
            path,
            file,
            content,
        })
    }

    pub fn rows(&mut self, rows: &[Vec<Cell>]) -> Result<()> {
        match &mut self.content {
            Content::Text(writer) => {
                let text = writer.rows(rows)?;
                self.file.write_all(text.as_bytes()).map_err(error)
            }
            Content::Excel(sheets) => sheets.rows(rows),
            Content::Parquet(spool) => spool.rows(rows).map_err(error),
        }
    }

    /// The number of values that a spreadsheet would run as formulas.
    pub fn finish(mut self) -> Result<usize> {
        let mut formulas = 0;
        match self.content {
            Content::Text(writer) => {
                formulas = writer.formulas;
                self.file
                    .write_all(writer.end().as_bytes())
                    .map_err(error)?;
            }
            Content::Excel(sheets) => sheets.save(&mut self.file)?,
            Content::Parquet(spool) => spool.save(&mut self.file)?,
        }
        let file = self.file.into_inner().map_err(|e| error(e.into()))?;
        file.as_file().sync_all().map_err(error)?;
        file.persist(&self.path).map_err(|e| error(e.error))?;
        Ok(formulas)
    }
}

fn error(error: io::Error) -> Error {
    Error::Unsupported(format!("The file could not be written: {error}"))
}

fn create_beside(path: &Path) -> io::Result<NamedTempFile> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(".rowdeo-").suffix(".part");
    match fs::metadata(path) {
        // What only its owner could read stays so.
        Ok(replaced) => builder.permissions(replaced.permissions()),
        #[cfg(unix)]
        Err(_) => {
            use std::os::unix::fs::PermissionsExt;
            // As any new file: the system takes away what the user does not want.
            builder.permissions(fs::Permissions::from_mode(0o666))
        }
        #[cfg(not(unix))]
        Err(_) => &mut builder,
    };
    builder.tempfile_in(path.parent().unwrap_or(Path::new(".")))
}
