-- For the products close to MySQL: MySQL, MariaDB and TiDB.
SET NAMES utf8mb4;
CREATE DATABASE demo;
CREATE DATABASE shop;
-- For the tables that the tests create.
CREATE DATABASE scratch;
USE demo;

CREATE TABLE shop.customers (
    id bigint AUTO_INCREMENT PRIMARY KEY,
    name varchar(100) NOT NULL,
    email varchar(200) UNIQUE
);

CREATE TABLE shop.orders (
    id bigint AUTO_INCREMENT PRIMARY KEY,
    customer_id bigint NOT NULL,
    amount decimal(12, 2) NOT NULL,
    created_at datetime NOT NULL,
    FOREIGN KEY (customer_id) REFERENCES shop.customers (id)
);

INSERT INTO shop.customers (id, name, email)
WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 100)
SELECT i, CONCAT('Customer ', i), IF(i % 10 <> 0, CONCAT('customer', i, '@example.com'), NULL) FROM n;

INSERT INTO shop.orders (id, customer_id, amount, created_at)
WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1000)
SELECT i, 1 + i % 100, i * 1.37, DATE_ADD('2024-01-01', INTERVAL i HOUR) FROM n;

CREATE VIEW shop.customer_totals AS
SELECT c.id, c.name, count(o.id) AS orders, sum(o.amount) AS total
FROM shop.customers c
LEFT JOIN shop.orders o ON o.customer_id = c.id
GROUP BY c.id, c.name;

-- Names that must be escaped everywhere: SQL, tree view and webview.
CREATE DATABASE `Odd "names"`;
CREATE TABLE `Odd "names"`.`select <b>x</b>` (`a ``b`` c` int, `Été` text);
INSERT INTO `Odd "names"`.`select <b>x</b>` VALUES (1, '<img src=x onerror=alert(1)>');

-- What rowdeo-testkit expects of every database.
CREATE TABLE demo.contract (id bigint PRIMARY KEY, name text);
INSERT INTO demo.contract VALUES
    (1, 'Ada'), (2, NULL), (9007199254740993, '<b>é🦀</b> ''q'' "d" \\ ` ;--');

CREATE TABLE demo.million (id int, hash char(32), amount decimal(20, 6), at datetime);
INSERT INTO demo.million
WITH RECURSIVE d (i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM d WHERE i < 999)
SELECT a.i * 1000 + b.i + 1, LEFT(SHA2(a.i * 1000 + b.i + 1, 256), 32), (a.i * 1000 + b.i + 1) * 1.000001,
    DATE_ADD('2024-01-01', INTERVAL a.i * 1000 + b.i + 1 SECOND)
FROM d a CROSS JOIN d b
ORDER BY 1;

SET sql_mode = '';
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
    span time(3),
    yr year,
    mood enum ('sad', 'ok', 'happy'),
    tags set ('a', 'b', 'c')
);
INSERT INTO demo.types VALUES
(
    1, 255, 9223372036854775807, 18446744073709551615,
    12345678901234567890123456789012345.123456789012345678901234567890,
    16777216, 0.1, true, b'1000000101', 'tab\t quote'' newline\n é 🦀', 'ab', x'00ff10', x'00ff10',
    x'c328', '{"b": 1.10, "a": 1234567890123456789}', '2024-02-29', '2024-02-29 12:34:56.123456',
    '2024-02-29 12:34:56', '-838:59:59', 2024, 'happy', 'a,c'
),
(
    2, 0, -9223372036854775808, 0, -0.000000000000000000000000000001, 1.5e-10, -1.7976931348623157e308,
    false, 0, '', '', '', '', '', 'null', '0000-00-00', '0000-00-00 00:00:00', '0000-00-00 00:00:00',
    '00:00:00.5', 1901, 'sad', ''
);
INSERT INTO demo.types (id) VALUES (3);
