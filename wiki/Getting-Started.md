# Getting started

## Install

Rowdeo needs VS Code 1.116 or later. Search for **Rowdeo** in the Extensions view, or open its page:

- [VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=Sn0walice.rowdeo), for VS Code.
- [Open VSX](https://open-vsx.org/extension/Sn0walice/rowdeo), for editors that use it, such as VSCodium.

There is a package for Windows and Linux, on x64 and arm64, and for Macs with Apple silicon. Linux needs glibc 2.35 or newer, such as Ubuntu 22.04. Alpine is not supported yet.

### Build it yourself

On an Intel Mac or an older Linux, build it for your own machine. You need Rust 1.89 and Node 24.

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

1. Open a `.sql` file, or choose **New Query** on a connection, a database or a table.
2. Press `Cmd+Alt+Enter` on macOS, `Ctrl+Alt+Enter` elsewhere.
3. The first time, Rowdeo asks which connection the file runs on, and in which database when the server has none by default. The status bar shows both, and a click there [changes them](Run-Queries#which-connection-and-database).

The rows appear in the **Rowdeo Results** panel. [Run queries](Run-Queries) has the rest.
