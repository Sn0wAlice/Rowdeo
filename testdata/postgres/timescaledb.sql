-- What rowdeo-testkit expects of every database.
CREATE TABLE contract (id bigint PRIMARY KEY, name text);
INSERT INTO contract VALUES
    (1, 'Ada'), (2, NULL), (9007199254740993, '<b>é🦀</b> ''q'' "d" \ ` ;--');

-- Ten days, so several chunks.
CREATE TABLE conditions (
    time timestamptz NOT NULL,
    device int NOT NULL,
    temperature double precision,
    PRIMARY KEY (time, device)
);
SELECT create_hypertable('conditions', by_range('time', interval '1 day'));
INSERT INTO conditions
SELECT timestamptz '2024-01-01 00:00:00+00' + i * interval '1 minute', d, 20 + d + sin(i / 100.0)
FROM generate_series(0, 14399) i, generate_series(1, 2) d;

CREATE MATERIALIZED VIEW hourly WITH (timescaledb.continuous) AS
SELECT time_bucket('1 hour', time) AS hour, device, avg(temperature) AS temperature
FROM conditions
GROUP BY 1, 2;

ANALYZE;
