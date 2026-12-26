-- One million rows.
SELECT * FROM public.million;

-- Never ends: to try Cancel.
-- SELECT count(*) FROM generate_series(1, 1000000000000);

-- Refused by the server on a read-only connection.
-- DELETE FROM shop.orders;
