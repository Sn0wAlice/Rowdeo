SELECT * FROM shop.short_names;

-- The tablets of the cluster.
SELECT * FROM yb_servers();

EXPLAIN (ANALYZE, DIST) SELECT * FROM shop.customers WHERE id = 7;
