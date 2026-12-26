# Development

## Run it

You need Rust 1.89, Node 24, Docker and VS Code. The [README](https://github.com/Sn0wAlice/Rowdeo#develop) has the commands to start the test databases, build and run the checks. Then press `F5`: the debug window already has connections to the test databases.

## How it fits together

```mermaid
flowchart LR
  webviews["Webviews<br>form, table, results"] <--> host["Extension<br>TypeScript"]
  host <-->|"JSON-RPC on stdio"| sidecar["Sidecar<br>Rust"]
  sidecar --> drivers["Drivers<br>one crate per protocol"]
  drivers --> databases[("Your databases")]
```

| Folder | Role |
| --- | --- |
| `extension/` | The interface, and only that: no SQL and no database logic. |
| `crates/rowdeo-core` | What all drivers share: traits, errors, splitting of statements. |
| `crates/rowdeo-<driver>` | One crate per protocol, for one or more databases. |
| `crates/rowdeo-testkit` | What every database must pass, on a real server. |
| `crates/rowdeo-sidecar` | The process the extension starts. |
| `testdata/<driver>` | The servers, data and connections used by the tests and the debug window. |

Three choices explain most of the code:

- **The grid asks for each batch,** so the sidecar never holds a whole result, whatever its size.
- **Values travel as text or null.** A JSON number would lose digits.
- **Drivers say what their databases can do,** and the form and the tree follow. Nothing is simulated.

## Add a database

[`docs/drivers.md`](https://github.com/Sn0wAlice/Rowdeo/blob/main/docs/drivers.md) is the guide: what to write, the rules, and when it is done.

## Change this wiki

The pages live in [`wiki/`](https://github.com/Sn0wAlice/Rowdeo/tree/main/wiki) and are copied here when they reach `main`. A change in behaviour and its page belong in the same commit.

Link to a page by its name without `.md`, as in `[Security](Security)`, and add new pages to `_Sidebar.md`. Then check the links:

```bash
node scripts/check-wiki.mjs
```
