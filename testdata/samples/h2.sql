SELECT * FROM shop.short_names;

SELECT h2version(), * FROM information_schema.settings LIMIT 20;

-- Slow on purpose: try the cancel button.
SELECT sum(rand()) FROM system_range(1, 100000000000);
