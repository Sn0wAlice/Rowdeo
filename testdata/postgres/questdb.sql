CREATE TABLE trades (ts timestamp, symbol symbol, price double, amount long)
TIMESTAMP(ts) PARTITION BY DAY;
INSERT INTO trades
SELECT timestamp_sequence('2024-01-01', 60000000L), rnd_symbol('BTC', 'ETH'), rnd_double(), x
FROM long_sequence(5000);
CREATE MATERIALIZED VIEW hourly AS (
    SELECT ts, avg(price) AS price FROM trades SAMPLE BY 1h
) PARTITION BY MONTH;

-- What rowdeo-testkit expects of every database.
CREATE TABLE contract (id long, name varchar);
INSERT INTO contract VALUES
    (1, 'Ada'), (2, NULL), (9007199254740993, '<b>é🦀</b> ''q'' "d" \ ` ;--');
