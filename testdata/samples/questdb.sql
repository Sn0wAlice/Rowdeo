SELECT ts, symbol, avg(price) FROM trades SAMPLE BY 6h;

-- The last trade of each symbol.
SELECT * FROM trades LATEST ON ts PARTITION BY symbol;
