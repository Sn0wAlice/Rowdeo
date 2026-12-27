//! The client side of TDS, the protocol of SQL Server, as far as Rowdeo needs it. The existing
//! clients round `money` to a double, bring their own list of certificates or OpenSSL, or cannot
//! stop a statement while its rows are being read.

use std::sync::{
    Arc, Weak,
    atomic::{AtomicBool, Ordering},
};

use rowdeo_core::{Cell, ConnectConfig, Error, Result};
use tokio::{
    io::{BufReader, ReadHalf, WriteHalf, split},
    net::TcpStream,
    sync::Mutex,
};

use crate::{
    transport::{FIRST_SIZE, Security, Stream, read_packet, write_message},
    value::{self, Layout, Type},
};

/// Kinds of messages.
const BATCH: u8 = 1;
const CALL: u8 = 3;
const ATTENTION: u8 = 6;

/// Procedures that have a number.
const CURSOR_OPEN: u16 = 2;
const CURSOR_FETCH: u16 = 7;
const CURSOR_CLOSE: u16 = 9;
const EXECUTE_SQL: u16 = 10;

type Writer = WriteHalf<Box<dyn Stream>>;

pub struct Client {
    reader: BufReader<ReadHalf<Box<dyn Stream>>>,
    writer: Arc<Mutex<Writer>>,
    cancelled: Arc<AtomicBool>,
    /// The size of the packets that the server agreed to.
    size: usize,
    /// What was read of the answer, and how much of it is used.
    buffer: Vec<u8>,
    at: usize,
    /// Nothing follows the buffer.
    whole: bool,
    /// The last part of the answer was read, but not told yet.
    ended: bool,
    /// An answer was not read to its end.
    busy: bool,
    /// The one that is open, as the server calls it.
    transaction: [u8; 8],
    columns: Arc<[Definition]>,
    errors: Vec<ServerError>,
    /// What a procedure returns through its first parameter.
    returned: Option<i32>,
    /// Another server, where this one sends its clients.
    route: Option<String>,
}

pub struct Definition {
    pub name: String,
    pub type_: Type,
}

struct ServerError {
    number: i32,
    message: String,
    line: Option<usize>,
}

/// A part of the answer of the server.
pub enum Event {
    /// A result starts.
    Columns(Arc<[Definition]>),
    Row(Vec<Cell>),
    /// A statement ended, with the rows it wrote or returned.
    Done(Option<u64>),
    /// Nothing follows.
    End,
}

/// What stops the running statement, for as long as the connection is open.
pub struct Stopper {
    writer: Weak<Mutex<Writer>>,
    cancelled: Arc<AtomicBool>,
}

impl Stopper {
    pub async fn stop(&self) -> Result<()> {
        self.cancelled.store(true, Ordering::SeqCst);
        // A statement that is being sent goes first: the server reads both in order.
        let Some(writer) = self.writer.upgrade() else {
            return Ok(());
        };
        let mut writer = writer.lock().await;
        write_message(&mut *writer, ATTENTION, &[], FIRST_SIZE).await
    }
}

/// A parameter of a procedure.
enum Parameter<'a> {
    Text(&'a Cell),
    /// The server may change it.
    Number(i32),
}

impl Client {
    pub async fn connect(
        config: &ConnectConfig,
        database: Option<&str>,
        security: &Security,
    ) -> Result<Self> {
        let login = login(config, database.unwrap_or_default())?;
        let tcp = TcpStream::connect((&*config.host, config.port)).await;
        let tcp =
            tcp.map_err(|error| Error::Connection(format!("error connecting to server: {error}")))?;
        tcp.set_nodelay(true).map_err(lost)?;
        let (reader, writer) = split(security.connect(tcp, &login).await?);
        let mut client = Self {
            reader: BufReader::with_capacity(1 << 16, reader),
            writer: Arc::new(Mutex::new(writer)),
            cancelled: Arc::default(),
            size: FIRST_SIZE,
            buffer: vec![],
            at: 0,
            whole: false,
            ended: false,
            busy: true,
            transaction: [0; 8],
            columns: Arc::new([]),
            errors: vec![],
            returned: None,
            route: None,
        };
        while !matches!(client.next().await?, Event::End) {}
        match client.route {
            Some(server) => Err(Error::Unsupported(format!(
                "This server sends its clients to {server}, which Rowdeo does not follow yet: enter that address instead."
            ))),
            None => Ok(client),
        }
    }

