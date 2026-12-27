//! With the real `mysqldump` and `mariadb-dump`, against the servers of testdata/mysql/compose.yml.
//! `testdata/mysql/tools` runs those of their images. `testdata/mysql/linux.sh` runs these tests on
//! Linux, with TLS and one server at a time (`ROWDEO_MY_PRODUCT`).
#![cfg(unix)]

use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use rowdeo_core::{
    ConnectConfig, Error, Secret, Session, Tls,
    backup::{Copied, Copying, Place},
};
use rowdeo_mysql::MysqlDriver;
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
    net::{TcpListener, TcpStream},
    time::sleep,
};

struct Server {
    product: String,
    port: u16,
}

/// Those to test, one after the other.
fn servers() -> Vec<Server> {
    if let Ok(product) = env::var("ROWDEO_MY_PRODUCT") {
        return vec![Server {
            product,
            port: 3306,
        }];
    }
    [("mysql", 55500), ("mariadb", 55501)]
        .map(|(product, port)| Server {
            product: product.into(),
            port,
        })
        .into()
}

impl Server {
    fn config(&self, database: &str) -> ConnectConfig {
        ConnectConfig {
            host: env::var("ROWDEO_MY_HOST").unwrap_or_else(|_| "127.0.0.1".into()),
            port: self.port,
            user: "rowdeo".into(),
            file: None,
            password: Secret::new("rowdeo_dev"),
            database: Some(database.into()),
            tls: match env::var_os("ROWDEO_MY_HOST") {
                Some(_) => Tls::Verify,
                None => Tls::Disable,
            },
            read_only: false,
            cluster: Default::default(),
        }
    }

    async fn open(&self, config: ConnectConfig) -> Arc<dyn Session> {
        rowdeo_testkit::connect(&MysqlDriver, &self.product, config)
            .await
            .expect("the server of testdata/mysql/compose.yml must be running")
    }

    /// The official client, as the wiki says to use it.
    fn client(&self, database: &str, file: &Path) {
        let config = self.config(database);
        let mut client = Command::new(tools().join(&self.product))
            .args(["--no-defaults", "--binary-mode", "--local-infile=0"])
            .args(["--protocol=TCP", "--user=rowdeo"])
            .arg(format!("--host={}", config.host))
            .arg(format!("--port={}", config.port))
            .arg(database)
            .env("MYSQL_PWD", "rowdeo_dev")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = client.stdin.take().unwrap();
        input.write_all(&fs::read(file).unwrap()).unwrap();
        drop(input);
        assert!(client.wait().unwrap().success());
    }
}

async fn run(session: &Arc<dyn Session>, statements: &[&str]) -> Vec<String> {
    let mut execution = session.open().await.unwrap();
    let mut texts = vec![];
    for statement in statements {
        let started = execution.start(statement).await;
        started.unwrap_or_else(|error| panic!("{statement}: {error}"));
        loop {
            let batch = execution.next_batch(1000).await.unwrap();
            texts.extend(batch.rows.iter().flatten().flatten().cloned());
            if batch.done {
                break;
            }
        }
    }
    texts
}

fn tools() -> PathBuf {
    let ours = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/mysql/tools");
    env::var_os("ROWDEO_MY_TOOLS").map_or(ours, PathBuf::from)
}

fn place(database: &str) -> Place {
    Place {
        database: Some(database.into()),
        tools: Some(tools()),
    }
}

