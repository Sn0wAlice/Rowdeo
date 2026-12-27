//! What of a script the history may keep. As in `rowdeo_core::keep`, it lowers a risk and protects
//! nothing.

use bson::{Bson, Document};
use rowdeo_core::keep::{Kept, is_key, names_secret, sort_out};

use crate::{
    command,
    lex::{self, Kind, Token},
    parse::{self, Step},
    write,
};

pub fn keep(script: &str) -> Kept {
    sort_out(script, &lex::split(script), "//", hides, |statement| {
        holds_secret(statement).then(|| label(statement))
    })
}

/// What it does, in words of this file only: those of the user may be the secret.
fn label(statement: &str) -> &'static str {
    const KNOWN: [&str; 16] = [
        "find",
        "findOne",
        "aggregate",
        "countDocuments",
        "distinct",
        "insertOne",
        "insertMany",
        "updateOne",
        "updateMany",
        "replaceOne",
        "deleteOne",
        "deleteMany",
        "createUser",
        "updateUser",
        "runCommand",
        "adminCommand",
    ];
    let tokens = lex::tokens(statement);
    let called = tokens
        .windows(2)
        .filter(|two| two[0].kind == Kind::Word && two[1].is("("))
        .find_map(|two| KNOWN.into_iter().find(|name| *name == two[0].text));
    called.unwrap_or("Statement")
}

/// Whether one of the comments may hold a secret: they are all that is between the tokens.
fn hides(text: &str) -> bool {
    let end = Token {
        kind: Kind::Symbol,
        text: "",
        at: text.len(),
    };
    let mut from = 0;
    lex::tokens(text).into_iter().chain([end]).any(|token| {
        let between = &text[from..token.at];
        from = token.at + token.text.len();
        names_secret(between) || is_key(between)
    })
}

fn holds_secret(statement: &str) -> bool {
    if hides(statement) {
        return true;
    }
    // What Rowdeo runs is the list of what is known, up to the options.
    let (Ok(steps), Ok(_)) = (parse::statement(statement), command::read(statement)) else {
        return true;
    };
    let mut seen = Seen {
        named: names_secret(statement),
        key: is_key(statement),
        value: false,
        writes: write::effect(statement).counts,
    };
    // Again without the escapes: `"p\u0061ssword"`.
    for step in &steps {
        match step {
            Step::Name(name) => seen.name(name),
            Step::Call(call) => {
                let (is_place, is_size) = (
                    matches!(&*call.name, "getCollection" | "getSiblingDB"),
                    is_size(&call.name),
                );
                for argument in &call.arguments {
                    match argument {
                        Bson::String(name) if is_place => seen.name(name),
                        Bson::Int32(_) if is_size => {}
                        _ => seen.look(argument),
                    }
                }
            }
        }
    }
    seen.key || seen.named && seen.value
}

/// Its number is not a value of the user.
fn is_size(name: &str) -> bool {
    matches!(
        name,
        "limit" | "skip" | "batchSize" | "maxTimeMS" | "$limit" | "$skip"
    )
}

struct Seen {
    /// A word such as `password`.
    named: bool,
    /// A known kind of key.
    key: bool,
    /// Something that may be the secret.
    value: bool,
    /// Its small numbers are data like the others.
    writes: bool,
}

impl Seen {
    fn name(&mut self, name: &str) {
        self.named |= names_secret(name);
        self.key |= is_key(name);
    }

    fn look(&mut self, value: &Bson) {
        match value {
            Bson::Document(document) => self.fields(document),
            Bson::Array(values) => values.iter().for_each(|value| self.look(value)),
            // Those that show a field, hide it, or sort by it.
            Bson::Int32(-1..=1) if !self.writes => {}
            Bson::Boolean(_) | Bson::Null => {}
            Bson::String(text) => {
                self.name(text);
                self.value = true;
            }
            Bson::RegularExpression(regex) => {
                self.name(regex.pattern.as_str());
                self.value = true;
            }
            _ => self.value = true,
        }
    }

