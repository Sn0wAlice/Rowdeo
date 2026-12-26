CREATE SCHEMA shop;
CREATE TABLE shop.customers (id bigint PRIMARY KEY, name text NOT NULL, email text);
INSERT INTO shop.customers
SELECT i, 'Customer ' || i, 'customer' || i || '@example.com' FROM generate_series(1, 100) i;
CREATE VIEW shop.short_names AS SELECT id, name FROM shop.customers WHERE id < 10;

CREATE TABLE no_key (n int, label text) DISTRIBUTED BY (n);
INSERT INTO no_key SELECT i, i::text FROM generate_series(1, 1000) i;
-- No system column can sort this one.
CREATE TABLE replicated (n int, label text) DISTRIBUTED REPLICATED;
INSERT INTO replicated SELECT i, i::text FROM generate_series(1, 10) i;
CREATE TABLE sales (id int, day date, amount numeric(10, 2))
WITH (appendoptimized = true, orientation = column)
DISTRIBUTED BY (id)
PARTITION BY RANGE (day)
(START (date '2024-01-01') END (date '2024-04-01') EVERY (interval '1 month'));
INSERT INTO sales SELECT i, date '2024-01-01' + i % 90, i * 1.5 FROM generate_series(1, 1000) i;
ANALYZE;

-- What rowdeo-testkit expects of every database.
BEGIN;
CREATE TABLE contract (id bigint PRIMARY KEY, name text);
INSERT INTO contract VALUES
    (1, 'Ada'), (2, NULL), (9007199254740993, '<b>é🦀</b> ''q'' "d" \ ` ;--');
COMMIT;
