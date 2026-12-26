-- Select a statement and press Cmd+Alt+Enter, or run the whole file with the ▷ button.

SELECT * FROM demo.events_by_kind ORDER BY total DESC;

-- Every awkward type: nothing may be rounded or lost.
SELECT * FROM demo.types ORDER BY id;

-- HTML stored in the database must show as text.
SELECT * FROM demo.`select <b>x</b>`;
