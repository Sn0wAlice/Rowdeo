-- One row per hour, computed by TimescaleDB as the data arrives.
SELECT * FROM hourly ORDER BY hour, device LIMIT 48;

SELECT time_bucket('1 day', time) AS day, max(temperature) FROM conditions GROUP BY 1 ORDER BY 1;

-- The chunks, which the tree leaves out.
SELECT * FROM timescaledb_information.chunks;
