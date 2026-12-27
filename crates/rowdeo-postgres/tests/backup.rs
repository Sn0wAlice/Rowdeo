//! With the real `pg_dump` and `pg_restore`, against the server of testdata/postgres/compose.yml.
//! `testdata/postgres/tools` runs those of its image; `ROWDEO_PG_TOOLS` gives another folder.
//! `testdata/postgres/linux.sh` runs them on Linux, with TLS.
#![cfg(unix)]

use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use rowdeo_core::{
    ConnectConfig, Error, Secret, Session, Tls,
    backup::{Copied, Copying, Place},
};
use rowdeo_postgres::PostgresDriver;
use tempfile::TempDir;
use tokio::time::sleep;

fn config(database: &str) -> ConnectConfig {
    let port = env::var("ROWDEO_PG_PORT").map_or(55432, |port| port.parse().unwrap());
    ConnectConfig {
        host: env::var("ROWDEO_PG_HOST").unwrap_or_else(|_| "127.0.0.1".into()),
        port,
        user: "rowdeo".into(),
        file: None,
        password: Secret::new("rowdeo_dev"),
        database: Some(database.into()),
        tls: match env::var_os("ROWDEO_PG_TLS") {
            Some(_) => Tls::Verify,
            None => Tls::Disable,
        },
        read_only: false,
        cluster: Default::default(),
    }
}

async fn open(config: ConnectConfig) -> Arc<dyn Session> {
    rowdeo_testkit::connect(&PostgresDriver, "postgres", config)
        .await
        .expect("the database of testdata/postgres/compose.yml must be running")
}

