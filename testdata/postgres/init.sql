CREATE SCHEMA shop;

CREATE TABLE shop.customers (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    name text NOT NULL,
    email text UNIQUE
);

CREATE TABLE shop.orders (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    customer_id bigint NOT NULL REFERENCES shop.customers (id),
    amount numeric(12, 2) NOT NULL,
    created_at timestamptz NOT NULL
);

INSERT INTO shop.customers (name, email)
SELECT 'Customer ' || i, CASE WHEN i % 10 <> 0 THEN 'customer' || i || '@example.com' END
FROM generate_series(1, 100) i;

INSERT INTO shop.orders (customer_id, amount, created_at)
SELECT 1 + i % 100, i * 1.37, timestamptz '2024-01-01 00:00:00+00' + i * interval '1 hour'
FROM generate_series(1, 1000) i;

CREATE VIEW shop.customer_totals AS
SELECT c.id, c.name, count(o.id) AS orders, sum(o.amount) AS total
FROM shop.customers c
LEFT JOIN shop.orders o ON o.customer_id = c.id
GROUP BY c.id;

CREATE MATERIALIZED VIEW shop.daily_orders AS
SELECT (created_at AT TIME ZONE 'UTC')::date AS day, count(*) AS orders
FROM shop.orders
GROUP BY 1;

-- Names that must be escaped everywhere: SQL, tree view and webview.
CREATE SCHEMA "Odd ""names""";
CREATE TABLE "Odd ""names"""."select <b>x</b>" ("a ""b"" c" int, "Été" text);
INSERT INTO "Odd ""names"""."select <b>x</b>" VALUES (1, '<img src=x onerror=alert(1)>');

CREATE TYPE public.mood AS ENUM ('sad', 'ok', 'happy');
CREATE TYPE public.pair AS (x int, y text);

CREATE TABLE public.types (
    id int PRIMARY KEY,
    big bigint,
    num numeric,
    dbl double precision,
    flag boolean,
    txt text,
    bin bytea,
    uid uuid,
    js json,
    jsb jsonb,
    ints int[],
    texts text[],
    matrix int[][],
    day date,
    ts timestamp,
    tstz timestamptz,
    span interval,
    ip inet,
    during tstzrange,
    feeling public.mood,
    composite public.pair
);

INSERT INTO public.types VALUES
(
    1,
    9223372036854775807,
    123456789012345678901234567890.123456789012345678901234567890,
    0.1,
    true,
    E'tab\t quote'' newline\n é 🦀',
    '\x00ff10',
    '3f2504e0-4f89-11d3-9a0c-0305e82c3301',
    '{"b": 1.10, "a": 12345678901234567890}',
    '{"b": 1.10, "a": 12345678901234567890}',
    ARRAY[1, NULL, 3],
    ARRAY['a,b', 'NULL', NULL, '', '"q"'],
    ARRAY[[1, 2], [3, 4]],
    '2024-02-29',
    '2024-02-29 12:34:56.123456',
    '2024-02-29 12:34:56.123456+02',
    '1 year 2 months 3 days 04:05:06.789',
    '2001:db8::1/64',
    '[2024-01-01 00:00+00, 2024-02-01 00:00+00)',
    'happy',
    ROW(1, 'a,b')
),
(
    2, -9223372036854775808, 'NaN', '-Infinity', false, '', '', NULL, 'null', 'null', '{}', '{}',
    '{}', 'infinity', '-infinity', 'infinity', '0', '10.0.0.1', 'empty', 'sad', ROW(NULL, NULL)
);
INSERT INTO public.types (id) VALUES (3);

-- What rowdeo-testkit expects of every database.
CREATE TABLE public.contract (id bigint PRIMARY KEY, name text);
INSERT INTO public.contract VALUES
    (1, 'Ada'), (2, NULL), (9007199254740993, '<b>é🦀</b> ''q'' "d" \ ` ;--');

CREATE TABLE public.million AS
SELECT i AS id, md5(i::text) AS hash, (i * 1.000001)::numeric(20, 6) AS amount,
       timestamptz '2024-01-01 00:00:00+00' + i * interval '1 second' AS at
FROM generate_series(1, 1000000) i;

ANALYZE;

-- A second database, to browse several of them from one connection.
CREATE DATABASE rowdeo_other;
\connect rowdeo_other
CREATE TABLE public.notes (id int PRIMARY KEY, body text);
INSERT INTO public.notes VALUES (1, 'from the other database');
