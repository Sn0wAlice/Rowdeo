# Execution plans

A plan is the way the server chose to run a statement: which tables it reads, with which index, in which order. Rowdeo shows it as a tree, with the step that weighs the most first in sight.

It repeats what the server says, and gives no advice: a big step is not always a problem.

![A query, and its measured plan with the step that takes the most time](images/plan.webp)

## Open a plan

In a SQL file, right-click the play button of the editor, or open the arrow next to it:

- **Show Estimated Plan** asks the server what it would do. The statement does not run.
- **Run and Measure Plan…** really runs the statement, then shows what each step took.

Both are in the command palette too. They take the statement that the cursor is in, or the selection, which must hold a single one. [Parameters](Run-Queries#parameters) are asked for, and sent apart from the SQL as for any run.

Each plan opens in its own tab, so you can put two side by side.

## Measuring runs the statement

`INSERT`, `UPDATE` and `DELETE` included. What they write stays, and Rowdeo does not undo it.

- **MySQL is the exception:** it does not do the `INSERT`, `REPLACE`, `UPDATE` or `DELETE` of the statement it measures, and the plan says so. The functions that the statement calls do run, even in a `SELECT`, and what they write stays.
- On a read-write connection, Rowdeo asks first, whatever the statement: it does not try to tell from the text which ones write.
- On a [read-only connection](Security), the server refuses what writes, as always.
- With [auto-commit off](Run-Queries#transactions), the plan has a connection of its own, estimated or measured. It does not see what your open transaction changed, and what a measured statement writes is saved at once.

**Cancel** stops the statement on the server.

## Even an estimate can run something

The statement itself never runs, but some servers run parts of it to make their plan:

- **MariaDB and MySQL** may run its functions and subqueries, and a function can write. On a read-write connection, Rowdeo first asks for the plan over a read-only one. If the server refuses, Rowdeo says so and asks before it tries with write access.
- **ClickHouse** runs some subqueries, which only read, so a plan can take a while.
- **TiDB** may do the same.

## Read the tree

| Column | What it says |
|---|---|
| Share of cost, Share of time | The part of this step alone, without those below it. The heaviest says **Costs the most** or **Takes the most time** |
| Time | What the step took, all its runs together, without the steps below it |
| Rows | What it really gave, each time it ran |
| Estimated rows | What the server expected |
| Runs | How many times it ran, when it is not once |

A step also says when it **never ran**, and when it gave at least 10 times more or fewer rows than estimated. Columns that the server says nothing about are left out.

Click a step to read the rest of what the server says about it. Costs have no unit: they only compare the steps of one plan. When steps run in parallel, times add up what each worker took, or are an average, depending on the database: read the shares as an order of size.

**Answer of…**, at the bottom, is the whole text of the server.

With the keyboard, `↑` and `↓` move from step to step, `→` and `←` open and close one or go down and up a level, and `Home` and `End` go to the ends.

## Databases

| Database | Estimated | Measured |
|---|---|---|
| PostgreSQL | Rows and costs | Yes |
| MySQL | Rows and costs | Yes, for what the statement reads. [Its writes are not done](#measuring-runs-the-statement), and an `UPDATE` or a `DELETE` of a single table gives no steps |
| MariaDB | Rows and costs | Yes |
| DuckDB, data files | Rows, no costs | Yes |
| TiDB | Rows. Tried by hand only: our automatic tests of its plans have not passed yet | Not tried yet, so not offered |
| ClickHouse | Steps and indexes only, for what reads | No |
| SQLite, libSQL, PocketBase, Cloudflare D1 | Steps only, and none for a plain `INSERT` | No |
| The others | Not yet | Not yet |

Without costs, Rowdeo cannot say which step weighs the most, and says so.

A server may refuse to explain some statements, such as `CREATE TABLE`: its message is shown as it is.