async fn run(session: &Arc<dyn Session>, sql: &str) -> Vec<String> {
    let mut execution = session.open().await.unwrap();
    let mut texts = vec![];
    for statement in rowdeo_core::Driver::split(&PostgresDriver, sql) {
        execution.start(statement).await.unwrap();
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

fn place(database: &str) -> Place {
    let ours = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/postgres/tools");
    Place {
        database: Some(database.into()),
        tools: Some(env::var_os("ROWDEO_PG_TOOLS").map_or(ours, PathBuf::from)),
    }
}

/// Databases of one test, made again at the start and removed at the end.
struct Scratch {
    admin: Arc<dyn Session>,
    folder: TempDir,
    names: Vec<String>,
}

impl Scratch {
    async fn new(source: &str, others: &[&str], sql: &str) -> Self {
        let admin = open(config("rowdeo")).await;
        let mut names = vec![source.to_owned()];
        names.extend(others.iter().map(ToString::to_string));
        let scratch = Self {
            admin,
            folder: TempDir::new().unwrap(),
            names,
        };
        scratch.clean().await;
        run(&scratch.admin, &format!("CREATE DATABASE \"{source}\"")).await;
        run(&open(config(source)).await, sql).await;
        scratch
    }

    async fn clean(&self) {
        for name in &self.names {
            let drop = format!("DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)");
            run(&self.admin, &drop).await;
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn files(&self) -> Vec<String> {
        let entries = fs::read_dir(self.folder.path()).unwrap();
        let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<_> = names.collect();
        names.sort();
        names
    }

    async fn exists(&self, name: &str) -> bool {
        let sql = format!("SELECT count(*) FROM pg_database WHERE datname = '{name}'");
        run(&self.admin, &sql).await == ["1"]
    }

    async fn backup(&self, source: &str, to: &str) -> Result<Copied, Error> {
        let to = self.file(to);
        self.admin.backup(&place(source), &to, Arc::default()).await
    }
}

const SOURCE: &str = r#"
CREATE TYPE mood AS ENUM ('sad', 'ok');
CREATE TABLE "Odd ""name" (id int GENERATED ALWAYS AS IDENTITY PRIMARY KEY, m mood, t text, b bytea);
INSERT INTO "Odd ""name" (m, t, b) SELECT 'ok', repeat('é\n''', g), '\x00ff' FROM generate_series(1, 500) g;
CREATE TABLE child (parent int REFERENCES "Odd ""name", at timestamptz DEFAULT now());
INSERT INTO child SELECT id FROM "Odd ""name";
CREATE VIEW v AS SELECT t FROM "Odd ""name";
CREATE MATERIALIZED VIEW mv AS SELECT count(*) AS n FROM child;
CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN new; END $$;
CREATE TRIGGER tr BEFORE INSERT ON child FOR EACH ROW EXECUTE FUNCTION f();
SELECT lo_from_bytea(0, 'large')::text
"#;

const READ: &str = r#"
SELECT md5(string_agg(o::text, ',' ORDER BY id)) FROM "Odd ""name" o;
SELECT n::text FROM mv;
SELECT convert_from(lo_get(oid), 'UTF8') FROM pg_largeobject_metadata;
INSERT INTO "Odd ""name" (m) VALUES ('sad') RETURNING id::text
"#;

#[tokio::test]
async fn backs_up_and_restores() {
    let (from, to) = ("rowdeo bk's \\ é", "rowdeo bk \"new\"");
    let scratch = Scratch::new(from, &["rowdeo bk \"\"new\"\""], SOURCE).await;
    let reader = open(ConnectConfig {
        read_only: true,
        ..config("rowdeo")
    })
    .await;
    let contents = reader.contents(&place(from)).await.unwrap();
    assert_eq!(
        contents.holds,
        [
            "2 tables, with their rows",
            "1 view",
            "1 materialized view",
            "1 sequence",
            "1 function or procedure",
            "1 trigger",
            "1 large object",
        ]
    );
    assert!(contents.tool.unwrap().starts_with("pg_dump "));
    assert!(contents.bytes > 0);

    let file = scratch.file("a backup.dump");
    let copying = Arc::<Copying>::default();
    let copied = reader.backup(&place(from), &file, copying).await.unwrap();
    assert_eq!(copied.notes, None);
    assert_eq!(copied.bytes, fs::metadata(&file).unwrap().len());
    assert_eq!(copied.holds[..2], contents.holds[..2]);
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let refused = scratch.backup(from, "a backup.dump").await.unwrap_err();
    assert!(
        refused.to_string().contains("never writes over"),
        "{refused}"
    );
    assert_eq!(scratch.files(), ["a backup.dump"]);

    // Read-only: neither reviewed nor restored.
    assert!(reader.archive(&place(""), &file).await.is_err());
    let refused = reader.restore(&place(to), &file, Arc::default()).await;
    assert!(refused.unwrap_err().to_string().contains("read-only"));

    let archive = scratch.admin.archive(&place(""), &file).await.unwrap();
    assert_eq!(archive.holds, copied.holds);
    let is_there = |part: &str| archive.entries.iter().any(|entry| entry.starts_with(part));
    assert!(is_there("TABLE public child "), "{:?}", archive.entries);
    // This account is a superuser.
    assert!(
        archive
            .warning
            .unwrap()
            .contains("run programs on the server")
    );

    let restored = scratch
        .admin
        .restore(&place(to), &file, Arc::default())
        .await;
    assert_eq!(restored.unwrap().holds, contents.holds);
    let [first, second] = [open(config(from)).await, open(config(to)).await];
    assert_eq!(run(&second, READ).await, run(&first, READ).await);

    // Never into one that is there, which stays as it is.
    let refused = scratch
        .admin
        .restore(&place(to), &file, Arc::default())
        .await;
    assert!(refused.unwrap_err().to_string().contains("already exists"));
    assert_eq!(run(&second, "SELECT count(*) FROM child").await, ["500"]);
    drop((first, second));
    scratch.clean().await;
}

#[tokio::test]
async fn a_failed_restore_leaves_nothing() {
    // The function only works where it was written, and is slow in one place.
    let sql = "CREATE TABLE t AS SELECT 1 AS a;
        CREATE FUNCTION picky() RETURNS int LANGUAGE plpgsql AS $$ BEGIN
            IF current_database() = 'rowdeo_bk_slow' THEN PERFORM pg_sleep(60); END IF;
            IF current_database() <> 'rowdeo_bk_picky' THEN RAISE 'not here'; END IF;
            RETURN 1; END $$;
        CREATE MATERIALIZED VIEW m AS SELECT public.picky()";
    let others = ["rowdeo_bk_other", "rowdeo_bk_slow"];
    let scratch = Scratch::new("rowdeo_bk_picky", &others, sql).await;
    scratch.backup("rowdeo_bk_picky", "p.dump").await.unwrap();
    let file = scratch.file("p.dump");
    let restore = async |to: &str, file: &Path, copying| {
        let restored = scratch.admin.restore(&place(to), file, copying).await;
        restored.unwrap_err()
    };
    let refused = restore("rowdeo_bk_other", &file, Arc::default()).await;
    let refused = refused.to_string();
    assert!(refused.starts_with("pg_restore failed\n"), "{refused}");
    assert!(refused.contains("not here") && !refused.contains("Password"));
    assert!(!scratch.exists("rowdeo_bk_other").await);

    // Half of a file, and something else.
    let bytes = fs::read(&file).unwrap();
    for part in [
        &bytes[..bytes.len() - 40],
        b"SELECT 1;\n\\! touch /tmp/no\n",
    ] {
        fs::write(scratch.file("part"), part).unwrap();
        restore("rowdeo_bk_other", &scratch.file("part"), Arc::default()).await;
        assert!(!scratch.exists("rowdeo_bk_other").await);
    }

    // Cancelled while the server is busy.
    let copying = Arc::<Copying>::default();
    let stopping = async {
        let busy = "SELECT count(*) FROM pg_stat_activity
            WHERE datname = 'rowdeo_bk_slow' AND wait_event = 'PgSleep'";
        while run(&scratch.admin, busy).await != ["1"] {
            sleep(Duration::from_millis(50)).await;
        }
        copying.stop();
        Instant::now()
    };
    let restoring = restore("rowdeo_bk_slow", &file, copying.clone());
    let (stopped, since) = tokio::join!(restoring, stopping);
    assert!(matches!(stopped, Error::Cancelled), "{stopped}");
    assert!(since.elapsed() < Duration::from_secs(3), "{since:?}");
    assert!(!scratch.exists("rowdeo_bk_slow").await);
    scratch.clean().await;
}

#[tokio::test]
async fn gives_every_password_and_never_shows_it() {
    let sql = "CREATE TABLE mine AS SELECT 1 AS a; CREATE TABLE secret AS SELECT 2 AS b;
        GRANT SELECT ON mine TO PUBLIC";
    let scratch = Scratch::new("rowdeo_bk_pw", &[], sql).await;
    let role = async |sql: &str| run(&scratch.admin, sql).await;
    role("DROP ROLE IF EXISTS rowdeo_bk_user").await;
    role("CREATE ROLE rowdeo_bk_user LOGIN").await;
    let passwords = [
        r#"q'u"o`te"#,
        r"back\slash\n",
        "#hash;$(id) %s",
        "  spaces  ",
        "accentué ñ 密",
        "a:b\tc",
    ];
    let connect = async |password: &str| {
        let written = password.replace('\'', "''");
        role(&format!("ALTER ROLE rowdeo_bk_user PASSWORD '{written}'")).await;
        open(ConnectConfig {
            user: "rowdeo_bk_user".into(),
            password: Secret::new(password),
            ..config("rowdeo_bk_pw")
        })
        .await
    };
    let to = scratch.file("no.dump");
    for password in passwords {
        let session = connect(password).await;
        // It gets in, then the server refuses one of the tables.
        let refused = session
            .backup(&place("rowdeo_bk_pw"), &to, Arc::default())
            .await;
        let refused = refused.unwrap_err().to_string();
        assert!(
            refused.contains("permission denied for table secret"),
            "{refused}"
        );
        // It does not get in any more.
        role("ALTER ROLE rowdeo_bk_user PASSWORD 'another'").await;
        let refused = session
            .backup(&place("rowdeo_bk_pw"), &to, Arc::default())
            .await;
        let refused = refused.unwrap_err().to_string();
        assert!(
            refused.contains("password authentication failed"),
            "{refused}"
        );
        assert!(!refused.contains(password.trim()), "{refused}");
    }
    let session = connect("two\nlines").await;
    let refused = session.contents(&place("rowdeo_bk_pw")).await.unwrap_err();
    assert!(refused.to_string().contains("line break"), "{refused}");
    let refused = session
        .backup(&place("rowdeo_bk_pw"), &to, Arc::default())
        .await;
    assert!(refused.unwrap_err().to_string().contains("line break"));
    assert!(scratch.files().is_empty());

    // What this account may do is said as it is.
    scratch.backup("rowdeo_bk_pw", "ok.dump").await.unwrap();
    let session = connect("plain").await;
    let archive = session.archive(&place(""), &scratch.file("ok.dump")).await;
    let warning = archive.unwrap().warning.unwrap();
    assert!(
        warning.contains("rights of the account rowdeo_bk_user"),
        "{warning}"
    );
    role("GRANT pg_write_server_files TO rowdeo_bk_user").await;
    let archive = session.archive(&place(""), &scratch.file("ok.dump")).await;
    let warning = archive.unwrap().warning.unwrap();
    assert!(warning.contains("run programs on the server"), "{warning}");
    drop(session);
    scratch.clean().await;
    role("DROP ROLE rowdeo_bk_user").await;
}

#[tokio::test]
async fn says_when_the_tool_is_missing() {
    let session = open(config("rowdeo")).await;
    let empty = TempDir::new().unwrap();
    let place = Place {
        database: None,
        tools: Some(empty.path().to_owned()),
    };
    let refused = session.contents(&place).await.unwrap_err().to_string();
    assert!(refused.starts_with("pg_dump was not found in"), "{refused}");
    // Too old for the server.
    let old = empty.path().join("pg_dump");
    fs::write(&old, "#!/bin/sh\necho 'pg_dump (PostgreSQL) 9.6.1'\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&old, fs::Permissions::from_mode(0o700)).unwrap();
    let refused = session.contents(&place).await.unwrap_err().to_string();
    assert!(
        refused.contains("too old") && refused.contains("9.6.1"),
        "{refused}"
    );
}

#[tokio::test]
#[ignore = "run by testdata/postgres/linux.sh, which makes the certificates"]
async fn checks_the_server_as_strictly_as_rowdeo() {
    let session = open(config("rowdeo")).await;
    let folder = TempDir::new().unwrap();
    let backup = async |name: &str| {
        let to = folder.path().join(name);
        session.backup(&place("rowdeo"), &to, Arc::default()).await
    };
    // Rowdeo would refuse these certificates too: it stays on connections opened before.
    let mut before = session.open().await.unwrap();
    let mut serve = async |certificate: &str, tls: &str| {
        for sql in [
            &format!("ALTER SYSTEM SET ssl_cert_file = '{certificate}.pem'"),
            &format!("ALTER SYSTEM SET ssl_key_file = '{certificate}.key'"),
            &format!("ALTER SYSTEM SET ssl = {tls}"),
            "SELECT pg_reload_conf()::text",
        ] {
            before.start(sql).await.unwrap();
            while !before.next_batch(10).await.unwrap().done {}
        }
        sleep(Duration::from_millis(500)).await;
    };
    backup("good").await.unwrap();
    for (certificate, tls, why) in [
        ("stranger", "on", "certificate verify failed"),
        ("misnamed", "on", "does not match host name"),
        ("good", "off", "server does not support SSL"),
    ] {
        serve(certificate, tls).await;
        assert!(session.open().await.is_err());
        let refused = backup("refused").await.unwrap_err().to_string();
        assert!(refused.contains(why), "{refused}");
    }
    serve("good", "on").await;
    // Nothing to check the server with: this is never a reason to check less.
    let trusted = env::var_os("SSL_CERT_FILE").unwrap();
    let roots = fs::read(&trusted).unwrap();
    fs::write(&trusted, "").unwrap();
    let refused = backup("refused").await.unwrap_err().to_string();
    assert!(refused.contains("could not be read"), "{refused}");
    fs::write(&trusted, roots).unwrap();
    backup("again").await.unwrap();
    let mut files: Vec<_> = fs::read_dir(folder.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    files.sort();
    assert_eq!(files, ["again", "good"]);
}
