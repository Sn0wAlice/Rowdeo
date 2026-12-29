# Connections

## The form

| Field | What it is |
| --- | --- |
| Name | How the connection is called in the tree, the status bar and the results. |
| Database type | Decides which fields appear, and the usual port. |
| File | For databases that are a file, such as [SQLite](SQLite#opening-a-file) or [DuckDB](DuckDB#opening-a-database), and for data files. It replaces the fields of a server. |
| Colour | A dot next to the name wherever you use the connection, and the colour of its name in the tree. Red for production, say. |
| Host, Port | Where the server is. The port follows the database type and the encryption until you type your own. |
| User, Password | The password goes to your system's secret storage. When you edit a connection, leave it empty to keep the saved one. |
| Database | Where queries run, unless [a file chooses another one](Run-Queries#which-connection-and-database). Left empty, the server decides, and Rowdeo asks when it has none. |
| Servers from the DNS, replica set, database of the account, client certificate | Only for [MongoDB](MongoDB#connecting). |
| Encryption | TLS with a verified certificate, or none. |
| Read-only | On by default, where the database can enforce it. |

**Test Connection** connects, shows the version of the server and disconnects. It saves nothing, and does not need a name.

### Paste an address

Paste a whole address as the host, such as `postgres://user:password@host:5432/shop`, and it fills in the fields. It also chooses the database type. Rowdeo reads the addresses of PostgreSQL, MySQL, MariaDB, SQL Server, ClickHouse, libSQL and MongoDB, with `jdbc:` in front or not.

An address that asks for no encryption does not turn it off: Rowdeo tells you, and you choose.

## Read-only and read-write

A read-only connection cannot change data, whatever you run: the server refuses. Rowdeo does not read your SQL to guess. How each database does it is on its page: [PostgreSQL](PostgreSQL#read-only) and [its cousins](PostgreSQL-Family#read-only), [MySQL and MariaDB](MySQL#read-only), [SQL Server](SQL-Server#read-only), [ClickHouse](ClickHouse#read-only), [MongoDB](MongoDB#read-only), [SQLite](SQLite#read-only), [Cloudflare D1](Cloudflare-D1#read-only), [DuckDB](DuckDB#read-only).

To write, clear the **Read-only** box of that connection. It is then marked everywhere:

- `RW` in the tree;
- a highlighted status bar item with an open padlock;
- **Read-write**, with an open padlock, above the results and in table tabs.

A table tab always says which connection it is on, and **Read-only** with a closed padlock when nothing can be changed.

A common setup is two connections to the same server: one read-only for every day, one read-write for when you need it.

If a database has no way to enforce read-only, as with [libSQL](SQLite#libsql) or [TiDB](MySQL#read-only), the form says so and the box cannot be ticked. Use an account that has no right to write.

## Encryption

With TLS, the certificate and the host name are checked against the certificates your system trusts. Rowdeo never falls back to an unencrypted connection by itself.

For a server with a private certificate authority, add that authority to your system. There is no option to skip the check.

With **None**, the password and the data travel in clear. Keep it for your own machine, or for a tunnel that already encrypts. When a test fails on TLS on your own machine, **Test Without Encryption** chooses it for you.

## Where it is stored

Connections are kept in the storage VS Code gives to extensions, and passwords in the secret storage. Of a client certificate, only the path of its file is kept. Nothing is written in your settings or your workspace, so nothing can end up in a commit.

Deleting a connection deletes its password, its [history](History-and-Library) and its favorite tables too. The database is not touched.

## On a connection

Right-click a connection in the tree to open a new query on it, test it, edit it, disconnect it or delete it. Its logo is in colour while it is connected and grey otherwise. Disconnecting stops the queries that run on it.
