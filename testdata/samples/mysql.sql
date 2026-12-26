-- Select a statement and press Cmd+Alt+Enter, or run the whole file with the ▷ button.
-- For MySQL, MariaDB and TiDB. The other products have `demo.contract` and `demo.types`.

SELECT * FROM shop.customer_totals ORDER BY total DESC;

-- Every awkward type: nothing may be rounded or lost.
SELECT * FROM demo.types ORDER BY id;

-- HTML stored in the database must show as text.
SELECT * FROM `Odd "names"`.`select <b>x</b>`;

SELECT 'a ; in a text', 1--1 AS two; # a comment ; with a semicolon
