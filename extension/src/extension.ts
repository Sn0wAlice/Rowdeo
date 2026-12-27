import * as vscode from "vscode";
import { backUp, restore } from "./backup.ts";
import { AnswerCache } from "./cache.ts";
import { Comparisons } from "./compare.ts";
import { Combinations } from "./combine.ts";
import { Completion } from "./completion.ts";
import { addressOf, Connections } from "./connections.ts";
import { chooseButtons } from "./gridTools.ts";
import { askGrid } from "./copy.ts";
import { connectionBehind, Definitions } from "./definitions.ts";
import { Documents } from "./documents.ts";
import { exportQuery, exportTable } from "./export.ts";
import { Formatting } from "./formatting.ts";
import { openConnectionForm, showError } from "./form.ts";
import { Imports } from "./import.ts";
import { driverIcon, writableBadge } from "./icons.ts";
import type { Source } from "./launch.ts";
import type { Connection } from "./messages.ts";
import { openLive } from "./live.ts";
import { ResultsView } from "./results.ts";
import { ByTable } from "./byTable.ts";
import { SavedFilters } from "./filters.ts";
import { SearchView } from "./searchView.ts";
import { Sidecar } from "./sidecar.ts";
import { Sources } from "./sources.ts";
import { TableTabs } from "./table.ts";
import { welcomeView } from "./welcome.ts";
import { Transactions } from "./transactions.ts";
import { ConnectionTree, ICONS, type Element } from "./tree.ts";

/** True in `npm run build:dev` only; the code it guards is left out of the published bundle. */
declare const DEV: boolean;

let sidecar: Sidecar | undefined;

