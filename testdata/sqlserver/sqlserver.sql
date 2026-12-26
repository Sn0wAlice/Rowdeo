-- The health check runs this again if it failed.
SET NOCOUNT ON;
IF DB_ID('demo') IS NOT NULL DROP DATABASE demo;
IF SUSER_ID('rowdeo') IS NOT NULL DROP LOGIN rowdeo;
GO
CREATE DATABASE demo;
GO
ALTER DATABASE demo SET RECOVERY SIMPLE;
CREATE LOGIN rowdeo WITH PASSWORD = 'rowdeo_dev', CHECK_POLICY = OFF, DEFAULT_DATABASE = demo;
-- To see the queries of the other connections. It is not an administrator.
GRANT VIEW SERVER STATE TO rowdeo;
GO
USE demo;
GO
CREATE USER rowdeo FOR LOGIN rowdeo;
ALTER ROLE db_owner ADD MEMBER rowdeo;
GO
CREATE SCHEMA shop;
GO
-- For the tables that the tests create.
CREATE SCHEMA scratch;
GO
CREATE TABLE shop.customers (
    id bigint IDENTITY PRIMARY KEY,
    name nvarchar(100) NOT NULL,
    email varchar(200)
);
CREATE TABLE shop.orders (
    id bigint IDENTITY PRIMARY KEY,
    customer_id bigint NOT NULL REFERENCES shop.customers (id),
    amount decimal(12, 2) NOT NULL,
    created_at datetime2(0) NOT NULL
);
WITH d (i) AS (SELECT i FROM (VALUES (0), (1), (2), (3), (4), (5), (6), (7), (8), (9)) d (i))
INSERT INTO shop.customers (name, email)
SELECT CONCAT('Customer ', i), IIF(i % 10 <> 0, CONCAT('customer', i, '@example.com'), NULL)
FROM (SELECT a.i * 10 + b.i + 1 AS i FROM d a CROSS JOIN d b) n ORDER BY i;
WITH d (i) AS (SELECT i FROM (VALUES (0), (1), (2), (3), (4), (5), (6), (7), (8), (9)) d (i))
INSERT INTO shop.orders (customer_id, amount, created_at)
SELECT 1 + i % 100, i * 1.37, DATEADD(hour, i, '2024-01-01')
FROM (SELECT a.i * 100 + b.i * 10 + c.i + 1 AS i FROM d a CROSS JOIN d b CROSS JOIN d c) n ORDER BY i;
GO
CREATE VIEW shop.customer_totals AS
SELECT c.id, c.name, COUNT(o.id) AS orders, SUM(o.amount) AS total
FROM shop.customers c
LEFT JOIN shop.orders o ON o.customer_id = c.id
GROUP BY c.id, c.name;
GO
-- Names that must be escaped everywhere: SQL, tree view and webview.
CREATE SCHEMA [Odd "[names]]"];
GO
CREATE TABLE [Odd "[names]]"].[select <b>x</b>] ([a [b]] c] int, [Été] nvarchar(max));
INSERT INTO [Odd "[names]]"].[select <b>x</b>] VALUES (1, '<img src=x onerror=alert(1)>');
GO
-- What rowdeo-testkit expects of every database.
CREATE TABLE contract (id bigint PRIMARY KEY, name nvarchar(200));
INSERT INTO contract VALUES
    (1, N'Ada'), (2, NULL), (9007199254740993, N'<b>é🦀</b> ''q'' "d" \ ` ;--');

CREATE TABLE million (id int NOT NULL, hash char(32), amount decimal(20, 6), at datetime2(0));
WITH d (i) AS (SELECT i FROM (VALUES (0), (1), (2), (3), (4), (5), (6), (7), (8), (9)) d (i)),
    k (i) AS (SELECT a.i * 100 + b.i * 10 + c.i FROM d a CROSS JOIN d b CROSS JOIN d c)
