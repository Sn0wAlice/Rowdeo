CREATE SCHEMA shop;
CREATE TABLE shop.customers (id bigint PRIMARY KEY, name text NOT NULL, email text);
INSERT INTO shop.customers
SELECT i, 'Customer ' || i, 'customer' || i || '@example.com' FROM generate_series(1, 100) i;
CREATE VIEW shop.short_names AS SELECT id, name FROM shop.customers WHERE id < 10;

-- Without a key: the server adds a hidden `rowid`.
CREATE TABLE no_key (n int, label text);
INSERT INTO no_key SELECT i, i::text FROM generate_series(1, 1000) i;
-- The key has a hidden column too, for the shard.
CREATE TABLE sharded (id int PRIMARY KEY USING HASH, label text);
INSERT INTO sharded VALUES (1, 'a'), (2, 'b');

-- What rowdeo-testkit expects of every database.
CREATE TABLE contract (id bigint PRIMARY KEY, name text);
INSERT INTO contract VALUES
    (1, 'Ada'), (2, NULL), (9007199254740993, '<b>é🦀</b> ''q'' "d" \ ` ;--');
