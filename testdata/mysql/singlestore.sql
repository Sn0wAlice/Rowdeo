-- The same tables as in common.sql, without what SingleStore refuses: foreign keys, recursive
-- queries, dates at zero.
CREATE USER 'rowdeo'@'%' IDENTIFIED BY 'rowdeo_dev';
GRANT ALL ON *.* TO 'rowdeo'@'%';
SET NAMES utf8mb4;
CREATE DATABASE demo;
CREATE DATABASE shop;
-- For the tables that the tests create.
CREATE DATABASE scratch;
USE demo;

CREATE TABLE digits (d int);
INSERT INTO digits VALUES (0), (1), (2), (3), (4), (5), (6), (7), (8), (9);
CREATE VIEW thousand AS
SELECT a.d * 100 + b.d * 10 + c.d + 1 AS i FROM digits a, digits b, digits c;

CREATE TABLE shop.customers (
    id bigint AUTO_INCREMENT PRIMARY KEY,
    name varchar(100) NOT NULL,
    email varchar(200)
);

CREATE TABLE shop.orders (
    id bigint AUTO_INCREMENT PRIMARY KEY,
    customer_id bigint NOT NULL,
    amount decimal(12, 2) NOT NULL,
    created_at datetime NOT NULL
);

INSERT INTO shop.customers (id, name, email)
SELECT i, CONCAT('Customer ', i), IF(i % 10 <> 0, CONCAT('customer', i, '@example.com'), NULL)
FROM demo.thousand WHERE i <= 100;

INSERT INTO shop.orders (id, customer_id, amount, created_at)
SELECT i, 1 + i % 100, i * 1.37, DATE_ADD('2024-01-01', INTERVAL i HOUR) FROM demo.thousand;

CREATE VIEW shop.customer_totals AS
SELECT c.id, c.name, count(o.id) AS orders, sum(o.amount) AS total
FROM shop.customers c
LEFT JOIN shop.orders o ON o.customer_id = c.id
GROUP BY c.id, c.name;

-- Names that must be escaped everywhere: SQL, tree view and webview.
CREATE DATABASE odd;
CREATE TABLE odd.`select <b>x` (`a ``b`` c` int, `Été` text);
INSERT INTO odd.`select <b>x` VALUES (1, '<img src=x onerror=alert(1)>');

-- What rowdeo-testkit expects of every database.
CREATE TABLE contract (id bigint PRIMARY KEY, name text);
INSERT INTO contract VALUES
    (1, 'Ada'), (2, NULL), (9007199254740993, '<b>é🦀</b> ''q'' "d" \\ ` ;--');

CREATE TABLE million (id int, hash char(32), amount decimal(20, 6), at datetime);
INSERT INTO million
SELECT n, md5(n), n * 1.000001, DATE_ADD('2024-01-01', INTERVAL n SECOND)
FROM (SELECT (a.i - 1) * 1000 + b.i AS n FROM thousand a, thousand b) numbers;
DROP VIEW thousand;
DROP TABLE digits;

CREATE TABLE demo.types (
    id int PRIMARY KEY,
    tiny tinyint unsigned,
    big bigint,
    ubig bigint unsigned,
    num decimal(65, 30),
    flt float,
    dbl double,
    flag boolean,
    bits bit(10),
    txt text,
    code char(5),
    bin varbinary(10),
    fixed binary(3),
    raw blob,
    js json,
    day date,
    at datetime(6),
    ts timestamp NULL,
    span time(6),
    yr year,
    mood enum ('sad', 'ok', 'happy'),
    tags set ('a', 'b', 'c')
);
INSERT INTO demo.types VALUES
(
    1, 255, 9223372036854775807, 18446744073709551615,
    12345678901234567890123456789012345.123456789012345678901234567890,
    16777216, 0.1, true, b'1000000101', 'tab\t quote'' newline\n é 🦀', 'ab', x'00ff10', x'00ff10',
    x'c328', '{"b": 1.5, "a": 1234567890123456789}', '2024-02-29', '2024-02-29 12:34:56.123456',
    '2024-02-29 12:34:56', '-838:59:59', 2024, 'happy', 'a,c'
),
(
    2, 0, -9223372036854775808, 0, -0.000000000000000000000000000001, 1.5e-10, -1.7976931348623157e308,
    false, 0, '', '', '', '', '', 'null', '1000-01-01', '1000-01-01', '1970-01-02',
    '00:00:00.5', 1901, 'sad', ''
);
INSERT INTO demo.types (id) VALUES (3);

CREATE TABLE ready (ready int);
