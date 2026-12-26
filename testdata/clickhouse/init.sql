CREATE DATABASE demo;

CREATE TABLE demo.events
(
    id UInt64,
    kind LowCardinality(String),
    amount Decimal(18, 4),
    at DateTime64(3, 'UTC')
)
ENGINE = MergeTree
ORDER BY (kind, id);

INSERT INTO demo.events
SELECT number, ['view', 'click', 'buy'][1 + number % 3], number * 1.25,
       toDateTime64('2024-01-01 00:00:00', 3, 'UTC') + number
FROM numbers(10000);

CREATE VIEW demo.events_by_kind AS
SELECT kind, count() AS events, sum(amount) AS total FROM demo.events GROUP BY kind;

-- Names that must be escaped everywhere: SQL, tree view and webview.
CREATE TABLE demo.`select <b>x</b>` (`a \`b\` c` Int32, `Été` String) ENGINE = MergeTree ORDER BY tuple();
INSERT INTO demo.`select <b>x</b>` VALUES (1, '<img src=x onerror=alert(1)>');

CREATE TABLE demo.types
(
    id UInt8,
    u64 UInt64,
    i128 Int128,
    u256 UInt256,
    dec Decimal(76, 20),
    f64 Float64,
    flag Bool,
    txt String,
    fixed FixedString(4),
    uid UUID,
    day Date,
    day32 Date32,
    dt DateTime('Europe/Paris'),
    dt64 DateTime64(9, 'UTC'),
    en Enum8('sad' = -1, 'happy' = 1),
    nullable Nullable(Int64),
    lc LowCardinality(Nullable(String)),
    arr Array(Nullable(UInt64)),
    nested_arr Array(Array(String)),
    m Map(String, UInt64),
    tup Tuple(UInt64, String),
    named Tuple(x Int128, y Array(String)),
    ip4 IPv4,
    ip6 IPv6
)
ENGINE = MergeTree
ORDER BY id;

INSERT INTO demo.types VALUES
(
    1, 18446744073709551615, -170141183460469231731687303715884105728,
    115792089237316195423570985008687907853269984665640564039457584007913129639935,
    '12345678901234567890123456789012345678901234567890.12345678901234567890', 0.1, true,
    'tab\t quote\' newline\n é 🦀', 'ab', '3f2504e0-4f89-11d3-9a0c-0305e82c3301',
    '2024-02-29', '1900-01-01', '2024-07-01 12:00:00', '2024-02-29 12:34:56.123456789', 'happy',
    -9223372036854775808, 'x', [18446744073709551615, NULL], [['a,b', ''], []],
    {'k': 18446744073709551615}, (18446744073709551615, 'it\'s'),
    (170141183460469231731687303715884105727, ['z']), '192.0.2.1', '2001:db8::1'
),
(
    2, 0, 0, 0, '-0.00000000000000000001', -inf, false, '', '',
    '00000000-0000-0000-0000-000000000000', '1970-01-01', '2299-12-31', '1970-01-01 01:00:00',
    '1970-01-01 00:00:00', 'sad', NULL, NULL, [], [], {}, (0, ''), (0, []), '0.0.0.0', '::'
);

-- What rowdeo-testkit expects of every database.
CREATE TABLE demo.contract (id Int64, name Nullable(String)) ENGINE = MergeTree ORDER BY id;
INSERT INTO demo.contract VALUES
    (1, 'Ada'), (2, NULL), (9007199254740993, '<b>é🦀</b> \'q\' "d" \\ ` ;--');

CREATE TABLE demo.million
(
    id UInt64,
    hash String,
    amount Decimal(20, 6),
    at DateTime('UTC')
)
ENGINE = MergeTree
ORDER BY id;

INSERT INTO demo.million
SELECT number + 1, lower(hex(MD5(toString(number + 1)))), number + 1, toDateTime('2024-01-01 00:00:00', 'UTC') + number + 1
FROM numbers(1000000);

-- Last one: the docker-compose healthcheck waits for it.
CREATE TABLE demo.ready (ok UInt8) ENGINE = MergeTree ORDER BY ok;
INSERT INTO demo.ready VALUES (1);