INSERT INTO million WITH (TABLOCK)
SELECT i, CONVERT(char(32), HASHBYTES('MD5', CONVERT(varchar(9), i)), 2), i * 1.000001,
    DATEADD(second, i, '2024-01-01')
FROM (SELECT a.i * 1000 + b.i + 1 AS i FROM k a CROSS JOIN k b) n;
GO
CREATE TABLE types (
    id int PRIMARY KEY,
    tiny tinyint,
    small smallint,
    big bigint,
    num decimal(38, 10),
    cash money,
    coins smallmoney,
    flt real,
    dbl float,
    flag bit,
    txt nvarchar(max),
    latin varchar(20) COLLATE French_CI_AS,
    utf8 varchar(20) COLLATE Latin1_General_100_CI_AS_SC_UTF8,
    greek varchar(20) COLLATE Greek_CI_AS,
    japanese varchar(20) COLLATE Japanese_CI_AS,
    dos varchar(20) COLLATE SQL_Latin1_General_CP437_CI_AS,
    dos850 varchar(max) COLLATE SQL_Latin1_General_CP850_CI_AS,
    code char(5),
    ncode nchar(5),
    bin varbinary(10),
    fixed binary(3),
    raw varbinary(max),
    old_text text,
    old_ntext ntext,
    old_image image,
    doc xml,
    day date,
    at datetime,
    minute smalldatetime,
    at2 datetime2,
    zone datetimeoffset(3),
    span time(3),
    uid uniqueidentifier,
    variant sql_variant,
    node hierarchyid,
    place geography,
    shape geometry,
    owner sysname NULL
);
INSERT INTO types VALUES
(
    1, 255, 32767, 9223372036854775807, 1234567890123456789012345678.0123456789,
    922337203685477.5807, 214748.3647, 16777216, 0.1, 1, N'tab	 quote'' newline
 é 🦀', N'œuf à 5 €', N'é🦀', N'αβγ', N'日本語', N'é░', N'éÁ', 'ab', N'é', 0x00FF10, 0x00FF10, 0xC328,
    'old é', N'old 🦀', 0xC328, N'<a b="1">é&lt;</a>', '2024-02-29', '2024-02-29T12:34:56.997',
    '2024-02-29T12:34:00', '2024-02-29 12:34:56.1234567', '2024-02-29 12:34:56.123 +05:30',
    '23:59:59.999', '6F9619FF-8B86-D011-B42D-00C04FC964FF', CAST(CAST(1.50 AS decimal(5, 2)) AS sql_variant), '/1/2/',
    geography::Point(48.85, 2.35, 4326), geometry::Point(1, 2, 0), N'dbo'
),
(
    2, 0, -32768, -9223372036854775808, -0.0000000001, -922337203685477.5808, -214748.3648, 1.5e-10,
    -1.7976931348623157e308, 0, '', '', '', '', '', '', '', '', '', 0x, 0x, 0x, '', '', 0x, N'',
    '0001-01-01', '1753-01-01', '1900-01-01', '0001-01-01', '0001-01-01 00:00:00 +00:00', '00:00:00.5',
    '00000000-0000-0000-0000-000000000000', CAST(N'text é' AS sql_variant), '/', geography::STGeomFromText('POINT EMPTY', 4326),
    geometry::STGeomFromText('POINT EMPTY', 0), N''
);
INSERT INTO types (id) VALUES (3);
GO
-- What could be tried to write on a read-only connection.
CREATE SEQUENCE steps AS int START WITH 1;
GO
CREATE PROCEDURE one AS SELECT id, name FROM contract;
GO
CREATE PROCEDURE way_out AS
BEGIN
    IF @@TRANCOUNT > 0 COMMIT;
    INSERT INTO contract VALUES (666, 'escaped');
    SELECT id FROM contract;
END
GO
CREATE PROCEDURE next_step AS SELECT NEXT VALUE FOR steps AS step;
GO
CREATE PROCEDURE several AS
BEGIN
    SELECT 1 AS a;
    SELECT 2 AS b;
END
GO