    pub fn is_usable(&self) -> bool {
        !self.busy
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub fn stopper(&self) -> Stopper {
        Stopper {
            writer: Arc::downgrade(&self.writer),
            cancelled: self.cancelled.clone(),
        }
    }

    /// Runs a text as it is, with all the statements it holds.
    pub async fn batch(&mut self, sql: &str) -> Result<()> {
        self.send(BATCH, &value::to_utf16(sql)).await
    }

    /// Runs an internal text to its end. Settings outlive it, unlike those of `run`.
    pub async fn execute(&mut self, sql: &str) -> Result<()> {
        self.batch(sql).await?;
        while !matches!(self.next().await?, Event::End) {}
        Ok(())
    }

    /// Runs an internal statement to its end, with values for `@p1`, `@p2`... Returns the rows of
    /// the last result.
    pub async fn run(&mut self, sql: &str, values: &[Cell]) -> Result<Vec<Vec<Cell>>> {
        Ok(self.read(sql, values).await?.1)
    }

    /// The same, with the columns.
    pub async fn read(
        &mut self,
        sql: &str,
        values: &[Cell],
    ) -> Result<(Arc<[Definition]>, Vec<Vec<Cell>>)> {
        let names: Vec<_> = (1..=values.len())
            .map(|i| format!("@p{i} nvarchar(max)"))
            .collect();
        let (sql, names) = (Some(sql.to_owned()), Some(names.join(", ")));
        let mut parameters = vec![Parameter::Text(&sql)];
        if !values.is_empty() {
            parameters.push(Parameter::Text(&names));
            parameters.extend(values.iter().map(Parameter::Text));
        }
        self.call(EXECUTE_SQL, &parameters).await?;
        let mut rows = vec![];
        loop {
            match self.next().await? {
                Event::Columns(_) => rows.clear(),
                Event::Row(row) => rows.push(row),
                Event::Done(_) => {}
                Event::End => return Ok((self.columns.clone(), rows)),
            }
        }
    }

    /// Opens a cursor that only reads. The server refuses to open one on anything else than a
    /// single SELECT, or a procedure made of one: `ALLOW_DIRECT`, which would run the rest without
    /// a cursor, is left out. The server adds a last column of its own, the state of the row.
    pub async fn open_cursor(&mut self, sql: &str) -> Result<(i32, Arc<[Definition]>)> {
        const FAST_FORWARD: i32 = 0x10;
        const READ_ONLY: i32 = 1;
        let sql = Some(sql.to_owned());
        let parameters = [
            Parameter::Number(0),
            Parameter::Text(&sql),
            Parameter::Number(FAST_FORWARD),
            Parameter::Number(READ_ONLY),
        ];
        self.columns = Arc::new([]);
        self.call(CURSOR_OPEN, &parameters).await?;
        while !matches!(self.next().await?, Event::End) {}
        match self.returned {
            Some(cursor) if cursor != 0 && self.columns.len() > 1 => {
                Ok((cursor, self.columns.clone()))
            }
            _ => Err(unexpected()),
        }
    }

    /// Asks for the next rows. None come after the last one.
    pub async fn fetch(&mut self, cursor: i32, rows: i32) -> Result<()> {
        const NEXT: i32 = 2;
        let parameters = [cursor, NEXT, 0, rows].map(Parameter::Number);
        self.call(CURSOR_FETCH, &parameters).await
    }

    pub async fn close_cursor(&mut self, cursor: i32) -> Result<()> {
        self.call(CURSOR_CLOSE, &[Parameter::Number(cursor)])
            .await?;
        while !matches!(self.next().await?, Event::End) {}
        Ok(())
    }

    async fn call(&mut self, procedure: u16, parameters: &[Parameter<'_>]) -> Result<()> {
        let mut body = vec![0xff, 0xff];
        body.extend(procedure.to_le_bytes());
        body.extend([0, 0]);
        for (index, parameter) in parameters.iter().enumerate() {
            // Without a name.
            body.push(0);
            match parameter {
                Parameter::Text(cell) => {
                    body.push(0);
                    value::write_text(&mut body, cell);
                }
                Parameter::Number(number) => {
                    // Only the handle of a new cursor is read back.
                    body.push(u8::from(procedure == CURSOR_OPEN && index == 0));
                    body.extend([0x26, 4, 4]);
                    body.extend(number.to_le_bytes());
                }
            }
        }
        self.send(CALL, &body).await
    }

    async fn send(&mut self, kind: u8, body: &[u8]) -> Result<()> {
        if self.busy {
            return Err(Error::Unsupported(
                "the previous statement is not done".into(),
            ));
        }
        // The only header that is needed: the transaction, and one request at a time.
        let mut message = vec![22, 0, 0, 0, 18, 0, 0, 0, 2, 0];
        message.extend(self.transaction);
        message.extend([1, 0, 0, 0]);
        message.extend(body);
        let mut writer = self.writer.lock().await;
        // Asked while nobody else can send: what stops a statement always comes after it.
        if self.cancelled.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        self.busy = true;
        (self.at, self.whole, self.returned) = (0, false, None);
        self.buffer.clear();
        write_message(&mut *writer, kind, &message, self.size).await
    }

    /// The next part of the answer. The errors of the server come at its end.
    pub async fn next(&mut self) -> Result<Event> {
        if self.ended {
            (self.ended, self.busy) = (false, false);
            return match ServerError::all(std::mem::take(&mut self.errors)) {
                Some(error) => Err(error),
                None => Ok(Event::End),
            };
        }
        loop {
            match self.u8().await? {
                0x81 => {
                    self.columns = self.read_columns().await?;
                    return Ok(Event::Columns(self.columns.clone()));
                }
                0xd1 => return self.read_row(false).await,
                0xd2 => return self.read_row(true).await,
                0xfd..=0xff => {
                    const MORE: u16 = 1;
                    const COUNTED: u16 = 0x10;
                    let status = self.u16().await?;
                    self.u16().await?;
                    let count = self.u64().await?;
                    self.ended = status & MORE == 0;
                    return Ok(Event::Done((status & COUNTED != 0).then_some(count)));
                }
                // What a procedure returns.
                0x79 => {
                    self.take(4).await?;
                }
                0xac => self.read_parameter().await?,
                0xaa => {
                    let length = self.u16().await?;
                    let error = ServerError::parse(self.take(length.into()).await?)?;
                    self.errors.push(error);
                }
                0xe3 => {
                    let length = self.u16().await?;
                    let change = self.take(length.into()).await?.to_vec();
                    self.change(&change)?;
                }
                // Messages, the version of the server, the order of the rows...
                0xa4 | 0xa5 | 0xa9 | 0xab | 0xad => {
                    let length = self.u16().await?;
                    self.take(length.into()).await?;
                }
                _ => return Err(unexpected()),
            }
        }
    }

    async fn read_columns(&mut self) -> Result<Arc<[Definition]>> {
        const NONE: u16 = 0xffff;
        let count = match self.u16().await? {
            NONE => 0,
            count => count,
        };
        let mut columns = vec![];
        for _ in 0..count {
            let type_ = self.read_type().await?;
            if type_.layout == Layout::Pointer {
                for _ in 0..self.u8().await? {
                    let length = self.u16().await?;
                    self.take(usize::from(length) * 2).await?;
                }
            }
            let name = self.short_text().await?;
            columns.push(Definition { name, type_ });
        }
        Ok(columns.into())
    }

    async fn read_type(&mut self) -> Result<Type> {
        let user_type = self.u32().await?;
        self.u16().await?;
        let mut type_ = Type::new(self.u8().await?, user_type)?;
        match type_.id {
            value::XML => {
                // The names of its schema.
                if self.u8().await? != 0 {
                    self.short_text().await?;
                    self.short_text().await?;
                    let length = self.u16().await?;
                    self.take(usize::from(length) * 2).await?;
                }
            }
            value::OBJECT => {
                self.u16().await?;
                self.short_text().await?;
                self.short_text().await?;
                type_.name = self.short_text().await?;
                let length = self.u16().await?;
                self.take(usize::from(length) * 2).await?;
            }
            _ => {
                let details = self.take(type_.details()).await?.to_vec();
                type_.describe(&details)?;
            }
        }
        Ok(type_)
    }

    async fn read_row(&mut self, compressed: bool) -> Result<Event> {
        let columns = self.columns.clone();
        let nulls = match compressed {
            true => self.take(columns.len().div_ceil(8)).await?.to_vec(),
            false => vec![],
        };
        let mut row = Vec::with_capacity(columns.len());
        for (index, column) in columns.iter().enumerate() {
            let null = compressed && nulls[index / 8] >> (index % 8) & 1 != 0;
            row.push(if null {
                None
            } else {
                self.read_value(&column.type_).await?
            });
        }
        Ok(Event::Row(row))
    }

    async fn read_value(&mut self, type_: &Type) -> Result<Cell> {
        let length = match type_.layout {
            Layout::Fixed(length) => length,
            Layout::Byte => match self.u8().await? {
                0 => return Ok(None),
                length => length.into(),
            },
            Layout::Short => match self.u16().await? {
                0xffff => return Ok(None),
                length => length.into(),
            },
            Layout::Variant => match self.u32().await? {
                0 => return Ok(None),
                length => length as usize,
            },
            Layout::Pointer => match self.u8().await? {
                0 => return Ok(None),
                length => {
                    // The pointer and a date, which say nothing.
                    self.take(usize::from(length) + 8).await?;
                    self.u32().await? as usize
                }
            },
            Layout::Parts => {
                if self.u64().await? == u64::MAX {
                    return Ok(None);
                }
                let mut bytes = vec![];
                loop {
                    match self.u32().await? {
                        0 => return type_.text(&bytes).map(Some),
                        length => bytes.extend_from_slice(self.take(length as usize).await?),
                    }
                }
            }
        };
        type_.text(self.take(length).await?).map(Some)
    }

    async fn read_parameter(&mut self) -> Result<()> {
        self.u16().await?;
        self.short_text().await?;
        self.u8().await?;
        let type_ = self.read_type().await?;
        let value = self.read_value(&type_).await?;
        self.returned = value.and_then(|value| value.parse().ok());
        Ok(())
    }

    /// What the server changed by itself.
    fn change(&mut self, change: &[u8]) -> Result<()> {
        let (kind, rest) = change.split_first().ok_or_else(unexpected)?;
        match kind {
            // The size of the packets, as text.
            4 => {
                let length = usize::from(*rest.first().ok_or_else(unexpected)?) * 2;
                let size = value::utf16(rest.get(1..=length).ok_or_else(unexpected)?);
                let size = size.parse().map_err(|_| unexpected())?;
                if !(512..=32767).contains(&size) {
                    return Err(unexpected());
                }
                self.size = size;
            }
            8 => {
                let id = rest.get(1..9).and_then(|id| id.try_into().ok());
                self.transaction = id.ok_or_else(unexpected)?;
            }
            9 | 10 | 17 => self.transaction = [0; 8],
            20 => {
                // The protocol, the port, then the name after its length.
                let port = rest.get(3..5).ok_or_else(unexpected)?;
                let port = u16::from_le_bytes([port[0], port[1]]);
                let length = rest.get(5..7).ok_or_else(unexpected)?;
                let length = usize::from(u16::from_le_bytes([length[0], length[1]])) * 2;
                let name = rest.get(7..7 + length).ok_or_else(unexpected)?;
                self.route = Some(format!("{}, port {port}", value::utf16(name)));
            }
            _ => {}
        }
        Ok(())
    }

    /// The next bytes of the answer, however many packets they come in.
    async fn take(&mut self, length: usize) -> Result<&[u8]> {
        while self.buffer.len() - self.at < length {
            if self.whole {
                return Err(unexpected());
            }
            self.buffer.drain(..self.at);
            self.at = 0;
            self.whole = read_packet(&mut self.reader, &mut self.buffer).await?;
        }
        let start = self.at;
        self.at += length;
        Ok(&self.buffer[start..self.at])
    }

    async fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        self.take(N).await?.try_into().map_err(|_| unexpected())
    }

    async fn u8(&mut self) -> Result<u8> {
        Ok(self.array::<1>().await?[0])
    }

    async fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.array().await?))
    }

    async fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.array().await?))
    }

    async fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.array().await?))
    }

    /// Text of 255 characters at most, after its length.
    async fn short_text(&mut self) -> Result<String> {
        let length = self.u8().await?;
        Ok(value::utf16(self.take(usize::from(length) * 2).await?))
    }
}

