SELECT * FROM shop.short_names;

SHOW RANGES FROM TABLE no_key;

-- The key that the server adds to a table without one.
SELECT rowid, * FROM no_key LIMIT 10;
