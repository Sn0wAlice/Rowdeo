//! An address such as `postgres://user:password@host:5432/database`, cut into the fields of the
//! form. An error never repeats it: a password with a `/` in it can end up anywhere.

use std::net::IpAddr;

use percent_encoding::percent_decode_str;

use crate::{Error, Result, cluster::Pasted};

/// `schemes` are those of the database: `Driver::schemes`.
pub fn read(text: &str, schemes: &[&str]) -> Result<Pasted> {
    let text = text.trim();
    let text = text.strip_prefix("jdbc:").unwrap_or(text);
    let (scheme, rest) = text.split_once("://").unwrap_or_default();
    if !schemes.contains(&&*scheme.to_lowercase()) {
        let known: Vec<_> = schemes.iter().map(|one| format!("{one}://")).collect();
        return Err(wrong(&format!(
            "it does not start with {}",
            known.join(" or ")
        )));
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (server, rest) = rest.split_at(end);
    // Otherwise the end of a password would pass for a database or an option.
    if rest.contains('@') || server.matches('@').count() > 1 {
        return Err(wrong(
            "the user name or the password has a character such as @ / or ? that must be written with a %, or typed in its own field",
        ));
    }
    let (account, server) = server.split_once('@').unwrap_or(("", server));
    let (user, password) = account.split_once(':').unwrap_or((account, ""));
    let (host, port) = host_and_port(server)?;
    let (database, options) = rest.split_once('?').unwrap_or((rest, ""));
    let database = database.trim_start_matches('/').trim_end_matches('/');
    let mut read = Pasted {
        user: decoded(user)?,
        password: decoded(password)?,
        host,
        port,
        database: decoded(database)?,
        ..Pasted::default()
    };
    options_of(options, &mut read)?;
    Ok(read)
}

fn host_and_port(server: &str) -> Result<(String, Option<u16>)> {
    if server.contains(',') {
        return Err(wrong("it lists several servers: keep one"));
    }
    let odd = || wrong("the host is not written as name:port");
    let (host, port) = match server
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']'))
    {
        Some((host, port)) => (host, port),
        None => server.split_at(server.find(':').unwrap_or(server.len())),
    };
    let port = match port.strip_prefix(':') {
        None if port.is_empty() => None,
        Some("") => None,
        port => Some(
            port.and_then(|port| port.parse().ok())
                .filter(|port| *port > 0)
                .ok_or_else(odd)?,
        ),
    };
    let is_name = |c: char| c.is_alphanumeric() || "-._".contains(c);
    if host.is_empty() || !(host.parse::<IpAddr>().is_ok() || host.chars().all(is_name)) {
        return Err(odd());
    }
    Ok((host.to_owned(), port))
}

fn options_of(options: &str, read: &mut Pasted) -> Result<()> {
    let mut unused = vec![];
    for option in options.split('&').filter(|one| !one.is_empty()) {
        let (name, value) = option.split_once('=').unwrap_or((option, ""));
        let value = decoded(value)?;
        let lower = name.to_lowercase();
        let off = matches!(
            &*value.to_lowercase(),
            "disable" | "disabled" | "false" | "0"
        );
        match &*lower {
            "user" | "username" if read.user.is_empty() => read.user = value,
            "password" | "authtoken" if read.password.is_empty() => read.password = value,
            "sslmode" | "ssl-mode" | "ssl" | "tls" | "secure" | "usessl" | "encrypt" if off => {
                read.notes.push(
                    "The address asks for no encryption: Rowdeo did not turn it off. If this server really has none, choose it below.".into(),
                );
            }
            // As the form does already.
            "sslmode" | "ssl-mode" | "ssl" | "tls" | "secure" | "usessl" | "encrypt" => {}
            // Never an odd name: it may be the end of a password.
            _ if !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) =>
            {
                unused.push(name);
            }
            _ => return Err(wrong("its options cannot be read")),
        }
    }
    if !unused.is_empty() {
        let unused = unused.join(", ");
        read.notes.push(format!("Not used by Rowdeo: {unused}."));
    }
    Ok(())
}

fn decoded(text: &str) -> Result<String> {
    let text = percent_decode_str(text).decode_utf8();
    text.map(Into::into)
        .map_err(|_| wrong("a % in it is not followed by a character in UTF-8"))
}

fn wrong(why: &str) -> Error {
    Error::Unsupported(format!("This address cannot be used: {why}."))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMES: &[&str] = &["postgres", "postgresql"];

    #[test]
    fn cuts_an_address_into_fields() {
        let all = read(
            " postgresql://ada:p%40ss%2F1@db.example.com:6432/shop%20one?sslmode=require ",
            SCHEMES,
        )
        .unwrap();
        assert_eq!(
            (
                &*all.user,
                &*all.password,
                &*all.host,
                all.port,
                &*all.database
            ),
            ("ada", "p@ss/1", "db.example.com", Some(6432), "shop one")
        );
        assert!(all.notes.is_empty());
        let short = read("POSTGRES://localhost", SCHEMES).unwrap();
        assert_eq!((&*short.host, short.port), ("localhost", None));
        assert_eq!((&*short.user, &*short.database), ("", ""));
        let six = read("postgres://[::1]:5433/", SCHEMES).unwrap();
        assert_eq!((&*six.host, six.port), ("::1", Some(5433)));
        let java = "jdbc:postgresql://h/d?user=ada&password=x%26y&ApplicationName=a";
        let java = read(java, SCHEMES).unwrap();
        assert_eq!((&*java.user, &*java.password), ("ada", "x&y"));
        assert_eq!(java.notes, ["Not used by Rowdeo: ApplicationName."]);
    }

    #[test]
    fn never_turns_encryption_off_alone() {
        for option in ["sslmode=disable", "ssl=false"] {
            let read = read(&format!("postgres://h/d?{option}"), SCHEMES).unwrap();
            assert!(read.notes[0].contains("no encryption"), "{option}");
        }
    }

    #[test]
    fn an_error_never_repeats_the_address() {
        for text in [
            "mysql://ada:secret@h/d",
            "postgres://ada:sec@ret@h/d",
            "postgres://ada:secret/x@h/d",
            "postgres://ada:secret?x@h/d",
            "postgres://ada:secret@h:port/d",
            "postgres://ada:secret@h:0/d",
            "postgres://ada:secret@one,two/d",
            "postgres://ada:secret@/d",
            "postgres://ada:secret%ff@h/d",
            "postgres://h/d?se cret=1",
            "secret",
        ] {
            let Err(error) = read(text, SCHEMES) else {
                panic!("{text} was read");
            };
            assert!(!error.to_string().contains("secret"), "{error}");
            assert!(!error.to_string().contains("cret="), "{error}");
        }
    }
}