/// The message that signs in.
fn login(config: &ConnectConfig, database: &str) -> Result<Vec<u8>> {
    const VERSION: u32 = 0x7400_0004;
    /// The size of packets that Rowdeo asks for.
    const SIZE: u32 = 8000;
    /// An unknown database is an error, not a reason to use another one.
    const DATABASE_OR_FAIL: u8 = 0x20 | 0x40 | 0x80;
    /// The settings of ODBC: those of the standard, and texts that are never cut.
    const ODBC: u8 = 0x03;
    const FIXED: usize = 94;

    let mut password = value::to_utf16(config.password.expose());
    for byte in &mut password {
        *byte = byte.rotate_left(4) ^ 0xa5;
    }
    let texts = [
        // The name of this computer is nobody's business.
        vec![],
        value::to_utf16(&config.user),
        password,
        value::to_utf16("Rowdeo"),
        value::to_utf16(&config.host),
        vec![],
        value::to_utf16("Rowdeo"),
        vec![],
        value::to_utf16(database),
    ];
    if texts.iter().any(|text| text.len() > 2 * 128) {
        return Err(Error::Unsupported(
            "SQL Server takes no user, password, host or database longer than 128 characters"
                .into(),
        ));
    }
    let mut fixed = vec![];
    for number in [VERSION, SIZE, 0, 0, 0] {
        fixed.extend(number.to_le_bytes());
    }
    fixed.extend([DATABASE_OR_FAIL, ODBC, 0, 0]);
    // The time zone, and English for the messages.
    fixed.extend(0u32.to_le_bytes());
    fixed.extend(0x409u32.to_le_bytes());
    let mut place = FIXED;
    let mut put = |length: usize| {
        let [place_of, count] = [place, length / 2].map(|n| (n as u16).to_le_bytes());
        place += length;
        [place_of, count].concat()
    };
    for text in &texts {
        fixed.extend(put(text.len()));
    }
    fixed.extend([0; 6]);
    // Neither a Windows account, nor a file, nor a new password.
    for _ in 0..3 {
        fixed.extend(put(0));
    }
    fixed.extend([0; 4]);
    fixed.extend(texts.concat());
    let length = (fixed.len() as u32 + 4).to_le_bytes();
    Ok([&length[..], &fixed].concat())
}

