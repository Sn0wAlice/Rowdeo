-- Select a statement and press Cmd+Alt+Enter, or run the whole file with the ▷ button.

SELECT * FROM shop.customer_totals ORDER BY total DESC;

-- Every awkward type: nothing may be rounded or lost.
SELECT * FROM types ORDER BY id;

-- HTML stored in the database must show as text.
SELECT * FROM [Odd "[names]]"].[select <b>x</b>];
GO

-- A batch runs whole: this one needs a read-write connection.
DECLARE @least decimal(12, 2) = 1000;
SELECT 'a ; in a text' AS note, * FROM shop.orders WHERE amount > @least;
GO
