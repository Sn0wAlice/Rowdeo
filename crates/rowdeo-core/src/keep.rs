//! What of a script may be written on the disk, for the history. It leaves out the statements that
//! look like they hold a password or a key. It reads words, so it misses some: it lowers a risk,
//! and protects nothing.

use serde::Serialize;

use crate::{
    Driver,
    layout::is_closed,
    lex::{self, Dialect, Kind, Token},
};

/// Longer scripts are not kept at all.
const LONGEST: usize = 100_000;

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Kept {
    /// A comment stands for each statement that is left out.
    pub text: String,
    /// Nothing is left out: it can run again.
    pub whole: bool,
}

pub fn keep(script: &str, driver: &dyn Driver) -> Kept {
    if let Some(kept) = driver.keep(script) {
        return kept;
    }
    let dialect = driver.dialect();
    let private =
        |statement: &str| holds_secret(statement, dialect).then(|| label(statement, dialect));
    let hides = |text: &str| hides(text, dialect);
    sort_out(script, &driver.split(script), "--", hides, private)
}

/// The same for any language. `comment` starts one, `hides` tells whether a comment between two
/// statements may hold a secret, and `private` names the statements to leave out.
pub fn sort_out<L: std::fmt::Display>(
    script: &str,
    statements: &[&str],
    comment: &str,
    hides: impl Fn(&str) -> bool,
    private: impl Fn(&str) -> Option<L>,
) -> Kept {
    if script.len() > LONGEST {
        let text = format!("{comment} Not kept: too long");
        return Kept { text, whole: false };
    }
    let (mut parts, mut whole, mut at) = (vec![], true, 0);
    for statement in statements {
        let start = statement.as_ptr().addr() - script.as_ptr().addr();
        // `GO 3` gives the same statement three times.
        if start < at {
            continue;
        }
        whole &= !hides(&script[at..start]);
        at = start + statement.len();
        if let Some(label) = private(statement) {
            whole = false;
            parts.push(format!("{comment} {label}: not kept, it may hold a secret"));
        } else {
            parts.push(format!("{};", statement.trim().trim_end_matches(';')));
        }
    }
    whole &= !hides(&script[at..]);
    let text = if whole {
        script.to_owned()
    } else {
        parts.join("\n")
    };
    Kept { text, whole }
}

/// What it does, in words of this file only: those of the user may be the secret.
fn label(statement: &str, dialect: Dialect) -> String {
    const OBJECTS: [&str; 14] = [
        "USER",
        "ROLE",
        "LOGIN",
        "SECRET",
        "SERVER",
        "CREDENTIAL",
        "DATABASE",
        "TABLE",
        "VIEW",
        "FUNCTION",
        "PROCEDURE",
        "SUBSCRIPTION",
        "TRIGGER",
        "DICTIONARY",
    ];
    const OTHERS: [&str; 13] = [
        "SET", "GRANT", "REVOKE", "EXEC", "EXECUTE", "CALL", "COPY", "ATTACH", "DECLARE", "PRAGMA",
        "BACKUP", "RESTORE", "USE",
    ];
    let code = code(statement, dialect);
    let known = |token: &Token<'_>, words: &[&'static str]| {
        words.iter().copied().find(|word| token.is(&[word]))
    };
    let Some(first) = code.first() else {
        return "Statement".into();
    };
    match known(first, &VERBS).or_else(|| known(first, &OTHERS)) {
        Some(verb @ ("CREATE" | "ALTER" | "DROP")) => {
            let object = code.get(1).and_then(|token| known(token, &OBJECTS));
            object.map_or(verb.into(), |object| format!("{verb} {object}"))
        }
        Some(verb) => verb.into(),
        None => "Statement".into(),
    }
}

