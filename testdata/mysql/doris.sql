-- Loaded by the health check of compose.yml.
CREATE USER 'rowdeo'@'%' IDENTIFIED BY 'rowdeo_dev';
GRANT ALL ON *.*.* TO 'rowdeo'@'%';
GRANT ADMIN_PRIV ON *.*.* TO 'rowdeo'@'%';
CREATE DATABASE demo;
CREATE DATABASE shop;
-- For the tables that the tests create.
CREATE DATABASE scratch;
CREATE DATABASE odd;
USE demo;

CREATE TABLE shop.customers (
    id int NOT NULL,
    name varchar(100) NOT NULL,
    email varchar(200)
) UNIQUE KEY (id) DISTRIBUTED BY HASH (id) BUCKETS 1;

CREATE TABLE shop.orders (
    id int NOT NULL,
    customer_id int NOT NULL,
    amount decimal(12, 2) NOT NULL,
    created_at datetime NOT NULL
) UNIQUE KEY (id) DISTRIBUTED BY HASH (id) BUCKETS 1;

INSERT INTO shop.customers
SELECT number + 1, concat('Customer ', number + 1),
    if((number + 1) % 10 <> 0, concat('customer', number + 1, '@example.com'), NULL)
FROM numbers("number" = "100");

INSERT INTO shop.orders
SELECT number + 1, 1 + (number + 1) % 100, (number + 1) * 1.37, hours_add('2024-01-01', number + 1)
FROM numbers("number" = "1000");

CREATE VIEW shop.customer_totals AS
SELECT c.id, c.name, sum(o.amount) AS total
FROM shop.customers c JOIN shop.orders o ON o.customer_id = c.id
GROUP BY c.id, c.name;

-- Names that must be escaped in SQL and in the interface.
CREATE TABLE odd.`select <b>x</b>` (
    `a ``b`` c` int, `Été` string
) DUPLICATE KEY (`a ``b`` c`) DISTRIBUTED BY HASH (`a ``b`` c`) BUCKETS 1;
INSERT INTO odd.`select <b>x</b>` VALUES (1, '<img src=x onerror=alert(1)>');

-- What rowdeo-testkit expects of every database.
CREATE TABLE contract (id bigint NOT NULL, name string)
UNIQUE KEY (id) DISTRIBUTED BY HASH (id) BUCKETS 1;
INSERT INTO contract VALUES
    (1, 'Ada'), (2, NULL), (9007199254740993, '<b>é🦀</b> \'q\' "d" \\ ` ;--');

CREATE TABLE million (id int, hash char(32), amount decimal(20, 6), at datetime)
DUPLICATE KEY (id) DISTRIBUTED BY HASH (id) BUCKETS 1;
INSERT INTO million
SELECT number + 1, md5(cast(number + 1 AS string)), (number + 1) * 1.000001,
    seconds_add('2024-01-01', number + 1)
FROM numbers("number" = "1000000");

CREATE TABLE types (
    id int NOT NULL,
    tiny tinyint,
    big bigint,
    ubig largeint,
    num decimal(38, 18),
    flt float,
    dbl double,
    flag boolean,
    txt string,
    code char(5),
    js json,
    day date,
    at datetime(6),
    items array<int>,
    dict map<string, int>,
    pair struct<a: int, b: string>,
    ip ipv4
) UNIQUE KEY (id) DISTRIBUTED BY HASH (id) BUCKETS 1;
INSERT INTO types VALUES
(
    1, 127, 9223372036854775807, 170141183460469231731687303715884105727,
    12345678901234567890.123456789012345678, 16777216, 0.1, true, 'tab\t quote\' newline\n é 🦀', 'ab',
    '{"b": 1.5, "a": 1234567890123456789}', '2024-02-29', '2024-02-29 12:34:56.123456',
    [1, null, 3], {'k': 1}, {1, 'x'}, '192.168.0.1'
),
(
    2, -128, -9223372036854775808, -170141183460469231731687303715884105728,
    -0.000000000000000001, 1.5e-10, -1.7976931348623157e308, false, '', '', 'null',
    '0000-01-01', '9999-12-31 23:59:59', [], {}, {null, null}, '0.0.0.0'
);
INSERT INTO types (id) VALUES (3);

-- Adds up the rows that have the same key.
CREATE TABLE sales (
    day date NOT NULL,
    customer_id int NOT NULL,
    total decimal(12, 2) SUM NOT NULL DEFAULT "0"
) AGGREGATE KEY (day, customer_id) DISTRIBUTED BY HASH (day) BUCKETS 1;
INSERT INTO sales SELECT date(created_at), customer_id, amount FROM shop.orders;
