# Troubleshooting

## Connecting

**The TLS handshake fails, or the server does not support TLS.** The form asks for TLS by default, and local servers rarely have it. For a server on your own machine, set **Encryption** to **None**. For another one, check that its certificate matches the host name and that [your system trusts it](Connections#encryption).

**"the server did not answer in time".** Rowdeo waits 15 seconds. Check the host, the port, the firewall and your VPN.

**ClickHouse closes the connection or answers something strange.** Rowdeo uses the native protocol: port 9000, or 9440 with TLS. 8123 and 8443 are for HTTP and do not work.

**SQL Server: "invalid peer certificate".** The server uses the certificate it made for itself, which proves nothing. See [its encryption](SQL-Server#encryption).

**"This server does not enforce read-only as … does", or "This server cannot enforce read-only".** The type of the database is not the right one, or the server has no way to refuse writes. Choose the right type, or turn **Read-only** off knowing what it means.

**"this user signs in with …, which Rowdeo does not know yet".** See [the known limits of MySQL](MySQL#known-limits).

**"this file cannot be written".** The connection is read-write, but your system protects the file. Change its permissions, or make the connection [read-only](SQLite#read-only).

**"Another program is using it."** Something else is writing to the SQLite file. Rowdeo waits 3 seconds, then gives up: try again when it is done.

**VS Code runs on a remote machine, in a container or in WSL.** Rowdeo connects from where the extension runs. `localhost` and the path of a file are then those of that machine, not yours.

## Running

**"The server refused this statement: the connection is read-only."** That is the protection at work. If you mean to write, clear **Read-only** in the [connection](Connections#read-only-and-read-write).

**ClickHouse refuses a query with `SETTINGS`.** A read-only session cannot change any setting. Remove them, or use a read-write connection.

**SQL Server refuses a `DECLARE` or a procedure in read-only.** Only a single `SELECT` can run there. See [its read-only](SQL-Server#read-only).

**"Rowdeo's database process stopped."** It restarts with your next action. If it happens again, please report it with the log below.

## Editing

**There is no way to edit.** The connection is read-only, this is a view, or it is one of the databases [where the table tab only reads](Edit-Rows#what-each-database-allows).

**"No primary key: rows can only be added."** See [what each database allows](Edit-Rows#what-each-database-allows).

**"This row was changed or deleted since it was loaded."** Someone else changed it. Refresh, then make your change again.

**ClickHouse: "the server would store …, not …".** The value does not fit its column. ClickHouse would have [stored another one silently](ClickHouse#editing).

## The Rowdeo view does nothing

Rowdeo is off in workspaces you have not trusted. Trust the folder, or open another one.

## Report a problem

The log is in the **Output** panel, under **Rowdeo**. [Open an issue](https://github.com/Sn0wAlice/Rowdeo/issues) with it, the version of your database and what you did. Passwords are never in the log, but a server's own error can quote a host name or a value: read it before you paste it.