/// All the others are left out, even those that nobody thought of.
const VERBS: [&str; 20] = [
    "SELECT", "WITH", "VALUES", "TABLE", "FROM", "INSERT", "UPDATE", "DELETE", "MERGE", "REPLACE",
    "EXPLAIN", "SHOW", "DESCRIBE", "BEGIN", "COMMIT", "ROLLBACK", "CREATE", "ALTER", "DROP",
    "TRUNCATE",
];
/// What can be created, changed or dropped.
const OBJECTS: [&str; 4] = ["TABLE", "VIEW", "INDEX", "SCHEMA"];
const BEFORE_OBJECT: [&str; 14] = [
    "OR",
    "REPLACE",
    "ALTER",
    "TEMP",
    "TEMPORARY",
    "GLOBAL",
    "LOCAL",
    "UNLOGGED",
    "MATERIALIZED",
    "RECURSIVE",
    "UNIQUE",
    "CLUSTERED",
    "NONCLUSTERED",
    "FULLTEXT",
];
/// In the name of a column, a setting, an option, or in a text.
const SECRETS: [&str; 19] = [
    "password",
    "passwd",
    "passphrase",
    "passwort",
    "motdepasse",
    "mot_de_passe",
    "mdp",
    "pwd",
    "identified",
    "secret",
    "token",
    "credential",
    "api_key",
    "apikey",
    "access_key",
    "accesskey",
    "private_key",
    "account_key",
    "accountkey",
];
/// Starts of the functions and engines that read elsewhere, often with a password or a key.
const ELSEWHERE: [&str; 33] = [
    "s3",
    "azure",
    "gcs",
    "oss",
    "cosn",
    "hdfs",
    "url",
    "remote",
    "mysql",
    "postgres",
    "materializedmysql",
    "materializedpostgresql",
    "mongo",
    "redis",
    "kafka",
    "rabbitmq",
    "nats",
    "sqlite",
    "odbc",
    "jdbc",
    "iceberg",
    "deltalake",
    "delta_scan",
    "hudi",
    "paimon",
    "ytsaurus",
    "arrowflight",
    "externaldistributed",
    "dblink",
    "openrowset",
    "opendatasource",
    "openquery",
    "http",
];
/// Starts of keys that their makers made easy to recognize.
const KEYS: [&str; 11] = [
    "-----BEGIN",
    "AKIA",
    "ASIA",
    "eyJ",
    "ghp_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "sk_live_",
    "sk-ant-",
];

fn code(statement: &str, dialect: Dialect) -> Vec<Token<'_>> {
    lex::tokens(statement, dialect)
        .filter(Token::is_code)
        .collect()
}

/// Whether one of the comments may hold a secret.
fn hides(text: &str, dialect: Dialect) -> bool {
    lex::tokens(text, dialect).any(|token| {
        token.kind == Kind::Comment && (names_secret(token.text) || is_key(token.text))
    })
}

fn holds_secret(statement: &str, dialect: Dialect) -> bool {
    if hides(statement, dialect) || statement.contains("/*!") {
        return true;
    }
    if !lex::tokens(statement, dialect).all(|token| is_closed(&token)) {
        return true;
    }
    let code = code(statement, dialect);
    if !is_known(&code) || !(0..code.len()).all(|at| is_plain(&code, at, dialect)) {
        return true;
    }
    if code.iter().any(|token| is_key(token.text)) {
        return true;
    }
    let has_value = (0..code.len()).any(|at| is_value(&code, at, dialect));
    has_value
        && (code.iter().any(|token| names_secret(token.text))
            || (0..code.len()).any(|at| reads_elsewhere(&code, at)))
}

/// Whether what it does, and what it explains, is in the list.
fn is_known(code: &[Token<'_>]) -> bool {
    let start = code.iter().position(|token| token.text != "(");
    let Some(code) = start.map(|start| &code[start..]) else {
        return false;
    };
    if !code[0].is(&VERBS) {
        return false;
    }
    if code[0].is(&["WITH"]) {
        // Its names, then what uses them.
        return matches!(lex::main_verb(code), Some(at) if at > 0);
    }
    if code[0].is(&["EXPLAIN"]) {
        return is_known(explained(&code[1..]));
    }
    true
}

/// What follows the options of `EXPLAIN`.
fn explained<'a, 'b>(mut code: &'a [Token<'b>]) -> &'a [Token<'b>] {
    const OPTIONS: [&str; 15] = [
        "ANALYZE",
        "ANALYSE",
        "VERBOSE",
        "QUERY",
        "PLAN",
        "EXTENDED",
        "PARTITIONS",
        "PIPELINE",
        "SYNTAX",
        "AST",
        "ESTIMATE",
        "TREE",
        "LOGICAL",
        "LOCAL",
        "DISTSQL",
    ];
    loop {
        if code.first().is_some_and(|token| token.text == "(") {
            // `(ANALYZE, BUFFERS) SELECT`, or `(SELECT ...) UNION ...`.
            let Some(end) = code.iter().position(|token| token.text == ")") else {
                return &[];
            };
            if code.get(1).is_some_and(|token| token.is(&VERBS)) {
                return code;
            }
            code = &code[end + 1..];
        } else if code.first().is_some_and(|token| token.is(&OPTIONS)) {
            code = &code[1..];
        } else if code.get(1).is_some_and(|token| token.text == "=") {
            // `FORMAT = JSON`, `actions = 1`.
            code = code.get(3..).unwrap_or_default();
        } else {
            return code;
        }
        if code.first().is_some_and(|token| token.text == ",") {
            code = &code[1..];
        }
    }
}

