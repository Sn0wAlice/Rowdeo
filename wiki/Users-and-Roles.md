# Users and roles

**Show Users and Roles**, in the menu of a connection, lists the accounts of its server: who they are, which roles they are in, and what each one may do.

It works on a [read-only](Connections#read-only-and-read-write) connection. Changing something takes a read-write one, and an account that has the right to do it.

## Read

Users come first, then roles. What the server made for itself is under **Built-in**, closed at first: Rowdeo does not change it, but you can add others to those roles.

Open an account for its roles and **its own rights**: what was given to that account itself. What it gets from a role is on the line of that role, and is not added up. Some servers can also forbid something: that line starts with **Forbidden**.

## Change

On a read-write connection:

- **New…** makes a user or a role.
- **Give a Right…** asks on what, then which rights.
- **Take Back…** is on the line of each right.
- **Add to a Role…**, and **Remove…** on the line of each role.
- **Make Active…** is for a role that the user has, but has to turn on at each connection. MySQL, MariaDB and ClickHouse work like that.
- **Change Password…**
- **Drop…**. Not on the account that this connection uses.

Each one is a single statement. You read it before it runs, with what it changes and what it does not. If the account changed since, nothing is sent. When the server accepts a statement but nothing changes, Rowdeo says so.

Rowdeo never drops with `CASCADE`. When something still depends on an account, the server refuses and Rowdeo shows why.

## Passwords

You type a password twice, in a hidden field. It is shown as `••••••` in the statement you read, and that is the only difference with the one that runs. Rowdeo writes it nowhere: not in the [history](History-and-Library), nor in a log or an error message.

The server may write the statements that it gets in its own logs. What Rowdeo sends depends on that:

| | What the server gets | What its logs may hold |
| --- | --- | --- |
| PostgreSQL | A SCRAM verifier made by Rowdeo | The verifier |
| MariaDB | The hash of `mysql_native_password`, made by Rowdeo | The hash |
| MySQL, SQL Server, ClickHouse, MongoDB, Percona | The password | Neither: they hide it |

Before version 10, PostgreSQL does not know these verifiers: Rowdeo refuses to set a password there, rather than send it as it is.

With a verifier or a hash, the server cannot check that the password is strong. MariaDB refuses it when `strict_password_validation` is on with a plugin that checks passwords.

Where the server gets the password itself, use [TLS](Connections): the review warns when the connection is not encrypted.

After you change the password of the account that a connection uses, edit that connection with the new one.

## What each database gives

| | Accounts | Rights can be given on | To see them, the account needs |
| --- | --- | --- | --- |
| PostgreSQL | Users and roles | A table, all the tables of a schema, a schema, a database | Nothing |
| MySQL, MariaDB | Users and roles | A table, a database, the server | `SELECT` on the tables of `mysql` |
| SQL Server | Logins, and the users and roles of this database | A table, a schema, this database, the server | Nothing, but it only sees some |
| ClickHouse | Users and roles | A table, a database, the server | `SELECT` on `system.users`, `system.roles`, `system.role_grants` and `system.grants` |
| MongoDB, Percona | Users and roles | Nothing: rights only come from roles | The role `userAdminAnyDatabase` |

- **PostgreSQL**: a user is a role that can log in. Except for databases, the rights are those of the database of the connection. What a role owns is not listed.
- **MySQL and MariaDB**: a user is a name and the host it connects from, so `ada @ %` and `ada @ localhost` are two users.
- **SQL Server**: a login opens the server, and a user lets it into one database. Make the login first, then its user.
- **ClickHouse**: the accounts of a configuration file are shown, not changed.
- **MongoDB**: a user belongs to the database it logs in to, usually `admin`.

## Limits

- Limits, expiry dates and attributes such as superuser are shown at most, not changed.
- Rowdeo does not let an account give its rights to others, and does not forbid with `DENY`. It shows both.
- Rights on columns, sequences, procedures and functions are shown, not changed.
- Roles of MongoDB are not made here, and what they may do is only shown.
- On a cluster of ClickHouse, only the server that answers is read and changed.
- On a MySQL server with `partial_revokes`, rights on a whole database are not given here.
- The first 2,000 rights of an account are read.
- The databases that only speak the protocol of another one, such as CockroachDB or TiDB, do not have this page. Neither do SQLite, Cloudflare D1 and DuckDB, which have no accounts.
