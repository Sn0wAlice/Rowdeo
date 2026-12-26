-- Build the test file first: cargo run -p rowdeo-sqlite --example testdata
-- Select a statement and press Cmd+Alt+Enter, or run the whole file with the ▷ button.

SELECT * FROM customer_totals ORDER BY total DESC;

-- Any column takes any type: nothing may be rounded, lost or confused.
SELECT *, typeof(i), typeof(u) FROM types ORDER BY id;

-- HTML stored in the database must show as text.
SELECT * FROM "select <b>""x""</b>";

-- The `;` inside a trigger do not end it. Only on this connection: a read-only one accepts it.
CREATE TEMP TABLE lasso (length INTEGER);
CREATE TEMP TRIGGER shorten AFTER INSERT ON lasso WHEN new.length > 10 BEGIN
    UPDATE lasso SET length = CASE WHEN length > 20 THEN 20 ELSE 10 END WHERE length > 10;
END;
INSERT INTO lasso VALUES (5), (15), (25);
SELECT * FROM lasso;