/// Whether the word at `at` starts nothing that is out of the list: SQL Server needs no `;` between
/// two statements.
fn is_plain(code: &[Token<'_>], at: usize, dialect: Dialect) -> bool {
    const T_SQL: [&str; 13] = [
        "EXEC",
        "EXECUTE",
        "DECLARE",
        "OPEN",
        "BACKUP",
        "RESTORE",
        "BULK",
        "PRINT",
        "RAISERROR",
        "GRANT",
        "REVOKE",
        "DENY",
        "DBCC",
    ];
    let token = &code[at];
    let is = |at: usize, words: &[&str]| code.get(at).is_some_and(|token| token.is(words));
    if token.is(&["CREATE", "ALTER"]) || at == 0 && token.is(&["DROP", "TRUNCATE"]) {
        // `CREATE OR ALTER VIEW` was seen from its first word.
        if at > 0 && is(at - 1, &["OR"]) {
            return true;
        }
        // `ALTER TABLE t ALTER COLUMN c`, `ALTER c SET NOT NULL`.
        let inside = token.is(&["ALTER"]) && at > 0 && is(0, &["ALTER"]);
        if inside && (is(at + 1, &["COLUMN"]) || is(at + 2, &["SET", "TYPE", "DROP"])) {
            return true;
        }
        let object = (at + 1..code.len()).find(|at| !is(*at, &BEFORE_OBJECT));
        // `TRUNCATE t`.
        return object.is_some_and(|at| is(at, &OBJECTS)) || token.is(&["TRUNCATE"]);
    }
    if !dialect.bracket_quotes {
        return true;
    }
    if token.is(&["SET"]) {
        // That of an `UPDATE`, or of `ON DELETE SET NULL`.
        let updates = code[..at].iter().filter(|token| token.is(&["UPDATE"]));
        let sets = code[..at].iter().filter(|token| token.is(&["SET"]));
        return is(at + 1, &["NULL", "DEFAULT"]) || updates.count() > sets.count();
    }
    !token.is(&T_SQL)
}

/// Whether it is a text or a number of the user. A limit is not.
fn is_value(code: &[Token<'_>], at: usize, dialect: Dialect) -> bool {
    match code[at].kind {
        Kind::Text => true,
        Kind::Number => at == 0 || !code[at - 1].is(&["LIMIT", "OFFSET", "TOP"]),
        // They may be texts there, depending on a setting.
        Kind::Name => {
            code[at].text.starts_with('"') && (dialect.backtick_quotes || dialect.bracket_quotes)
        }
        _ => false,
    }
}

/// Whether a word such as `password` is in it.
pub fn names_secret(text: &str) -> bool {
    let text = text.to_lowercase();
    SECRETS.iter().any(|word| text.contains(word))
}

/// Whether it holds a known kind of key, or an address with a password or parameters.
pub fn is_key(text: &str) -> bool {
    let address = |(at, _): (usize, &str)| {
        let rest = &text[at + 3..];
        let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '\'' | '"' | '`'));
        rest[..end.unwrap_or(rest.len())].contains(['@', '?'])
    };
    KEYS.iter().any(|key| text.contains(key)) || text.match_indices("://").any(address)
}