export async function activate(context: vscode.ExtensionContext): Promise<void> {
  const { extensionUri, subscriptions, workspaceState } = context;
  const log = vscode.window.createOutputChannel("Rowdeo", { log: true });
  const binary = process.platform === "win32" ? "rowdeo-sidecar.exe" : "rowdeo-sidecar";
  const started = new Sidecar({
    path: vscode.Uri.joinPath(extensionUri, ...(DEV ? ["..", "target", "debug"] : ["bin"]), binary)
      .fsPath,
    log: (text) => {
      log.warn(text.trimEnd());
    },
    onCrash: () => {
      log.error("The database process stopped unexpectedly");
      transactions.crashed();
      connections.forgetSessions();
      void vscode.window.showWarningMessage(
        "Rowdeo's database process stopped. It restarts with your next action.",
      );
    },
  });
  sidecar = started;
  const connections = new Connections(started, context.globalState, context.secrets);
  if (DEV) {
    await saveTestConnections(connections, vscode.Uri.joinPath(extensionUri, "..", "testdata"));
  }
  const tree = new ConnectionTree(extensionUri, started, connections);
  const tables = new TableTabs(
    extensionUri,
    started,
    connections,
    new SavedFilters(context.globalState),
    new ByTable(context.globalState, "formats"),
  );
  const cache = new AnswerCache(vscode.Uri.joinPath(context.globalStorageUri, "documents").fsPath);
  const documents = new Documents({ extensionUri, sidecar: started, connections, cache });
  const searches = new SearchView(extensionUri, started, connections);
  const imports = new Imports(
    extensionUri,
    started,
    connections,
    (connection, path) => {
      tables.show(connection, path, ICONS.table);
    },
    () => {
      tree.refresh();
    },
  );
  const status = vscode.window.createStatusBarItem(
    "rowdeo.connection",
    vscode.StatusBarAlignment.Right,
    100,
  );
  status.name = "Rowdeo Connection";
  status.command = "rowdeo.selectConnection";

  // Which connection each SQL file runs on.
  const fileKey = (uri: vscode.Uri): string => `connection:${uri.toString()}`;
  const connectionOf = (uri: vscode.Uri): Connection | undefined =>
    connections.get(connectionBehind(uri) ?? workspaceState.get(fileKey(uri), ""));

  const transactions = new Transactions(started, connections, context, () => {
    const document = vscode.window.activeTextEditor?.document;
    return document?.languageId === "sql" ? connectionOf(document.uri) : undefined;
  });

  const completion = new Completion(started, connections, connectionOf);
  const definitions = new Definitions(started, connections, completion, connectionOf);
  const formatting = new Formatting(started, connectionOf);

  /** The user chose it for a file: suggestions need it open. Running the file tells the errors. */
  const openFor = (connection: Connection): void => {
    connections.session(connection.id).catch(() => undefined);
  };

  const showStatus = (): void => {
    transactions.show();
    const document = vscode.window.activeTextEditor?.document;
    if (document?.languageId !== "sql") {
      status.hide();
      return;
    }
    const connection = connectionOf(document.uri);
    const writable = connection?.readOnly === false;
    const { label, reason } = connection ? connections.mode(connection) : {};
    const mode = writable || reason ? ` (${label ?? ""})` : "";
    status.text = connection
      ? `$(${writable ? "unlock" : "server"}) ${connection.name}${mode}`
      : "$(server) Select a connection";
    const use = "Rowdeo: connection this file runs on";
    status.tooltip = reason ? `${use}\n\n${reason}` : use;
    status.backgroundColor = writable
      ? new vscode.ThemeColor("statusBarItem.warningBackground")
      : undefined;
    status.show();
  };

  const showWelcome = (): void => {
    const empty = connections.list().length === 0;
    void vscode.commands.executeCommand("setContext", "rowdeo.empty", empty);
  };

  const selectConnection = async (uri: vscode.Uri): Promise<Connection | undefined> => {
    const list = connections.list();
    if (list.length === 0) {
      openConnectionForm(extensionUri, connections);
      return undefined;
    }
    const picked = await vscode.window.showQuickPick(
      list.map((connection) => ({
        label: connection.name,
        iconPath: driverIcon(extensionUri, connection.driver),
        description: `${connection.readOnly ? "" : "$(unlock) "}${connections.mode(connection).label}`,
        detail: addressOf(connection),
        connection,
      })),
      { title: "Run this file on", placeHolder: "Choose a connection" },
    );
    if (picked) {
      await workspaceState.update(fileKey(uri), picked.connection.id);
      showStatus();
      openFor(picked.connection);
    }
    return picked?.connection;
  };

  /** The selection of the SQL file, or all of it, and where it runs. */
  const queryToRun = async (): Promise<[Connection, Source] | undefined> => {
    const editor = vscode.window.activeTextEditor;
    if (!editor) {
      return undefined;
    }
    const { document, selection } = editor;
    const part = selection.isEmpty ? undefined : selection;
    const sql = document.getText(part);
    const connection = connectionOf(document.uri) ?? (await selectConnection(document.uri));
    return (
      connection && [connection, { sql, uri: document.uri, linesBefore: part?.start.line ?? 0 }]
    );
  };

  /** Without a connection, the first run asks for one. */
  const newQuery = async (connection?: Connection, content = ""): Promise<void> => {
    const document = await vscode.workspace.openTextDocument({ language: "sql", content });
    await workspaceState.update(fileKey(document.uri), connection?.id);
    await vscode.window.showTextDocument(document);
    showStatus();
    if (connection) {
      openFor(connection);
    }
  };

  const services = { extensionUri, sidecar: started, connections };
  const sources = new Sources(services, connectionOf);
  const comparisons = new Comparisons(services, sources, newQuery);
  const results = new ResultsView(
    extensionUri,
    started,
    connections,
    transactions,
    (connection, sql) => comparisons.start({ connection, sql, name: "Query result" }),
  );

  const combinations = new Combinations(services, sources, (queryId, name) =>
    results.take(queryId, name),
  );

  const testConnection = async (connection: Connection): Promise<void> => {
    const { serverVersion, gap } = await vscode.window.withProgress(
      { location: vscode.ProgressLocation.Notification, title: `Testing ${connection.name}…` },
      () => connections.test(connection, "", connection.id),
    );
    void vscode.window.showInformationMessage(
      `${connection.name}: connected to ${serverVersion}${gap ? `, ${gap.label}. ${gap.reason}` : ""}`,
    );
  };

  const deleteConnection = async (connection: Connection): Promise<void> => {
    const answer = await vscode.window.showWarningMessage(
      `Delete the connection "${connection.name}"?`,
      { modal: true, detail: "Its saved password is deleted too. The database is not touched." },
      "Delete",
    );
    if (answer === "Delete") {
      await connections.remove(connection.id);
    }
  };

  const command = <T extends unknown[]>(
    name: string,
    action: (...args: T) => Promise<unknown> | undefined,
  ): vscode.Disposable =>
    vscode.commands.registerCommand(`rowdeo.${name}`, async (...args: T) => {
      try {
        await action(...args);
      } catch (error) {
        showError(error);
      }
    });
  const onConnection = (
    name: string,
    action: (connection: Connection) => Promise<void> | undefined,
  ): vscode.Disposable =>
    command(name, (element?: Element) =>
      element?.type === "connection" ? action(element.connection) : undefined,
    );

  subscriptions.push(
    log,
    status,
    searches,
    vscode.window.createTreeView("rowdeo.connections", { treeDataProvider: tree }),
    vscode.window.registerWebviewViewProvider(ResultsView.id, results, {
      webviewOptions: { retainContextWhenHidden: true },
    }),
    vscode.window.registerFileDecorationProvider(writableBadge),
    vscode.window.registerCustomEditorProvider(Documents.id, documents),
    vscode.languages.registerCompletionItemProvider("sql", completion, ...Completion.triggers),
    definitions,
    vscode.languages.registerDefinitionProvider("sql", definitions),
    vscode.workspace.registerTextDocumentContentProvider(Definitions.scheme, definitions),
    vscode.languages.registerDocumentFormattingEditProvider("sql", formatting),
    vscode.languages.registerDocumentRangeFormattingEditProvider("sql", formatting),
    tree.onDidChangeTreeData(() => {
      completion.forget();
    }),
    vscode.window.onDidChangeActiveTextEditor(showStatus),
    vscode.workspace.onDidOpenTextDocument(showStatus),
    connections.onDidChange(showStatus),
    vscode.window.registerWebviewViewProvider("rowdeo.welcome", welcomeView(extensionUri)),
    connections.onDidChange(showWelcome),
    command("runQuery", async () => {
      const query = await queryToRun();
      return query && results.run(...query);
    }),
    command("exportQuery", async () => {
      const query = await queryToRun();
      return query && exportQuery(started, connections, transactions, ...query);
    }),
    command("exportTable", (element?: Element) =>
      element?.type === "node"
        ? exportTable(started, connections, element.connection, element.path)
        : undefined,
    ),
    command("compareTable", (element?: Element) =>
      element?.type === "node"
        ? comparisons.start({
            connection: element.connection,
            path: element.path,
            kind: element.node.kind,
          })
        : undefined,
    ),
    command("compareQuery", async () => {
      const query = await queryToRun();
      return (
        query &&
        comparisons.start({
          connection: query[0],
          sql: query[1].sql,
          name: query[1].uri.path.split("/").at(-1) ?? "Query",
        })
      );
    }),
    command("combine", (element?: Element) =>
      combinations.start(
        element?.type === "node"
          ? { connection: element.connection, path: element.path, kind: element.node.kind }
          : undefined,
      ),
    ),
    command("combineQuery", async () => {
      const query = await queryToRun();
      return (
        query &&
        combinations.start({
          connection: query[0],
          sql: query[1].sql,
          name: query[1].uri.path.split("/").at(-1) ?? "Query",
        })
      );
    }),
    command("importRows", (element?: Element) =>
      element?.type === "node"
        ? imports.start({ connection: element.connection, path: element.path, create: false })
        : undefined,
    ),
    command("importTable", (element?: Element) => {
      if (element?.type !== "node" && element?.type !== "connection") {
        return undefined;
      }
      const path = element.type === "node" ? element.path : [];
      return imports.start({ connection: element.connection, path, create: true });
    }),
    command("selectConnection", async () => {
      const uri = vscode.window.activeTextEditor?.document.uri;
      return uri && selectConnection(uri);
    }),
    command("previewDocument", async (uri?: vscode.Uri) => {
      const file = uri ?? vscode.window.activeTextEditor?.document.uri;
      const { Beside } = vscode.ViewColumn;
      return file && vscode.commands.executeCommand("vscode.openWith", file, Documents.id, Beside);
    }),
    command("documentText", async (uri?: vscode.Uri) => {
      const input = vscode.window.tabGroups.activeTabGroup.activeTab?.input;
      const file = uri ?? (input instanceof vscode.TabInputCustom ? input.uri : undefined);
      return file && vscode.window.showTextDocument(file, { viewColumn: vscode.ViewColumn.Beside });
    }),
    command("clearDocuments", () => documents.clear()),
    command("cancelQuery", () => results.askCancel()),
    command("commit", () => transactions.endShown(true)),
    command("rollback", () => transactions.endShown(false)),
    command("toggleAutoCommit", async () => {
      const uri = vscode.window.activeTextEditor?.document.uri;
      const connection = uri && (connectionOf(uri) ?? (await selectConnection(uri)));
      return connection && transactions.toggle(connection);
    }),
    command("copyAs", () => {
      askGrid("copyAs");
      return undefined;
    }),
    command("goToColumn", () => {
      askGrid("askColumn");
      return undefined;
    }),
    command("chooseButtons", chooseButtons),
    command("copy", async () =>
      vscode.commands.executeCommand("editor.action.clipboardCopyAction"),
    ),
    command("addConnection", () => {
      openConnectionForm(extensionUri, connections);
      return undefined;
    }),
    command(
      "openTable",
      (connection: Connection, path: string[], icon: string, filter: string | null = null) => {
        tables.show(connection, path, icon, "rows", filter, true);
        return undefined;
      },
    ),
    command("searchDatabase", (element?: Element) => {
      if (element?.type === "connection") {
        return searches.open({ connection: element.connection, path: [] });
      }
      return searches.open(element?.type === "node" ? element : undefined);
    }),
    command("stopSearch", () => {
      searches.stop();
      return undefined;
    }),
    command("clearSearch", () => {
      searches.clear();
      return undefined;
    }),
    command("explore", (element?: Element) => {
      if (element?.type === "node") {
        tables.show(element.connection, element.path, ICONS[element.node.kind], "explore");
      }
      return undefined;
    }),
    command("listen", (element?: Element) => {
      if (element?.type === "node") {
        openLive({ extensionUri, sidecar: started, connections }, element.connection, element.path);
      }
      return undefined;
    }),
    command("refresh", (element?: Element) => {
      tree.refresh(element);
      return undefined;
    }),
    onConnection("editConnection", (connection) => {
      openConnectionForm(extensionUri, connections, connection);
      return undefined;
    }),
    command("newQuery", (element?: Element) =>
      newQuery(element?.type === "connection" ? element.connection : undefined),
    ),
    command("backUp", (element?: Element) => {
      if (element?.type === "connection" || element?.type === "node") {
        backUp(services, element.connection, element.type === "node" ? element.path[0] : undefined);
      }
      return undefined;
    }),
    command("restore", (element?: Element) =>
      restore(services, element?.type === "connection" ? element.connection : undefined),
    ),
    onConnection("testConnection", testConnection),
    onConnection("deleteConnection", deleteConnection),
    onConnection("disconnect", (connection) => connections.disconnect(connection.id)),
  );
  showStatus();
  showWelcome();
}

