# Security

## What Rowdeo guarantees

- **Read-only by default, enforced by the server.** Rowdeo never decides from the text of a query whether it writes. [PostgreSQL](PostgreSQL#read-only), [MySQL](MySQL#read-only), [SQL Server](SQL-Server#read-only), [ClickHouse](ClickHouse#read-only), [MongoDB](MongoDB#read-only), [SQLite](SQLite#read-only), [Cloudflare D1](Cloudflare-D1#read-only) and [DuckDB](DuckDB#read-only) each have their way. Some databases have none, such as libSQL, TiDB or QuestDB: their connections are always marked read-write. [The list](Home#databases) says which.
- **Write access is a choice you make for each connection,** and it stays visible: see [Connections](Connections#read-only-and-read-write).
- **Passwords stay in your system's secret storage.** They are never in the settings, the logs, the arguments of a process or an error message.
- **TLS is verified by default,** with no silent fallback to an unencrypted connection.
- **A pasted [MongoDB address](MongoDB#connecting) is never kept.** Its password goes to the secret storage. An option that would weaken the connection is refused, and one that Rowdeo does not use is shown.
- **The DNS is not trusted.** The servers it lists for a [`mongodb+srv` address](MongoDB#atlas-and-other-mongodbsrv-addresses) must be in the domain of that address, and each one must have a certificate for its own name.
- **Edited values and [parameters](Run-Queries#parameters) are sent apart from the SQL,** never pasted into it. Queries, edits and imports for MongoDB are sent as values and never run as JavaScript. What an import that failed removes [can only be its own](MongoDB#importing). The values you type for a query stay in memory.
- **Content from the database is displayed as text.** It cannot become part of the page, and the pages load nothing from the internet.
- **The results of [documents](Documents#the-last-results-stay) stay out of your project,** in the storage of the extension, and a document never runs a query by itself.
- **Values never go from one connection to another without your agreement.** [Linked blocks](Documents#between-two-connections) of a document can do that: Rowdeo first shows the connections, the columns and the queries, and asks again when any of them changes.
- **[Saved filters](Filters#save-a-filter) stay on your computer,** in the storage of the extension. They are not in your settings or your project, and are deleted with their connection.
- **The [history and the library](History-and-Library) stay on your computer,** in the storage of the extension: not in your project, your settings or Settings Sync. Deleting a connection deletes its history.
- **Off in untrusted workspaces.** Rowdeo does not start until you trust the folder.
- **No telemetry.** Rowdeo opens no connection other than those to your databases, and asks your DNS where they are.

## What it cannot do

- **Read-only protects data, not everything a server can do.** An account with high rights can still call functions that act outside a transaction, such as `pg_terminate_backend` on PostgreSQL, or run `SET GLOBAL` and `SELECT ... INTO OUTFILE` on MySQL. On a server that matters, use an account with few rights as well.
- **On ClickHouse, a read-only session accepts `BACKUP` and `UNDROP TABLE`** from the users who have the right. Rowdeo then shows the connection as **partly read-only**. [How to close this gap](ClickHouse#what-read-only-lets-through).
- **Measuring an [execution plan](Execution-Plans#measuring-runs-the-statement) runs the statement,** writes included, except on MySQL, which still runs its functions. Rowdeo asks first on a read-write connection. An estimated plan does not run it, but [MySQL and MariaDB may run its functions](Execution-Plans#even-an-estimate-can-run-something) to make it.
- **A heavy query is still heavy.** A read-only query can load a production server like any other.
- **Your `WHERE` is your own SQL.** The filter of a table tab runs as you typed it, with the rights of the connection.
- **The values you agree to send are in the other database's hands.** Its server may write them in its logs, and Rowdeo cannot take them back. Read the queries of a document from someone else before you agree.
- **The key of a [client certificate](MongoDB#accounts) stays where you put it.** Rowdeo keeps the path of the file and does not protect it: give the key a passphrase.
- **Encryption set to None hides nothing** from whoever is on the network.
- **The [activity of a server](Activity) shows the statements of other people.** They may hold personal data. Rowdeo writes them nowhere and stops reading when the tab is hidden, but whoever sees your screen sees them.
- **The password of an account you make or change is never shown or kept.** Where the server would write it in its logs, Rowdeo sends [a hash instead](Users-and-Roles#passwords).
- **The history may hold a secret or personal data.** It keeps the text of your queries, not encrypted, but not the values of parameters. Rowdeo leaves out the statements that look like they hold a password or a key, but [misses some](History-and-Library#what-is-not-written). The gear of the **History** view turns it off, and the button next to it clears it.
- **[Comparing](Compare-Tables#limits) or [joining](Join-or-Stack#limits) big tables writes temporary files.** They hold rows of the sources, in a folder that only your account can read. They are not encrypted, and go away with the page or the result. If Rowdeo is killed, the next comparison or join removes them.

## How it is built

The interface does not talk to databases. A separate local process does, started by the extension, which reads and writes messages on its standard input and output and opens no port. [Development](Development#how-it-fits-together) has the details.
