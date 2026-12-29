import * as vscode from "vscode";
import { backUp, restore } from "./backup.ts";
import { AnswerCache } from "./cache.ts";
import { Comparisons } from "./compare.ts";
import { Builder } from "./builder.ts";
import { Combinations } from "./combine.ts";
import { Completion } from "./completion.ts";
import { TableActions } from "./actions.ts";
import { at, isPlaced, keptId, savedPart } from "./account.ts";
import { addressOf, Connections } from "./connections.ts";
import { chooseButtons } from "./gridTools.ts";
import { askGrid } from "./copy.ts";
import { connectionBehind, Definitions, isRoutineText } from "./definitions.ts";
import { openDesign } from "./design.ts";
import { openIndexes } from "./indexes.ts";
import { openAccess } from "./access.ts";
import { openActivity } from "./activity.ts";
import { openMigrations } from "./migrations.ts";
import { openDiagram } from "./diagram.ts";
import { openStructure } from "./structure.ts";
import { Documents } from "./documents.ts";
import { exportQuery, exportTable } from "./export.ts";
import { Formatting } from "./formatting.ts";
import { openConnectionForm, showError } from "./form.ts";
import { Imports } from "./import.ts";
import { History } from "./history.ts";
import { HistoryView, SETTING, type HistoryItem } from "./historyView.ts";
import { driverIcon, connectionBadge } from "./icons.ts";
import { isQuery, openQuery, speak } from "./languages.ts";
import type { Source } from "./launch.ts";
import { Library, type Item } from "./library.ts";
import { Agreements } from "./linked.ts";
import { LibraryView, type LibraryItem } from "./libraryView.ts";
import type { Action, Connection } from "./messages.ts";
import { openLive } from "./live.ts";
import { askPlace, chooseDatabase, databasesOf, isGone } from "./pick.ts";
import { Plans } from "./plan.ts";
import { ResultsView } from "./results.ts";
import { Routines } from "./routines.ts";
import { ByTable } from "./byTable.ts";
import { SavedFilters } from "./filters.ts";
import { SearchView } from "./searchView.ts";
import type { Kept } from "./shelf.ts";
import { Sidecar } from "./sidecar.ts";
import { Sources } from "./sources.ts";
import { TableTabs } from "./table.ts";
import { welcomeView } from "./welcome.ts";
import { Transactions } from "./transactions.ts";
import { ConnectionTree, ICONS, type Element } from "./tree.ts";
import { askFilter, askLayout, goToObject } from "./navigate.ts";
import { Shapes } from "./shaping.ts";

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
  const shapes = new Shapes(context.globalState);
  const tree = new ConnectionTree(extensionUri, started, connections, shapes);
  const tables = new TableTabs(
    extensionUri,
    started,
    connections,
    new SavedFilters(context.globalState),
    new ByTable(context.globalState, "formats"),
  );
  const cache = new AnswerCache(vscode.Uri.joinPath(context.globalStorageUri, "documents").fsPath);
  const documents = new Documents({
    ...{ extensionUri, sidecar: started, connections, cache },
    agreements: new Agreements(context.globalState),
  });
  const stored = (name: string): string =>
    vscode.Uri.joinPath(context.globalStorageUri, name).fsPath;
  const history = new History(stored("history"));
  const ran = new HistoryView(started, connections, history);
  const library = new Library(stored("library"));
  const saved = new LibraryView(started, connections, library);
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

  // Which connection each query file runs on, and in which of its databases.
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

  /** Hides the commands that the database of a file cannot follow. */
  const showPlans = async (connection: Connection | undefined): Promise<void> => {
    const products = connection ? await connections.products() : [];
    const can = products.find(({ id }) => id === connection?.driver)?.capabilities;
    for (const [key, able] of [
      ["noPlan", can?.explain] as const,
      ["noMeasure", can?.measure] as const,
    ]) {
      void vscode.commands.executeCommand("setContext", `rowdeo.${key}`, able === false);
    }
  };

  /** Run as it is, the text of a routine would replace that of somebody else without a word. */
  const whyNotRun = (uri: vscode.Uri): string | undefined => {
    if (routines.isEdit(uri)) {
      return "This text replaces a procedure or a function: choose “Review Changes…”.";
    }
    if (uri.scheme === Routines.scheme) {
      return "This is a review: choose “Replace on the Server…”.";
    }
    return isRoutineText(uri)
      ? "This is the text of the database. To change it, choose “Edit…” in the tree."
      : undefined;
  };

  const showStatus = (): void => {
    transactions.show();
    const document = vscode.window.activeTextEditor?.document;
    const held = document !== undefined && whyNotRun(document.uri) !== undefined;
    void vscode.commands.executeCommand("setContext", "rowdeo.routine", held);
    if (document?.languageId === "sql") {
      showPlans(connectionOf(document.uri)).catch(() => undefined);
    }
    // The title of a review names its connection.
    if (!document || !isQuery(document) || document.uri.scheme === Routines.scheme) {
      status.hide();
      return;
    }
    const connection = connectionOf(document.uri);
    const writable = connection?.readOnly === false;
    const { label, reason } = connection ? connections.mode(connection) : {};
    const mode = writable || reason ? ` (${label ?? ""})` : "";
    if (connection) {
      const saved = connections.get(savedPart(connection.id)) ?? connection;
      const database = connections.databaseOf(connection);
      const place = database === null ? ", no database" : database ? ` / ${database}` : "";
      status.text = `$(${writable ? "unlock" : "server"}) ${saved.name}${place}${mode}`;
    } else {
      status.text = "$(server) Select a connection";
    }
    const use = "Rowdeo: connection and database this file runs on. Click to change them";
    status.tooltip = reason ? `${use}\n\n${reason}` : use;
    status.backgroundColor = writable
      ? new vscode.ThemeColor("statusBarItem.warningBackground")
      : undefined;
    status.color = connection?.colour && new vscode.ThemeColor(`charts.${connection.colour}`);
    status.show();
  };

  const showWelcome = (): void => {
    const empty = connections.list().length === 0;
    void vscode.commands.executeCommand("setContext", "rowdeo.empty", empty);
  };

  const runOn = async (uri: vscode.Uri, connection: Connection): Promise<void> => {
    if (connection.id !== connectionOf(uri)?.id) {
      routines.forget(uri);
    }
    await workspaceState.update(fileKey(uri), keptId(connection));
    const { textDocuments } = vscode.workspace;
    const document = textDocuments.find((open) => open.uri.toString() === uri.toString());
    if (document) {
      await speak(document, await started.language(connection.driver));
    }
    showStatus();
    openFor(connection);
  };

  interface Place extends vscode.QuickPickItem {
    choose?: () => Promise<Connection | undefined>;
  }
  const { Separator } = vscode.QuickPickItemKind;

  /** The databases of the connection of a file. */
  const placesOf = async (current: Connection, saved: Connection): Promise<Place[]> => {
    const own = connections.databaseOf(current);
    return (await databasesOf(started, connections, saved)).map((database) => ({
      label: database,
      description: database === own ? "This file" : "",
      iconPath: new vscode.ThemeIcon(ICONS.database),
      choose: () => Promise.resolve(at(saved, [database])),
    }));
  };

  /** One list for both: the databases of the connection of the file, then the other connections. */
  const selectConnection = async (uri: vscode.Uri): Promise<Connection | undefined> => {
    const list = connections.list();
    if (list.length === 0) {
      openConnectionForm(extensionUri, connections);
      return undefined;
    }
    const title = "Run this file on";
    const others: Place[] = list.map((connection) => ({
      label: connection.name,
      iconPath: driverIcon(extensionUri, connection.driver),
      description: `${connection.readOnly ? "" : "$(unlock) "}${connections.mode(connection).label}`,
      detail: addressOf(connection),
      choose: () => chooseDatabase(started, connections, connection),
    }));
    const current = connectionOf(uri);
    const saved = current && connections.get(savedPart(current.id));
    let items: Place[] | Promise<Place[]> = others;
    if (current && saved && (await connections.databases(saved))) {
      const under = (places: Place[]): Place[] => [
        { label: `Databases of ${saved.name}`, kind: Separator },
        ...places,
        { label: "Connections", kind: Separator },
        ...others,
      ];
      const failed = (error: unknown): Place[] => {
        showError(error);
        return others;
      };
      // Its server may not answer, and the user may be here to leave it: connecting is a choice.
      const later: Place = {
        label: "Choose a Database…",
        iconPath: new vscode.ThemeIcon(ICONS.database),
        choose: async () => {
          const places = placesOf(current, saved);
          const options = { title, placeHolder: "Choose a database" };
          return (await vscode.window.showQuickPick(places, options))?.choose?.();
        },
      };
      items = connections.isConnected(saved.id)
        ? placesOf(current, saved).then(under, failed)
        : under([later]);
    }
    const placeHolder =
      items === others ? "Choose a connection" : "Choose a database, or another connection";
    const picked = await vscode.window.showQuickPick(items, { title, placeHolder });
    const connection = await picked?.choose?.();
    if (connection) {
      await runOn(uri, connection);
    }
    return connection;
  };

  /** Where a file runs now. What the user answers is kept for the file. */
  const placeOf = async (uri: vscode.Uri): Promise<Connection | undefined> => {
    const connection = connectionOf(uri) ?? (await selectConnection(uri));
    const place = connection && (await askPlace(started, connections, connection));
    if (place && place.id !== connection.id) {
      await runOn(uri, place);
    }
    return place;
  };

  /** After a run failed: the database may have been dropped or renamed meanwhile. */
  const tellGone = async (connection: Connection): Promise<void> => {
    if (await isGone(started, connections, connection)) {
      const choose = "Choose Another";
      const message = `The database “${connection.database ?? ""}” is not there any more.`;
      const answer = await vscode.window.showWarningMessage(message, choose);
      if (answer === choose) {
        await vscode.commands.executeCommand("rowdeo.selectConnection");
      }
    }
  };

  /** The selection of the query file, or all of it, and where it runs. `keep`: only to save it. */
  const queryToRun = async (keep = false): Promise<[Connection, Source] | undefined> => {
    const editor = vscode.window.activeTextEditor;
    if (!editor) {
      return undefined;
    }
    const { document, selection } = editor;
    const held = keep ? undefined : whyNotRun(document.uri);
    if (held !== undefined) {
      throw new Error(held);
    }
    const part = selection.isEmpty ? undefined : selection;
    const sql = document.getText(part);
    const connection = keep
      ? (connectionOf(document.uri) ?? (await selectConnection(document.uri)))
      : await placeOf(document.uri);
    return (
      connection && [connection, { sql, uri: document.uri, linesBefore: part?.start.line ?? 0 }]
    );
  };

  /** Without a connection, the first run asks for one. */
  const newQuery = async (connection?: Connection, content = ""): Promise<vscode.TextDocument> => {
    const language = connection ? await started.language(connection.driver) : "sql";
    const document = await openQuery(language, content);
    await workspaceState.update(fileKey(document.uri), connection && keptId(connection));
    await vscode.window.showTextDocument(document);
    showStatus();
    if (connection) {
      openFor(connection);
    }
    return document;
  };

  const routines = new Routines({
    ...{ sidecar: started, connections, storage: workspaceState },
    newQuery,
    changed: () => {
      tree.refresh();
    },
  });

  /** What the history and the library opened, by id. */
  const opened = new Map<string, vscode.TextDocument>();

  /** The same text opens once. */
  const openKept = async (id: string, connection: string, sql: string): Promise<vscode.Uri> => {
    const known = opened.get(id);
    if (known && !known.isClosed && known.getText().replaceAll("\r\n", "\n") === sql) {
      await vscode.window.showTextDocument(known);
      return known.uri;
    }
    const document = await newQuery(connections.get(connection), sql);
    opened.set(id, document);
    return document.uri;
  };

  /** As from the editor: what asks before a run still asks. */
  const runKept = async (id: string, connection: string, sql: string): Promise<void> => {
    const uri = await openKept(id, connection, sql);
    const on = await placeOf(uri);
    if (on) {
      await results.run(on, { sql, uri, linesBefore: 0 });
    }
  };

  /** The one that a file was opened from, as it is now. */
  const openedFrom = async (uri: vscode.Uri): Promise<Kept<Item> | undefined> =>
    (await library.list()).find(({ id }) => opened.get(id)?.uri.toString() === uri.toString());

  const services = { extensionUri, sidecar: started, connections };
  const sources = new Sources(services, connectionOf);
  const comparisons = new Comparisons(services, sources, async (connection, sql) => {
    await newQuery(connection, sql);
  });
  const results = new ResultsView(
    extensionUri,
    started,
    connections,
    transactions,
    (connection, sql) => comparisons.start({ connection, sql, name: "Query result" }),
    (connection, sql) => {
      const over = ran.started(connection, sql);
      return (ended) => {
        over(ended);
        if (ended.end === "failed" && isPlaced(connection)) {
          tellGone(connection).catch(showError);
        }
      };
    },
  );

  const plans = new Plans(services, transactions);
  const explain = async (measure: boolean): Promise<void> => {
    const editor = vscode.window.activeTextEditor;
    // Read before a question takes the focus.
    const line = editor?.selection.isEmpty ? editor.selection.active.line + 1 : undefined;
    const query = await queryToRun();
    if (query) {
      await plans.start(...query, line, measure);
    }
  };

  const combinations = new Combinations(services, sources, (queryId, name) =>
    results.take(queryId, name),
  );

  const builder = new Builder(services, {
    run: (connection, sql) => results.run(connection, { sql, linesBefore: 0 }),
    edit: newQuery,
  });

  const actions = new TableActions(started, connections, () => {
    tree.refresh();
  });

  const design = (element: Element | undefined, create: boolean): Promise<void> | undefined => {
    if (element?.type !== "node" && element?.type !== "connection") {
      return undefined;
    }
    const { connection } = element;
    const path = element.type === "node" ? element.path : [];
    return openDesign(
      { extensionUri, sidecar: started, connections },
      { connection, path, create },
      {
        openTable: (path) => {
          tables.show(connection, path, ICONS.table);
        },
        changed: () => {
          tree.refresh();
        },
      },
    );
  };

  const checkIndexes = (element: Element | undefined): Promise<void> | undefined => {
    if (element?.type !== "node" && element?.type !== "connection") {
      return undefined;
    }
    const { connection } = element;
    const path = element.type === "node" ? element.path : [];
    const all = { extensionUri, sidecar: started, connections };
    return openIndexes(all, { connection, path }, (path, start, changed) =>
      openDesign(
        all,
        { connection, path, create: false, start },
        {
          openTable: (path) => {
            tables.show(connection, path, ICONS.table);
          },
          changed,
        },
      ),
    );
  };

  const showMigrations = (element: Element | undefined): undefined => {
    if (element?.type === "node" || element?.type === "connection") {
      const { connection } = element;
      const path = element.type === "node" ? element.path : [];
      const all = { extensionUri, sidecar: started, connections };
      openMigrations(all, workspaceState, { connection, path });
    }
  };

  const showActivity = (element: Element | undefined): Promise<void> | undefined =>
    element?.type === "connection"
      ? openActivity({ extensionUri, sidecar: started, connections }, element.connection)
      : undefined;

  const showAccess = (element: Element | undefined): Promise<void> | undefined =>
    element?.type === "connection"
      ? openAccess({ extensionUri, sidecar: started, connections }, element.connection)
      : undefined;

  const compareStructure = (element?: Element): Promise<void> | undefined => {
    if (element?.type !== "node" && element?.type !== "connection") {
      return undefined;
    }
    const { connection } = element;
    const path = element.type === "node" ? element.path : [];
    return openStructure(
      services,
      { connection, path },
      {
        review: (connection, place, changed) =>
          openDesign(
            services,
            { connection, ...place },
            {
              openTable: (path) => {
                tables.show(connection, path, ICONS.table);
              },
              changed: () => {
                tree.refresh();
                changed();
              },
            },
          ),
        openSql: async (connection, sql) => {
          await newQuery(connection, sql);
        },
      },
    );
  };

  const diagram = (element?: Element): Promise<void> | undefined => {
    if (element?.type !== "node" && element?.type !== "connection") {
      return undefined;
    }
    const { connection } = element;
    const path = element.type === "node" ? element.path : [];
    return openDiagram(
      { extensionUri, sidecar: started, connections },
      connection,
      path,
      (path) => {
        tables.show(connection, path, ICONS.table);
      },
    );
  };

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
      {
        modal: true,
        detail:
          "Its saved password, its history and its favorite tables are deleted too. The database is not touched.",
      },
      "Delete",
    );
    if (answer === "Delete") {
      await connections.remove(connection.id);
      // It stays when an open transaction holds it.
      if (!connections.get(connection.id)) {
        await history.forget(connection.id);
        await library.forget(connection.id);
      }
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

  const onTable = (name: string, type: Action["type"]): vscode.Disposable =>
    command(name, (element?: Element) =>
      element?.type === "node" ? actions.start(type, element) : undefined,
    );

  const onRun = (
    name: string,
    action: (run: (HistoryItem & { type: "run" })["run"]) => Promise<unknown> | undefined,
  ): vscode.Disposable =>
    command(name, (item?: HistoryItem) => (item?.type === "run" ? action(item.run) : undefined));
  const onSaved = (
    name: string,
    action: (item: Kept<Item>) => Promise<unknown> | undefined,
  ): vscode.Disposable =>
    command(name, (item?: LibraryItem) => (item?.type === "item" ? action(item.item) : undefined));

  subscriptions.push(
    log,
    status,
    searches,
    ran,
    saved,
    vscode.window.createTreeView("rowdeo.connections", { treeDataProvider: tree }),
    vscode.window.registerWebviewViewProvider(ResultsView.id, results, {
      webviewOptions: { retainContextWhenHidden: true },
    }),
    vscode.window.registerFileDecorationProvider(connectionBadge),
    vscode.window.registerCustomEditorProvider(Documents.id, documents),
    vscode.languages.registerCompletionItemProvider("sql", completion, ...Completion.triggers),
    vscode.languages.registerCompletionItemProvider(
      "rowdeo-mongodb",
      completion,
      ...Completion.mongodbTriggers,
    ),
    definitions,
    vscode.languages.registerDefinitionProvider(["sql", "rowdeo-mongodb"], definitions),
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
    routines,
    vscode.workspace.registerTextDocumentContentProvider(Routines.scheme, routines),
    command("openRoutine", (element?: Element) =>
      element?.type === "node"
        ? definitions.show(element.connection, element.path, element.node.kind)
        : undefined,
    ),
    command("editRoutine", async (element?: Element) => {
      await routines.edit(element);
      showStatus();
    }),
    command("callRoutine", (element?: Element) => routines.call(element)),
    command("reviewRoutine", async () => {
      const document = vscode.window.activeTextEditor?.document;
      return document && routines.review(document);
    }),
    command("replaceRoutine", (uri?: vscode.Uri) => routines.replace(uri)),
    command("runQuery", async () => {
      const document = vscode.window.activeTextEditor?.document;
      if (document && routines.isEdit(document.uri)) {
        return routines.review(document);
      }
      const query = await queryToRun();
      return query && results.run(...query);
    }),
    command("explainQuery", () => explain(false)),
    command("measureQuery", () => explain(true)),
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
    command("buildQuery", (element?: Element) => {
      if (element?.type === "node") {
        return builder.start(element.connection, element.path);
      }
      return builder.start(element?.type === "connection" ? element.connection : undefined);
    }),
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
    command("clearHistory", () => ran.clear()),
    command("historySetting", async () =>
      vscode.commands.executeCommand("workbench.action.openSettings", `rowdeo.${SETTING}`),
    ),
    onRun("openRun", ({ id, connection, text }) => openKept(id, connection, text)),
    onRun("runAgain", ({ id, connection, text, whole }) =>
      whole ? runKept(id, connection, text) : undefined,
    ),
    onRun("deleteRun", ({ id }) => ran.remove(id)),
    onRun("saveRun", ({ connection, text }) => {
      const product = connections.get(connection)?.driver;
      if (product === undefined) {
        throw new Error(
          "The connection of this query is not in this window. Open the query, select a connection, then save it from the editor.",
        );
      }
      return saved.saveQuery(connection, product, text);
    }),
    command("saveQuery", async () => {
      const query = await queryToRun(true);
      if (query) {
        const [connection, { sql, uri }] = query;
        await saved.saveQuery(keptId(connection), connection.driver, sql, await openedFrom(uri));
      }
    }),
    command("saveDraft", async () => {
      const query = await queryToRun(true);
      if (query) {
        await saved.saveDraft(query[0], query[1].sql, await openedFrom(query[1].uri));
      }
    }),
    command("addFavorite", (element?: Element) =>
      element?.type === "node"
        ? saved.addTable(element.connection, element.path, element.node.kind)
        : undefined,
    ),
    onSaved("openSaved", (item) =>
      item.type === "table" ? undefined : openKept(item.id, item.connection, item.sql),
    ),
    onSaved("runSaved", (item) =>
      item.type === "table" ? undefined : runKept(item.id, item.connection, item.sql),
    ),
    onSaved("renameSaved", (item) => saved.rename(item)),
    onSaved("deleteSaved", (item) => saved.remove(item)),
    onSaved("removeFavorite", (item) => saved.remove(item)),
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
    ...(["setNull", "duplicateRow", "deleteRow", "filterByValue"] as const).map((name) =>
      command(name, () => {
        askGrid(name);
        return undefined;
      }),
    ),
    // The same button does both.
    command("restoreRow", () => {
      askGrid("deleteRow");
      return undefined;
    }),
    command("paste", async () =>
      vscode.commands.executeCommand("editor.action.clipboardPasteAction"),
    ),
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
    // VS Code gives the selected element to the buttons at the top of a view. These look everywhere.
    command("searchDatabase", () => searches.open()),
    command("searchDatabaseIn", (element?: Element) => {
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
    command("generateScript", async (element?: Element) => {
      const sql = element?.type === "node" ? await actions.script(element) : undefined;
      return element?.type === "node" && sql !== undefined
        ? newQuery(await connections.at(element.connection, element.path), sql)
        : undefined;
    }),
    command("showDiagram", diagram),
    command("newTable", (element?: Element) => design(element, true)),
    command("editTable", (element?: Element) => design(element, false)),
    command("checkIndexes", checkIndexes),
    command("showMigrations", showMigrations),
    command("showActivity", showActivity),
    command("showAccess", showAccess),
    command("compareStructure", compareStructure),
    onTable("renameTable", "rename"),
    onTable("emptyTable", "empty"),
    onTable("dropTable", "drop"),
    // VS Code gives the selected element to a button at the top: this one looks everywhere.
    command("goToObject", () => goToObject(services)),
    command("goToObjectIn", (element?: Element) =>
      element?.type === "node" || element?.type === "connection"
        ? goToObject(services, element)
        : undefined,
    ),
    onConnection("treeLayout", async (connection) => {
      if (await askLayout(shapes, connection)) {
        tree.refresh();
      }
    }),
    onConnection("filterTree", async (connection) => {
      if (await askFilter(shapes, connection)) {
        tree.refresh();
      }
    }),
    onConnection("clearTreeFilter", async (connection) => {
      await shapes.set(connection.id, { filter: "" });
      tree.refresh();
    }),
    command("refresh", () => {
      tree.refresh();
      return undefined;
    }),
    command("refreshIn", (element?: Element) => {
      tree.refresh(element);
      return undefined;
    }),
    onConnection("editConnection", (connection) => {
      openConnectionForm(extensionUri, connections, connection);
      return undefined;
    }),
    command("newQuery", async (element?: Element) => {
      if (element?.type === "node") {
        return newQuery(await connections.at(element.connection, element.path));
      }
      if (element?.type !== "connection") {
        return newQuery();
      }
      const connection = await chooseDatabase(started, connections, element.connection);
      return connection && newQuery(connection);
    }),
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
