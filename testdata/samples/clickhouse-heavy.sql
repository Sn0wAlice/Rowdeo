-- One million rows.
SELECT * FROM demo.million;

-- Runs for a very long time: to try Cancel.
-- SELECT sum(sipHash64(number)) FROM numbers(1000000000000);

-- Refused by the server on a read-only connection.
-- TRUNCATE TABLE demo.events;
