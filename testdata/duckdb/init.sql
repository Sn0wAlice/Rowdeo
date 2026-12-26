CREATE TABLE customers (
    id INTEGER PRIMARY KEY,
    name VARCHAR NOT NULL,
    email VARCHAR UNIQUE
);
INSERT INTO customers
SELECT i, 'Customer ' || i, CASE WHEN i % 10 <> 0 THEN 'customer' || i || '@example.com' END
FROM range(1, 101) r(i);

CREATE SEQUENCE order_ids;
CREATE TABLE orders (
    id INTEGER PRIMARY KEY DEFAULT nextval('order_ids'),
    customer_id INTEGER NOT NULL REFERENCES customers (id),
    amount DECIMAL(10, 2) NOT NULL,
    with_tax DECIMAL(12, 2) GENERATED ALWAYS AS (amount * 1.2),
    created_at TIMESTAMP NOT NULL
);
INSERT INTO orders (customer_id, amount, created_at)
SELECT 1 + i % 100, i * 1.37, TIMESTAMP '2024-01-01' + to_hours(i::INTEGER) FROM range(1, 1001) r(i);

CREATE VIEW customer_totals AS
SELECT c.id, c.name, count(o.id) AS orders, sum(o.amount) AS total
FROM customers c
LEFT JOIN orders o ON o.customer_id = c.id
GROUP BY c.id, c.name;

-- Names that must be escaped everywhere: SQL, tree view and webview.
CREATE TABLE "select <b>""x""</b>" ("a ""b"" c" INTEGER, "Été" VARCHAR);
INSERT INTO "select <b>""x""</b>" VALUES (1, '<img src=x onerror=alert(1)>');

CREATE SCHEMA sales;
CREATE TABLE sales.regions (code VARCHAR, area VARCHAR, label VARCHAR, PRIMARY KEY (code, area));
INSERT INTO sales.regions VALUES ('fr', 'north', 'Lille'), ('fr', 'south', 'Marseille');

-- Nothing may be rounded, lost or confused.
CREATE TYPE mood AS ENUM ('happy', 'it''s fine', 'sad, very');
CREATE TABLE types (
    id INTEGER PRIMARY KEY, yes BOOLEAN, i BIGINT, h HUGEINT, u UHUGEINT, big BIGNUM,
    d DECIMAL(38, 10), f FLOAT, r DOUBLE, t VARCHAR, b BLOB, bits BIT, uuid UUID,
    day DATE, hour TIME, hour_ns TIME_NS, hour_tz TIMETZ, ts TIMESTAMP, ts_s TIMESTAMP_S,
    ts_ms TIMESTAMP_MS, ts_ns TIMESTAMP_NS, tz TIMESTAMPTZ, span INTERVAL, feeling mood, doc JSON,
    list VARCHAR[], fixed INTEGER[3], deep INTEGER[][], pair STRUCT(a INTEGER, "b c" VARCHAR),
    dict MAP(VARCHAR, INTEGER), either UNION(n INTEGER, s VARCHAR)
);
INSERT INTO types VALUES
    (1, true, 9223372036854775807, 170141183460469231731687303715884105727,
        340282366920938463463374607431768211455, '123456789012345678901234567890123456789012345678901234567890',
        1234567890123456789012345678.0123456789, 0.1, 0.30000000000000004,
        'tab' || chr(9) || ' quote'' newline' || chr(10) || ' é 🦀', '\x00\xFF\x10abc'::BLOB, '0101',
        '5f0c1a52-1111-4222-8333-444455556666', '2024-02-29', '23:59:59.999999', '23:59:59.999999999',
        '12:00:00+05:30', '2024-02-29 12:34:56.789012', '2024-02-29 12:34:56', '2024-02-29 12:34:56.789',
        '2024-02-29 12:34:56.789012345', '2024-02-29 12:34:56.789012+00', '1 year 2 months 3 days 04:05:06.7',
        'it''s fine', '{"a": [1, 2.50, null]}', ['a, b', 'it''s', NULL, '', 'NULL', '[x]', 'back\slash', '"q"'],
        [1, NULL, 3], [[1, 2], [], NULL], {'a': 1, 'b c': 'x, ''y'' {z}'}, MAP {'k=1': 1, 'é': NULL}, 'text'),
    (2, false, -9223372036854775808, -170141183460469231731687303715884105728, 0, '-1',
        -0.0000000001, 'inf', 'nan', '', '', '1', '00000000-0000-0000-0000-000000000000',
        '-infinity', '00:00:00', '00:00:00', '00:00:00-15:59', 'infinity', '1969-12-31 23:59:59',
        '1969-12-31 23:59:59.999', '1677-09-22 00:00:00', '0044-03-15 (BC) 12:00:00+00', '-1 month',
        'sad, very', 'null', [], [0, 0, 0], [], {'a': NULL, 'b c': NULL}, MAP {}, 42),
    (3, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL,
        NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL);

CREATE TABLE no_key (a INTEGER, b VARCHAR);
INSERT INTO no_key VALUES (1, 'twin'), (1, 'twin'), (2, NULL);

CREATE TABLE million AS SELECT i::INTEGER AS id, 'row ' || i AS label FROM range(1, 1000001) r(i);

-- What rowdeo-testkit expects of every database.
CREATE TABLE contract (id BIGINT PRIMARY KEY, name VARCHAR);
INSERT INTO contract VALUES (1, 'Ada'), (2, NULL), (9007199254740993, '<b>é🦀</b> ''q'' "d" \ ` ;--');
