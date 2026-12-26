# Getting started

## Install

Rowdeo needs VS Code 1.116 or later. It is not on the Marketplace yet, so you build it for your own machine. You need Rust 1.89 and Node 24.

```bash
git clone https://github.com/Sn0wAlice/Rowdeo.git
cd Rowdeo/extension
npm ci
npm run package
code --install-extension rowdeo-*.vsix
```

The package only works on the kind of machine that built it, because it holds a native program.

## Connect

1. Open the Rowdeo view in the activity bar and choose **Add Connection**.
2. Pick the database type and fill in the form. [Connections](Connections) explains each field.
3. Choose **Test Connection**. Rowdeo answers with the version of the server.
4. Choose **Save**.

For a database on your own machine, set **Encryption** to **None**: local servers rarely have a certificate.

## Look at a table

Open the connection in the tree, then a database, and click a table. Its rows open in a tab, where you can [filter, sort and search](Browse-Tables).

## Run a query

1. Open a `.sql` file, or choose **New Query** on the connection.
2. Press `Cmd+Alt+Enter` on macOS, `Ctrl+Alt+Enter` elsewhere.
3. The first time, Rowdeo asks which connection the file runs on. The status bar shows it, and a click there changes it.

The rows appear in the **Rowdeo Results** panel. [Run queries](Run-Queries) has the rest.