/// `s3(...)`, `ENGINE = Kafka`, `CONNECTION = '...'`.
fn reads_elsewhere(code: &[Token<'_>], at: usize) -> bool {
    let is = |at: Option<usize>, text: &str| {
        at.and_then(|at| code.get(at))
            .is_some_and(|token| token.text.eq_ignore_ascii_case(text))
    };
    if code[at].is(&["CONNECTION"]) {
        return true;
    }
    if !matches!(code[at].kind, Kind::Word | Kind::Name) {
        return false;
    }
    let name = code[at]
        .text
        .trim_matches(['"', '`', '[', ']'])
        .to_lowercase();
    let known = ELSEWHERE.iter().any(|start| name.starts_with(start))
        || name.contains("crypt")
        || name.contains("_s3");
    let is_engine = is(at.checked_sub(1), "ENGINE")
        || is(at.checked_sub(1), "=") && is(at.checked_sub(2), "ENGINE");
    known && (is(Some(at + 1), "(") || is_engine)
}

#[cfg(test)]
mod tests {
    use super::*;

    const POSTGRES: Dialect = Dialect {
        backslash_escapes: false,
        backtick_quotes: false,
        bracket_quotes: false,
        dollar_quotes: true,
        nested_comments: true,
        hash_comments: false,
        spaced_dashes: false,
    };
    const MYSQL: Dialect = Dialect {
        backslash_escapes: true,
        backtick_quotes: true,
        dollar_quotes: false,
        nested_comments: false,
        hash_comments: true,
        spaced_dashes: true,
        ..POSTGRES
    };
    const SQL_SERVER: Dialect = Dialect {
        bracket_quotes: true,
        dollar_quotes: false,
        ..POSTGRES
    };

    fn left_out(dialect: Dialect, statements: &[&str]) {
        for sql in statements {
            assert!(holds_secret(sql, dialect), "kept: {sql}");
        }
    }

    fn kept(dialect: Dialect, statements: &[&str]) {
        for sql in statements {
            assert!(!holds_secret(sql, dialect), "left out: {sql}");
        }
    }

    #[test]
    fn keeps_ordinary_queries() {
        kept(
            POSTGRES,
            &[
                "SELECT * FROM users WHERE name = 'Ada' LIMIT 10",
                "SELECT password, token FROM users LIMIT 10",
                "SELECT * FROM users WHERE password = :password",
                "(SELECT 1) UNION (SELECT 2)",
                "WITH a AS (SELECT 1) INSERT INTO b SELECT * FROM a",
                "EXPLAIN (ANALYZE, FORMAT JSON) SELECT 'a'",
                "EXPLAIN ANALYZE VERBOSE WITH a AS (SELECT 1) SELECT * FROM a",
                "CREATE TEMP TABLE a (url text DEFAULT 'https://example.com/a')",
                "CREATE OR REPLACE VIEW a AS SELECT 'x'",
                "CREATE UNIQUE INDEX a ON b (c) WHERE d > 5",
                "ALTER TABLE a ALTER COLUMN b SET DEFAULT 'x', ALTER c TYPE text, DROP d",
                "INSERT INTO a VALUES ('b') ON CONFLICT DO UPDATE SET c = 'd'",
                "DROP TABLE IF EXISTS a",
                "TRUNCATE a",
                "BEGIN",
            ],
        );
        kept(
            MYSQL,
            &[
                "EXPLAIN FORMAT=JSON SELECT 1",
                "INSERT INTO a SET b = 'c' # note",
                "SHOW CREATE TABLE a",
                "CREATE TABLE a (b int) ENGINE = InnoDB",
            ],
        );
        kept(
            SQL_SERVER,
            &[
                "UPDATE a SET b = 'c' SELECT 1 CREATE TABLE d (e int REFERENCES a ON DELETE SET NULL)",
                "CREATE OR ALTER VIEW a AS SELECT 1 AS b",
                "SELECT TOP 5 [pwd] FROM a",
            ],
        );
    }

    #[test]
    fn leaves_out_what_is_not_in_the_list() {
        left_out(
            POSTGRES,
            &[
                "CREATE USER a WITH PASSWORD 'hunter2'",
                "ALTER ROLE a SET b = 'hunter2'",
                "CREATE SECRET (TYPE s3, KEY_ID 'a', SECRET 'hunter2')",
                "CREATE FOREIGN TABLE a (b int) SERVER c OPTIONS (d 'hunter2')",
                "SET a.b = 'hunter2'",
                "ATTACH 'host=a' AS b",
                "COPY a FROM 'b'",
                "CALL a('hunter2')",
                "hunter2",
                "",
            ],
        );
    }

    #[test]
    fn follows_what_is_inside() {
        left_out(
            POSTGRES,
            &[
                "EXPLAIN EXECUTE a('hunter2')",
                "EXPLAIN (ANALYZE) CALL a('hunter2')",
                "EXPLAIN ANALYZE hunter2",
                "WITH a AS (SELECT 1) CALL b('hunter2')",
                "WITH a AS (SELECT s3('b')) SELECT 1",
            ],
        );
        left_out(
            SQL_SERVER,
            &[
                "SELECT 1 CREATE LOGIN a WITH x = 'hunter2'",
                "UPDATE a SET b = 1 SET CONTEXT_INFO 0x1234",
                "SELECT 1 SET @a = 'hunter2'",
                "SELECT 1 EXEC a 'hunter2'",
                "INSERT INTO a EXECUTE b 'hunter2'",
                "BEGIN DECLARE @a int = 1 END",
                "ALTER TABLE a ADD b int ALTER LOGIN c WITH x = 'hunter2'",
            ],
        );
    }

    #[test]
    fn leaves_out_words_that_name_a_secret() {
        left_out(
            POSTGRES,
            &[
                "UPDATE a SET password = 'hunter2'",
                "UPDATE a SET \"User PassWord\" = 'hunter2'",
                "UPDATE a SET pwd = 1234",
                "SELECT set_config('app.api_key', 'hunter2', false)",
                "SELECT $$token=hunter2$$",
                "SELECT 1 -- password: hunter2",
                "SELECT 1 /* the secret is hunter2 */",
            ],
        );
        left_out(
            MYSQL,
            &[
                "UPDATE a SET password = \"hunter2\"",
                "SELECT 1 # pwd hunter2",
                "SELECT 1 /*!50000 , 'hunter2' */",
            ],
        );
    }

    #[test]
    fn leaves_out_what_reads_elsewhere() {
        left_out(
            MYSQL,
            &[
                "SELECT * FROM s3('https://a/b', 'c', 'hunter2')",
                "SELECT * FROM S3Cluster('a', 'https://a/b', 'c', 'hunter2')",
                "INSERT INTO FUNCTION remoteSecure('a', b.c, 'd', 'hunter2') SELECT 1",
                "SELECT * FROM `mysql` ('a', 'b', 'c', 'd', 'hunter2')",
                "SELECT encrypt('aes-256-gcm', a, 'hunter2') FROM b",
                "CREATE TABLE a (b int) ENGINE = FEDERATED CONNECTION='c'",
                "CREATE TABLE a (b int) ENGINE = Kafka SETTINGS c = 'hunter2'",
            ],
        );
        for engine in [
            "S3",
            "S3Queue",
            "MySQL",
            "PostgreSQL",
            "MongoDB",
            "Redis",
            "Kafka",
            "RabbitMQ",
            "AzureBlobStorage",
            "gcs",
            "Iceberg",
            "icebergS3",
            "DeltaLake",
            "Hudi",
            "ODBC",
        ] {
            let sql = format!("CREATE TABLE a (b Int8) ENGINE = {engine}('c', 'hunter2')");
            left_out(MYSQL, &[&sql]);
        }
        left_out(
            POSTGRES,
            &[
                "SELECT * FROM dblink('host=a', 'SELECT 1')",
                "SELECT * FROM postgres_scan('host=a', 'b', 'c')",
            ],
        );
        left_out(
            SQL_SERVER,
            &["SELECT * FROM OPENROWSET('a', 'b'; 'c'; 'hunter2', 'SELECT 1')"],
        );
    }

    #[test]
    fn leaves_out_addresses_and_keys() {
        left_out(
            POSTGRES,
            &[
                "SELECT 'postgres://ada:hunter2@host/db'",
                "FROM 'https://a.s3.amazonaws.com/b.parquet?X-Amz-Signature=hunter2'",
                "FROM \"https://a/b.csv?sig=hunter2\"",
                "SELECT 'AKIAIOSFODNN7EXAMPLE'",
                "SELECT '-----BEGIN PRIVATE KEY-----'",
                "SELECT 'eyJhbGciOiJIUzI1NiJ9.e30.x'",
                "SELECT 1 -- https://ada:hunter2@host",
            ],
        );
    }

    #[test]
    fn leaves_out_what_it_cannot_read() {
        left_out(
            POSTGRES,
            &["SELECT 'a", "SELECT \"a", "SELECT 1 /* a", "SELECT $a$ b"],
        );
    }
}
