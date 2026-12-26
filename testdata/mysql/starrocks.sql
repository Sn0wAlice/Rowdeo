-- Loaded by the health check of compose.yml.
CREATE USER 'rowdeo'@'%' IDENTIFIED BY 'rowdeo_dev';
GRANT db_admin, cluster_admin, user_admin TO USER 'rowdeo'@'%';
ALTER USER 'rowdeo'@'%' DEFAULT ROLE ALL;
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
) PRIMARY KEY (id) DISTRIBUTED BY HASH (id) BUCKETS 1;

CREATE TABLE shop.orders (
    id int NOT NULL,
    customer_id int NOT NULL,
    amount decimal(12, 2) NOT NULL,
    created_at datetime NOT NULL
) PRIMARY KEY (id) DISTRIBUTED BY HASH (id) BUCKETS 1;

INSERT INTO shop.customers
SELECT generate_series + 1, concat('Customer ', generate_series + 1),
    if((generate_series + 1) % 10 <> 0, concat('customer', generate_series + 1, '@example.com'), NULL)
FROM TABLE(generate_series(0, 99));

INSERT INTO shop.orders
SELECT generate_series + 1, 1 + (generate_series + 1) % 100, (generate_series + 1) * 1.37, hours_add('2024-01-01', generate_series + 1)
FROM TABLE(generate_series(0, 999));

CREATE VIEW shop.customer_totals AS
SELECT c.id, c.name, sum(o.amount) AS total
FROM shop.customers c JOIN shop.orders o ON o.customer_id = c.id
GROUP BY c.id, c.name;

-- Names that must be escaped in SQL and in the interface.
CREATE TABLE odd.`select <b>x</b>` (
    `a b c` int, `Été` string
) DUPLICATE KEY (`a b c`) DISTRIBUTED BY HASH (`a b c`) BUCKETS 1;
INSERT INTO odd.`select <b>x</b>` VALUES (1, '<img src=x onerror=alert(1)>');

-- What rowdeo-testkit expects of every database.
CREATE TABLE contract (id bigint NOT NULL, name string)
PRIMARY KEY (id) DISTRIBUTED BY HASH (id) BUCKETS 1;
INSERT INTO contract VALUES
    (1, 'Ada'), (2, NULL), (9007199254740993, '<b>é🦀</b> \'q\' "d" \\ ` ;--');

CREATE TABLE million (id int, hash char(32), amount decimal(20, 6), at datetime)
DUPLICATE KEY (id) DISTRIBUTED BY HASH (id) BUCKETS 1;
INSERT INTO million
SELECT generate_series + 1, md5(cast(generate_series + 1 AS string)), (generate_series + 1) * 1.000001,
    seconds_add('2024-01-01', generate_series + 1)
FROM TABLE(generate_series(0, 999999));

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
    at datetime,
    items array<int>,
    dict map<varchar(10), int>,
    pair struct<a int, b varchar(10)>,
    bin varbinary
) PRIMARY KEY (id) DISTRIBUTED BY HASH (id) BUCKETS 1;
INSERT INTO types VALUES
(
    1, 127, 9223372036854775807, 170141183460469231731687303715884105727,
    12345678901234567890.123456789012345678, 16777216, 0.1, true, 'tab\t quote\' newline\n é 🦀', 'ab',
    '{"b": 1.5, "a": 1234567890123456789}', '2024-02-29', '2024-02-29 12:34:56.123456',
    [1, null, 3], map{'k': 1}, row(1, 'x'), to_binary('00ff10', 'hex')
),
(
    2, -128, -9223372036854775808, -170141183460469231731687303715884105728,
    -0.000000000000000001, 1.5e-10, -1.7976931348623157e308, false, '', '', 'null',
    '0000-01-01', '9999-12-31 23:59:59', [], map{}, row(null, null), to_binary('', 'hex')
);
INSERT INTO types (id) VALUES (3);

-- Adds up the rows that have the same key.
CREATE TABLE sales (
    day date NOT NULL,
    customer_id int NOT NULL,
    total decimal(38, 2) SUM NOT NULL DEFAULT "0"
) AGGREGATE KEY (day, customer_id) DISTRIBUTED BY HASH (day) BUCKETS 1;
INSERT INTO sales SELECT date(created_at), customer_id, amount FROM shop.orders;
