-- To try the results grid on a million rows, then Cancel on a query that never ends.

SELECT * FROM million;

WITH RECURSIVE s (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM s) SELECT count(*) FROM s;
