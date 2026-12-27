# Live messages

Watch the messages that your applications send with `NOTIFY`, as they are sent. It works with PostgreSQL and TimescaleDB.

## Listen

In **Connections**, right-click a database and choose **Listen to Channels…**. Write the names of the channels, with commas between them, and press `Enter`. **Stop** ends the listening, and so does closing the tab.

- Messages belong to one database: listen in the one where they are sent.
- The server cannot list its channels, so you have to know their names.
- The case matters. `NOTIFY Orders`, without quotes, sends to `orders`, while `pg_notify('Orders', …)` sends to `Orders`.
- Put quotes around a name that has a comma: `"a, b"`.

To change the channels, stop first. The messages that you have stay in the tab.

## Read the messages

Each row has the time when it came, on the clock of your computer, its channel, its text (`payload`), and `pid`, the number of the server process that sent it. Press `Space` to read a long text on the side: when the first message is JSON, it is shown there on several lines.

The grid follows the last message. Scroll up and it stays where you are; go back to the end and it follows again.

You can select, copy and export the messages as in any grid: see [Copy rows](Copy-Rows) and [Export rows](Export-Rows). **Clear** empties the tab.

## What can be missing

- **The messages sent while you were not listening.** The server does not keep them.
- **Those sent after the connection is lost.** The tab says so, with the reason, and does not reconnect by itself: choose **Listen** again.
- **Part of a very big burst.** Up to 5,000 messages wait to be shown. Beyond that, the oldest ones are left out, and the line at the top says how many were missed.
- **The oldest ones.** The tab keeps the last 10,000 or so, and says how many it removed.
- **Doubles.** In one transaction, the server sends identical messages once.

Messages are kept in memory only, and are gone when you close the tab.

## What it does to your server

Listening opens one more connection, always read-only, even when yours is read-write. Rowdeo creates nothing: no trigger, no function. It only runs `LISTEN`, and it never sends a message.

A connection pooler such as PgBouncer, when it shares connections between transactions, does not pass messages on. Connect to the server itself. A standby server cannot listen either.