    fn fields(&mut self, document: &Document) {
        for (name, value) in document {
            self.name(name);
            if !(is_size(name) && matches!(value, Bson::Int32(_))) {
                self.look(value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_ordinary_queries() {
        for text in [
            "db.orders.find({ status: 'paid', at: { $gte: ISODate('2025-01-01') } }).limit(50)",
            "db.users.find({}, { password: 0, token: false }).sort({ token: -1 }).limit(20)",
            "db.tokens.countDocuments()",
            "db.getSiblingDB('shop').getCollection('tokens').find().skip(100).batchSize(5)",
            "db.a.aggregate([{ $match: { x: 1 } }, { $limit: 10 }, { $project: { secret: 0 } }])",
            "db.a.find({ url: 'https://example.com/a' }) // the paid ones",
            "db.a.distinct('city').explain()",
            "db.orders.insertOne({ status: 'new', amount: 3, paid: false })",
            "db.orders.updateMany({ status: 'new' }, { $set: { status: 'sent' } }, { upsert: true })",
            "db.orders.updateOne({ _id: 1 }, [{ $set: { total: { $sum: '$items.price' } } }])",
            "db.orders.replaceOne({ _id: 1 }, { status: 'new' })",
            "db.orders.deleteMany({ status: 'cancelled' })",
        ] {
            assert!(!holds_secret(text), "left out: {text}");
        }
        let script = "// Orders\ndb.orders.find()\n\ndb.orders.find({ a: 'b' });\n";
        assert_eq!(
            keep(script),
            Kept {
                text: script.into(),
                whole: true
            }
        );
    }

    #[test]
    fn leaves_out_what_may_hold_a_secret() {
        for text in [
            "db.users.find({ password: 'hunter2' })",
            "db.users.find({ pwd: 1234 })",
            "db.users.find({ $or: [{ a: 1 }, { b: { 'user.ApiKey': { $in: ['hunter2'] } } }] })",
            "db.users.find({ 'p\\u0061ssword': 'hunter2' })",
            "db.users.find({ 'pass\\word': 'hunter2' })",
            "db.users.find({ $where: \"this.password == 'hunter2'\" })",
            "db.users.find({ a: /token=hunter2/ })",
            "db.tokens.find({ value: 'hunter2' })",
            "db['tokens'].find({ value: 'hunter2' })",
            "db.getSiblingDB('secrets').a.find({ value: 'hunter2' })",
            "db.a.aggregate([{ $match: { x: { y: [{ secret: 'hunter2' }] } } }])",
            "db.a.aggregate([{ $set: { secret: { $literal: '$hunter2' } } }])",
            "db.a.find().batchSize({ password: 'hunter2' })",
            "db.a.find().comment('password hunter2')",
            "db.a.find({ a: 1 }) /* password: hunter2 */ .limit(1)",
            "db.a.find({ // token hunter2\n a: 1 })",
            "db.a.find({ a: 'mongodb://ada:hunter2@host/db' })",
            "db.a.find({ a: 'AKI\\x41IOSFODNN7EXAMPLE' })",
            "db.a.find({ eyJhbGciOiJIUzI1NiJ9: 1 })",
            "db.a.find({ password: BinData(0, 'aHVudGVyMg==') })",
            // Not in the list, or not understood.
            "db.createUser({ user: 'a', pwd: 'hunter2', roles: [] })",
            "db.users.insertOne({ name: 'Ada', password: 'hunter2' })",
            "db.users.insertMany([{ a: 1 }, { login: { pwd: 'hunter2' } }])",
            "db.users.updateOne({ _id: 1 }, { $set: { 'login.password': 'hunter2' } })",
            "db.users.updateMany({}, [{ $set: { token: { $concat: ['hunter2', '$a'] } } }])",
            "db.users.updateOne({}, { $set: { 'a.$[one]': 2 } }, { arrayFilters: [{ 'one.secret': 'hunter2' }] })",
            "db.users.replaceOne({ _id: 1 }, { apiKey: 'hunter2' })",
            "db.users.deleteOne({ password: 'hunter2' })",
            "db.users.deleteMany({ a: 1 }, { comment: 'password hunter2' })",
            "db.users.updateOne({ _id: 1 }, { $set: { pin: 1, password: 1 } })",
            "db.users.insertOne({ a: 'mongodb://ada:hunter2@host/db' })",
            "db.a.bulkWrite([{ insertOne: { document: { a: 'hunter2' } } }])",
            "db.auth('ada', 'hunter2')",
            "db.runCommand({ ping: 1 })",
            "db.a.find({ a: 'hunter2 })",
            "db.a.find({ a: hunter2 })",
            "hunter2",
        ] {
            assert!(holds_secret(text), "kept: {text}");
        }
    }

    #[test]
    fn says_what_is_left_out_in_its_own_words() {
        for (script, text) in [
            (
                "db.a.find()\ndb.createUser({ pwd: 'hunter2' })",
                "db.a.find();\n// createUser: not kept, it may hold a secret",
            ),
            ("hunter2()", "// Statement: not kept, it may hold a secret"),
            ("// password: hunter2\ndb.a.find()", "db.a.find();"),
            ("db.a.find(); // pwd hunter2", "db.a.find();"),
            ("db.a.find(); /* pwd hunter2", "db.a.find();"),
        ] {
            let kept = keep(script);
            assert_eq!((&*kept.text, kept.whole), (text, false), "{script}");
        }
        let long = keep(&" ".repeat(200_000));
        assert_eq!(long.text, "// Not kept: too long");
    }
}