export async function deactivate(): Promise<void> {
  await sidecar?.stop();
}

type TestConnection = Pick<Connection, "name" | "driver"> & Partial<Omit<Connection, "id">>;

/** The databases of testdata, which each driver describes in a file of its own. */
async function saveTestConnections(connections: Connections, testdata: vscode.Uri): Promise<void> {
  const known = new Set(connections.list().map(({ driver }) => driver));
  const products = await connections.products();
  for (const [folder] of await vscode.workspace.fs.readDirectory(testdata)) {
    const file = vscode.Uri.joinPath(testdata, folder, "connections.json");
    const text = await vscode.workspace.fs.readFile(file).then(String, () => "[]");
    for (const { name, ...server } of JSON.parse(text) as TestConnection[]) {
      if (known.has(server.driver)) {
        continue;
      }
      if (server.file !== undefined) {
        server.file = vscode.Uri.joinPath(testdata, folder, server.file).fsPath;
      }
      const where = server.file === undefined ? { host: "127.0.0.1", user: "rowdeo" } : {};
      const common = { host: "", port: 0, user: "", tls: "disable" as const, ...where, ...server };
      const password = server.file === undefined ? "rowdeo_dev" : "";
      if (products.find(({ id }) => id === server.driver)?.readOnly) {
        await connections.save({ ...common, name: `Test ${name}`, readOnly: true }, password);
      }
      const writable = `Test ${name} (writable)`;
      await connections.save({ ...common, name: writable, readOnly: false }, password);
    }
  }
}