fn quoted(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

/// Databases of one test, made again at the start and removed at the end.
struct Scratch {
    admin: Arc<dyn Session>,
    folder: TempDir,
    names: Vec<String>,
}

impl Scratch {
    async fn new(server: &Server, names: &[&str], statements: &[&str]) -> Self {
        let scratch = Self {
            // Only this account can give rights.
            admin: server
                .open(ConnectConfig {
                    user: "root".into(),
                    ..server.config("information_schema")
                })
                .await,
            folder: TempDir::new().unwrap(),
            names: names.iter().map(ToString::to_string).collect(),
        };
        scratch.clean().await;
        for name in names {
            run(
                &scratch.admin,
                &[&format!("CREATE DATABASE {}", quoted(name))],
            )
            .await;
        }
        run(&server.open(server.config(names[0])).await, statements).await;
        scratch
    }

    async fn clean(&self) {
        for name in &self.names {
            let drop = format!("DROP DATABASE IF EXISTS {}", quoted(name));
            run(&self.admin, &[&drop]).await;
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn files(&self) -> usize {
        fs::read_dir(self.folder.path()).unwrap().count()
    }

    async fn backup(&self, session: &Arc<dyn Session>, to: &str) -> Result<Copied, Error> {
        let to = self.file(to);
        session
            .backup(&place(&self.names[0]), &to, Arc::default())
            .await
    }
}

const SOURCE: &[&str] = &[
    "CREATE TABLE `Odd ``name` (id int AUTO_INCREMENT PRIMARY KEY, t longtext COMMENT 'a\nCREATE TABLE `x`', b blob, j json,
        f float, g int GENERATED ALWAYS AS (length(b) * 2) STORED, at timestamp(6) NULL)",
    "INSERT INTO `Odd ``name` (t, b, j, f, at) VALUES ('é 密 😀\n''\"\\\\\nCREATE TABLE `z` (', x'00ff0a27', '[1, \"é\"]', 1.17549e-38, '2026-07-01 12:00:00.123456'),
        (NULL, NULL, NULL, NULL, NULL), (REPEAT('long ', 100000), '', '{}', 0, NULL)",
    "CREATE TABLE child (parent int, FOREIGN KEY (parent) REFERENCES `Odd ``name` (id))",
    "INSERT INTO child SELECT id FROM `Odd ``name`",
    "CREATE TABLE old (a int) ENGINE=MyISAM",
    "INSERT INTO old VALUES (1), (2)",
    "CREATE TABLE merged (a int) ENGINE=MRG_MyISAM UNION=(old)",
    "CREATE VIEW v AS SELECT w.t FROM `Odd ``name` w",
    "CREATE VIEW a_first AS SELECT * FROM v",
    "CREATE TRIGGER tr BEFORE INSERT ON old FOR EACH ROW BEGIN\nDECLARE x int;\nSET new.a = 40; END",
    "CREATE FUNCTION f() RETURNS int DETERMINISTIC RETURN 7",
    "CREATE PROCEDURE p() BEGIN\nCREATE TABLE `no` (a int); END",
    "CREATE EVENT e ON SCHEDULE EVERY 1 DAY DISABLE DO DELETE FROM old",
];

const READ: &[&str] = &[
    "SELECT id, t, HEX(b), j, f, g, at FROM `Odd ``name` ORDER BY id",
    "SELECT COUNT(*), SUM(parent) FROM child",
    "SELECT COUNT(*) FROM a_first",
    "SELECT f()",
    "INSERT INTO old VALUES (3)",
    "SELECT a FROM merged ORDER BY a",
    "SELECT EVENT_NAME, STATUS FROM information_schema.EVENTS WHERE EVENT_SCHEMA = DATABASE()",
];

#[tokio::test]
async fn backs_up_what_the_official_client_brings_back() {
    for server in servers() {
        let (from, to) = ("--rowdeo bk `é", "rowdeo_bk_new");
        let scratch = Scratch::new(&server, &[from, to], SOURCE).await;
        let reader = server
            .open(ConnectConfig {
                read_only: true,
                ..server.config("information_schema")
            })
            .await;
        let contents = reader.contents(&place(from)).await.unwrap();
        let holds = [
            "3 tables, with their rows",
            "1 table without its rows",
            "2 views",
            "1 trigger",
            "2 functions and procedures",
            "1 scheduled event",
        ];
        assert_eq!(contents.holds, holds);
        assert_eq!(contents.warning, None);
        assert_eq!(contents.extension, Some("sql"));
        let notes = contents.notes.join("\n");
        assert!(notes.contains("1 table has no transactions"), "{notes}");
        assert!(notes.contains("does not restore"), "{notes}");

        let copied = scratch.backup(&reader, "a backup.sql").await.unwrap();
        let file = scratch.file("a backup.sql");
        assert_eq!(
            (copied.holds.as_slice(), copied.notes),
            (&holds.map(String::from)[..], None)
        );
        assert_eq!(copied.bytes, fs::metadata(&file).unwrap().len());
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let refused = scratch.backup(&reader, "a backup.sql").await.unwrap_err();
        assert!(
            refused.to_string().contains("never writes over"),
            "{refused}"
        );
        assert_eq!(scratch.files(), 1);
        let text = fs::read(&file).unwrap();
        let text = String::from_utf8_lossy(&text);
        for no in [
            "DROP TABLE",
            "CREATE DATABASE",
            "USE `",
            "GTID_PURGED",
            "rowdeo_dev",
        ] {
            assert!(!text.contains(no), "{no}");
        }

        server.client(to, &file);
        let [first, second] = [
            server.open(server.config(from)).await,
            server.open(server.config(to)).await,
        ];
        assert_eq!(run(&second, READ).await, run(&first, READ).await);
        // There is no restore here, and a database that is not there is said to be so.
        assert!(scratch.admin.archive(&place(to), &file).await.is_err());
        let refused = reader.contents(&place("rowdeo_bk_none")).await.unwrap_err();
        assert!(refused.to_string().contains("no database"), "{refused}");
        scratch.clean().await;
    }
}

#[tokio::test]
async fn counts_what_only_mariadb_has() {
    for server in servers() {
        if server.product != "mariadb" {
            continue;
        }
        let sql = &[
            "CREATE SEQUENCE s",
            "CREATE TABLE kept (a int) WITH SYSTEM VERSIONING",
            "INSERT INTO kept VALUES (1)",
            "UPDATE kept SET a = 2",
            "SET sql_mode = ORACLE",
            "CREATE PACKAGE pack AS FUNCTION f RETURN int; END",
            "CREATE PACKAGE BODY pack AS FUNCTION f RETURN int AS BEGIN RETURN 7; END; END",
        ];
        let names = ["rowdeo_bk_maria", "rowdeo_bk_maria2"];
        let scratch = Scratch::new(&server, &names, sql).await;
        let session = server.open(server.config(names[0])).await;
        let contents = session.contents(&place(names[0])).await.unwrap();
        let left = contents.leaves_out.join("\n");
        assert!(left.contains("The past rows"), "{left}");
        let copied = scratch.backup(&session, "maria.sql").await.unwrap();
        assert_eq!(copied.holds, contents.holds);
        assert_eq!(
            copied.holds,
            [
                "1 table, with its rows",
                "1 sequence",
                "2 functions and procedures"
            ]
        );
        server.client(names[1], &scratch.file("maria.sql"));
        let restored = server.open(server.config(names[1])).await;
        let read = ["SELECT a FROM kept FOR SYSTEM_TIME ALL", "SELECT pack.f()"];
        assert_eq!(run(&restored, &read).await, ["2", "7"]);
        scratch.clean().await;
    }
}

#[tokio::test]
async fn gives_every_password_and_never_shows_it() {
    for server in servers() {
        let sql = &[
            "CREATE TABLE mine AS SELECT 1 AS a",
            "CREATE TRIGGER tr BEFORE INSERT ON mine FOR EACH ROW SET new.a = 1",
            "CREATE FUNCTION f() RETURNS int DETERMINISTIC RETURN 7",
        ];
        let scratch = Scratch::new(&server, &["rowdeo_bk_pw"], sql).await;
        let role = async |sql: &str| run(&scratch.admin, &[sql]).await;
        role("DROP USER IF EXISTS rowdeo_bk_user").await;
        role("CREATE USER rowdeo_bk_user").await;
        role("GRANT SELECT, EVENT, SHOW VIEW ON rowdeo_bk_pw.* TO rowdeo_bk_user").await;
        let connect = async |password: &str| {
            let written = password.replace('\\', "\\\\").replace('\'', "''");
            role(&format!(
                "ALTER USER rowdeo_bk_user IDENTIFIED BY '{written}'"
            ))
            .await;
            server
                .open(ConnectConfig {
                    user: "rowdeo_bk_user".into(),
                    password: Secret::new(password),
                    ..server.config("rowdeo_bk_pw")
                })
                .await
        };
        for (at, password) in [
            r#"q'u"o`te"#,
            r#""quoted""#,
            r"back\slash\n\",
            "#hash;$(id) %s",
            "  spaces  ",
            "accentué ñ 密",
            "a:b\tc=d",
            "[client]",
        ]
        .into_iter()
        .enumerate()
        {
            let session = connect(password).await;
            let copied = scratch.backup(&session, &format!("{at}.sql")).await;
            assert_eq!(copied.unwrap().holds, ["1 table, with its rows"]);
            // It does not get in any more.
            role("ALTER USER rowdeo_bk_user IDENTIFIED BY 'another'").await;
            let refused = scratch.backup(&session, "no.sql").await.unwrap_err();
            let refused = refused.to_string();
            assert!(refused.contains("Access denied"), "{refused}");
            assert!(!refused.contains(password.trim()), "{refused}");
        }
        assert_eq!(scratch.files(), 8);
        let session = connect("two\nlines").await;
        let refused = session.contents(&place("rowdeo_bk_pw")).await.unwrap_err();
        assert!(refused.to_string().contains("line break"), "{refused}");
        let refused = scratch.backup(&session, "no.sql").await.unwrap_err();
        assert!(refused.to_string().contains("line break"), "{refused}");
        assert_eq!(scratch.files(), 8);

        // The tool said nothing of the trigger, nor of the function: Rowdeo does.
        let session = connect("plain").await;
        let warning = session
            .contents(&place("rowdeo_bk_pw"))
            .await
            .unwrap()
            .warning;
        let warning = warning.unwrap();
        assert!(
            warning.contains("whole database: TRIGGER, EXECUTE."),
            "{warning}"
        );
        role("GRANT ALL ON rowdeo_bk_pw.* TO rowdeo_bk_user").await;
        let session = connect("plain").await;
        let contents = session.contents(&place("rowdeo_bk_pw")).await.unwrap();
        assert_eq!(contents.warning, None);
        // It may run the function, but not read what it does.
        role("REVOKE ALL ON rowdeo_bk_pw.* FROM rowdeo_bk_user").await;
        role("GRANT SELECT, EVENT, SHOW VIEW, EXECUTE ON rowdeo_bk_pw.* TO rowdeo_bk_user").await;
        let session = connect("plain").await;
        let refused = scratch.backup(&session, "no.sql").await.unwrap_err();
        assert!(
            refused.to_string().contains("insufficient privileges"),
            "{refused}"
        );
        assert_eq!(scratch.files(), 8);
        scratch.clean().await;
        role("DROP USER rowdeo_bk_user").await;
    }
}

#[tokio::test]
async fn stops_and_leaves_nothing() {
    for server in servers() {
        // A view that the server takes a minute to describe would be simulated: a lock is real.
        let sql = &["CREATE TABLE t AS SELECT 1 AS a"];
        let scratch = Scratch::new(&server, &["rowdeo_bk_stop"], sql).await;
        let session = server.open(server.config("rowdeo_bk_stop")).await;
        let mut holder = session.open().await.unwrap();
        holder.start("LOCK TABLES t WRITE").await.unwrap();
        while !holder.next_batch(1).await.unwrap().done {}
        let copying = Arc::<Copying>::default();
        let waiting = "SELECT COUNT(*) FROM information_schema.PROCESSLIST
            WHERE DB = 'rowdeo_bk_stop' AND STATE LIKE 'Waiting for table%'";
        let stopping = async {
            let since = Instant::now();
            while run(&scratch.admin, &[waiting]).await != ["1"] {
                assert!(since.elapsed() < Duration::from_secs(60), "it never waited");
                sleep(Duration::from_millis(50)).await;
            }
            copying.stop();
            Instant::now()
        };
        let (place, to) = (place("rowdeo_bk_stop"), scratch.file("no.sql"));
        let backing_up = session.backup(&place, &to, copying.clone());
        let (stopped, since) = tokio::join!(backing_up, stopping);
        assert!(matches!(stopped, Err(Error::Cancelled)), "{stopped:?}");
        assert!(since.elapsed() < Duration::from_secs(3), "{since:?}");
        assert_eq!(scratch.files(), 0);
        drop(holder);

        // A view of a table that is not there any more.
        run(
            &session,
            &["CREATE VIEW lost AS SELECT a FROM t", "DROP TABLE t"],
        )
        .await;
        let refused = scratch.backup(&session, "no.sql").await.unwrap_err();
        assert!(refused.to_string().contains("lost"), "{refused}");
        assert_eq!(scratch.files(), 0);
        scratch.clean().await;
    }
}

#[tokio::test]
async fn only_runs_the_right_tool() {
    use std::os::unix::fs::PermissionsExt;
    for server in servers() {
        let session = server.open(server.config("information_schema")).await;
        let folder = TempDir::new().unwrap();
        let place = Place {
            database: Some("mysql".into()),
            tools: Some(folder.path().to_owned()),
        };
        let maria = server.product == "mariadb";
        let name = if maria { "mariadb-dump" } else { "mysqldump" };
        let refusal = async || session.contents(&place).await.unwrap_err().to_string();
        let refused = refusal().await;
        assert!(
            refused.starts_with(&format!("{name} was not found in")),
            "{refused}"
        );
        let install = |about: &str| {
            let path = folder.path().join(name);
            fs::write(&path, format!("#!/bin/sh\necho '{about}'\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        };
        let (other, old) = match maria {
            true => (
                "mariadb-dump  Ver 99.1 for Linux",
                "mariadb-dump  Ver 10.19 Distrib 10.6.12-MariaDB, for Linux",
            ),
            false => (
                "mysqldump from 12.3.4-MariaDB, client 10.20 for Linux",
                "mysqldump  Ver 5.7.44 for Linux",
            ),
        };
        install(other);
        let refused = refusal().await;
        assert!(refused.contains("was not found"), "{refused}");
        install(old);
        let refused = refusal().await;
        assert!(refused.contains("is too old"), "{refused}");

        // The type of the connection does not match the server.
        let wrong = Server {
            product: if maria { "mysql" } else { "mariadb" }.into(),
            port: server.port,
        };
        let session = wrong.open(server.config("information_schema")).await;
        let refused = session.contents(&place).await.unwrap_err().to_string();
        assert!(refused.starts_with("This server is not"), "{refused}");
    }
}

/// Between Rowdeo and the server. When `strips`, the server seems to have no TLS.
async fn relay(host: String, port: u16, strips: Arc<AtomicBool>) -> u16 {
    let listener = TcpListener::bind((&*host, 0)).await.unwrap();
    let here = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut client, _) = listener.accept().await.unwrap();
            let mut server = TcpStream::connect((&*host, port)).await.unwrap();
            let strips = strips.load(Relaxed);
            tokio::spawn(async move {
                let mut greeting = vec![0; server.read_u32_le().await? as usize & 0xff_ffff];
                server.read_exact(&mut greeting).await?;
                if strips {
                    let version = greeting.iter().skip(1).position(|byte| *byte == 0);
                    // After the version: a number, a part of the nonce, a zero, and the flags.
                    greeting[version.unwrap() + 2 + 4 + 8 + 1 + 1] &= !8;
                }
                client.write_u32_le(greeting.len() as u32).await?;
                client.write_all(&greeting).await?;
                copy_bidirectional(&mut client, &mut server).await
            });
        }
    });
    here
}

#[tokio::test]
#[ignore = "run by testdata/mysql/linux.sh, which makes the certificates"]
async fn checks_the_server_as_strictly_as_rowdeo() {
    let server = servers().remove(0);
    let strips = Arc::new(AtomicBool::new(false));
    let mut config = server.config("information_schema");
    config.port = relay(config.host.clone(), config.port, strips.clone()).await;
    let session = server.open(config).await;
    let direct = server.open(server.config("information_schema")).await;
    let mut before = direct.open().await.unwrap();
    let scratch = Scratch::new(
        &server,
        &["rowdeo_bk_tls"],
        &["CREATE TABLE t AS SELECT 1 AS a"],
    )
    .await;
    let mut serve = async |certificate: &str| {
        for kind in ["pem", "key"] {
            let from = format!("/work/{certificate}.{kind}");
            fs::copy(from, format!("/tls/server.{kind}")).unwrap();
        }
        let reload = match &*server.product {
            "mariadb" => "FLUSH SSL",
            _ => "ALTER INSTANCE RELOAD TLS",
        };
        before.start(reload).await.unwrap();
        while !before.next_batch(1).await.unwrap().done {}
    };
    scratch.backup(&session, "good").await.unwrap();
    // Rowdeo itself would refuse these: it only stays on the connection that it opened before.
    let refused = async |why: &str| {
        assert!(session.open().await.is_err());
        let refused = scratch.backup(&session, "no").await.unwrap_err();
        let refused = refused.to_string();
        assert!(refused.contains("dump failed"), "{refused}");
        assert!(refused.to_lowercase().contains(why), "{refused}");
    };
    serve("stranger").await;
    refused("certificate").await;
    serve("alone").await;
    refused("certificate").await;
    serve("misnamed").await;
    refused(match &*server.product {
        "mariadb" => "hostname",
        _ => "certificate",
    })
    .await;
    serve("good").await;
    scratch.backup(&session, "again").await.unwrap();
    strips.store(true, Relaxed);
    refused("ssl").await;
    strips.store(false, Relaxed);
    // Nothing to check the server with: this is never a reason to check less.
    let trusted = env::var_os("SSL_CERT_FILE").unwrap();
    let roots = fs::read(&trusted).unwrap();
    fs::write(&trusted, "").unwrap();
    let failed = scratch.backup(&session, "no").await.unwrap_err();
    assert!(failed.to_string().contains("could not be read"), "{failed}");
    fs::write(&trusted, roots).unwrap();
    assert_eq!(scratch.files(), 2);
    scratch.clean().await;
}
