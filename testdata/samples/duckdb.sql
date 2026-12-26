-- Build the test files first: cargo run -p rowdeo-duckdb --example testdata
-- Select a statement and press Cmd+Alt+Enter, or run the whole file with the ▷ button.

FROM customer_totals ORDER BY total DESC;

-- Nothing may be rounded or lost, down to what is nested.
SELECT * FROM types ORDER BY id;
SELECT * FROM test_all_types();

-- HTML stored in the database must show as text.
FROM "select <b>""x""</b>";

-- One pass over a million rows.
SUMMARIZE million;

-- To cancel: it would take hours.
SELECT count(*) FROM range(3000000) a, range(3000000) b;

-- A read-only connection refuses both.
INSERT INTO no_key VALUES (3, 'x');
COPY customers TO '/tmp/rowdeo-customers.csv';
