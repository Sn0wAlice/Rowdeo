# History and library

Two views under your connections. **History** fills itself with what you run. **Library** only holds what you put there.

## The history

Each run of a query file gets a line when it ends: its query, how it ended, its rows, its time and its connection. While a query runs, it is at the top, with a button to cancel it.

- Choose a line to open its query in a new file.
- **Run Again** opens it, then runs it on its connection, exactly as from the editor: a [missing `WHERE`](Run-Queries#a-forgotten-where) is still asked about, and so are the [parameters](Run-Queries#parameters).
- Right-click a line to delete it, or to save its query to the library.

Exports, [documents](Documents), comparisons, joins and table tabs do not go in the history. Neither does a query that still runs when VS Code closes.

### What is not written

- The values of [parameters](Run-Queries#parameters).
- The rows, and the error messages of the server, which may quote your data.
- The statements that look like they hold a secret. Their place says `not kept, it may hold a secret`, and the script cannot run again from the history.
- Scripts longer than 100 KB.

Rowdeo leaves out a statement when:

- it is not one of the usual ones: queries, `INSERT`, `UPDATE`, `DELETE`, `MERGE`, transactions, and `CREATE`, `ALTER`, `DROP` or `TRUNCATE` on a table, a view, an index or a schema. `CREATE USER`, `ALTER ROLE`, `SET`, `COPY`, `ATTACH`, `CALL` and `EXEC` are never kept;
- it holds a value and a word such as `password`, `token`, `secret` or `api_key`;
- it calls or creates something that reads elsewhere with a value, such as `s3(…)`, `dblink(…)`, `OPENROWSET(…)` or `ENGINE = Kafka`;
- it holds an address with a password or parameters, or a known kind of key.

On MongoDB, only the statements that Rowdeo reads are kept, those that write included. Names such as `password` are looked for at every level of the objects, in the names of collections and in comments.

**This lowers the risk, and protects nothing.** It reads words, so it misses secrets that nothing announces: `INSERT INTO users VALUES ('ada', 'hunter2')` is kept, and so is `SELECT login('ada', 'hunter2')`. All the personal data that you write in a query is kept too. [Turn the history off](#turn-it-off-or-clear-it) if that matters on your computer.

### Where it is

In the storage that VS Code gives to Rowdeo, on the computer where Rowdeo runs: never in your project, your settings or Settings Sync. On macOS and Linux, only your user account can read the files. On Windows, they have the rights of your user folder. They are not encrypted.

It holds 500 runs and 5 MB at most. The oldest ones go first. All your windows share it, whatever their VS Code profile: a run on a connection that a profile does not have says `Unknown connection` there.

### Turn it off or clear it

The gear at the top of **History** opens [its setting](Shortcuts-and-Settings#settings). Once off, new runs are not kept, but **those already there stay** until you clear them.

The button next to it clears the history of every connection. Deleting a connection deletes its history.

## The library

- **Save Query to Library…**, with a right-click in a SQL file, saves the selection or the whole file, with a name and in a folder of your choice. The same name in the same folder replaces the query, after a question.
- **Keep Query as Draft**, in the same menu, keeps it without a name. **Rename or Move…** turns a draft into a query.
- **Add to Favorites**, with a right-click on a table or a view under your connections, keeps it at hand.

Choose a query to open a copy of it. Save the copy to the library to change the original: its folder and its name are suggested. The arrow of a query runs it on the connection it was written for.

The library is stored like [the history](#where-it-is), without its limits. When a query looks like it holds a secret, by the same imperfect rule, Rowdeo tells you first, and you decide.

Deleting a connection takes its favorite tables away. Your queries stay, and ask for another connection when they run.