impl ServerError {
    fn parse(token: &[u8]) -> Result<Self> {
        let number = token.get(..4).and_then(|n| n.try_into().ok());
        let length = token.get(6..8).ok_or_else(unexpected)?;
        let length = usize::from(u16::from_le_bytes([length[0], length[1]])) * 2;
        let message = token.get(8..8 + length).ok_or_else(unexpected)?;
        // Then the names of the server and of the procedure: a line in a procedure is not one of the
        // statement.
        let names = token.get(8 + length..).unwrap_or_default();
        let after_name = |names: &[u8]| Some(1 + usize::from(*names.first()?) * 2);
        let line = after_name(names).and_then(|at| {
            let procedure = names.get(at..)?;
            let line = procedure.get(after_name(procedure)?..)?.get(..4)?;
            let line = u32::from_le_bytes(line.try_into().ok()?);
            (procedure[0] == 0 && line > 0).then_some(line as usize)
        });
        Ok(Self {
            number: i32::from_le_bytes(number.ok_or_else(unexpected)?),
            message: value::utf16(message),
            line,
        })
    }

    /// The first one says what is wrong, and the others often what came of it.
    fn all(errors: Vec<Self>) -> Option<Error> {
        /// "The cursor was not declared."
        const NO_CURSOR: i32 = 16945;
        let ServerError {
            number: code, line, ..
        } = *errors.first()?;
        let messages: Vec<_> = errors
            .into_iter()
            .filter(|error| error.number != NO_CURSOR || code == NO_CURSOR)
            .map(|error| error.message)
            .collect();
        Some(Error::Server {
            code: Some(code.to_string()),
            message: messages.join("\n"),
            line,
        })
    }
}

pub fn lost(error: std::io::Error) -> Error {
    Error::Connection(format!("the connection to the server was lost: {error}"))
}

pub fn unexpected() -> Error {
    Error::Connection("the server sent something unexpected".into())
}
