-- Where the rows are.
SELECT gp_segment_id, count(*) FROM sales GROUP BY 1 ORDER BY 1;

EXPLAIN ANALYZE SELECT day, sum(amount) FROM sales GROUP BY 1;
