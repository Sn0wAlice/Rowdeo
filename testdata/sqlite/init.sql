CREATE TABLE customers (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    email TEXT UNIQUE
);

CREATE TABLE orders (
    id INTEGER PRIMARY KEY,
    customer_id INTEGER NOT NULL REFERENCES customers (id),
    amount NUMERIC NOT NULL,
    created_at TEXT NOT NULL
);

WITH RECURSIVE s (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM s WHERE i < 100)
INSERT INTO customers (name, email)
SELECT 'Customer ' || i, CASE WHEN i % 10 <> 0 THEN 'customer' || i || '@example.com' END FROM s;

WITH RECURSIVE s (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM s WHERE i < 1000)
INSERT INTO orders (customer_id, amount, created_at)
SELECT 1 + i % 100, round(i * 1.37, 2), datetime('2024-01-01', '+' || i || ' hours') FROM s;

CREATE VIEW customer_totals AS
SELECT c.id, c.name, count(o.id) AS orders, round(sum(o.amount), 2) AS total
FROM customers c
LEFT JOIN orders o ON o.customer_id = c.id
GROUP BY c.id;

-- Its body has `;` of its own.
CREATE TABLE journal (message TEXT);
CREATE TRIGGER customer_renamed AFTER UPDATE OF name ON customers BEGIN
    INSERT INTO journal VALUES (old.name || ' is now ' || new.name);
    DELETE FROM journal WHERE rowid < (SELECT max(rowid) FROM journal) - 100;
END;

-- Names that must be escaped everywhere: SQL, tree view and webview.
CREATE TABLE "select <b>""x""</b>" ("a ""b"" c" INTEGER, "Été" TEXT);
INSERT INTO "select <b>""x""</b>" VALUES (1, '<img src=x onerror=alert(1)>');

-- Any column takes any type: nothing may be rounded, lost or confused.
CREATE TABLE types (id INTEGER PRIMARY KEY, i INTEGER, r REAL, n NUMERIC, t TEXT, b BLOB, u);
INSERT INTO types VALUES
    (1, 9223372036854775807, 0.1, 1.5, 'tab' || char(9) || ' quote'' newline' || char(10) || ' é 🦀', X'00FF10', 1),
    (2, -9223372036854775808, 9e999, 'not a number', '', X'', '1'),
    (3, 'text', 0.30000000000000004, X'01', X'02', 'text', 1.0),
    (4, NULL, NULL, NULL, NULL, NULL, NULL);

-- The three kinds of keys that are not a simple integer.
CREATE TABLE no_key (a INTEGER, b TEXT);
INSERT INTO no_key VALUES (1, 'twin'), (1, 'twin'), (2, NULL);
CREATE TABLE translations (lang TEXT, code TEXT, label TEXT, PRIMARY KEY (lang, code)) WITHOUT ROWID;
INSERT INTO translations VALUES ('fr', 'hello', 'bonjour'), ('en', 'hello', 'hello');
CREATE TABLE strict_any (k ANY PRIMARY KEY, v ANY) STRICT;
INSERT INTO strict_any VALUES (1, 'integer'), ('1', 'text');

CREATE VIRTUAL TABLE notes USING fts5 (title, body);
INSERT INTO notes VALUES ('Rope', 'A lasso is a loop of rope');

CREATE TABLE million (id INTEGER, label TEXT);
WITH RECURSIVE s (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM s WHERE i < 1000000)
INSERT INTO million SELECT i, 'row ' || i FROM s;

-- What rowdeo-testkit expects of every database.
CREATE TABLE contract (id INTEGER PRIMARY KEY, name TEXT);
INSERT INTO contract VALUES (1, 'Ada'), (2, NULL), (9007199254740993, '<b>é🦀</b> ''q'' "d" \ ` ;--');
