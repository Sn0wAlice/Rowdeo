import * as vscode from "vscode";
import { agreeToRead } from "./billed.ts";
import type { Connections } from "./connections.ts";
import { driverIcon } from "./icons.ts";
import type { Connection } from "./messages.ts";
import {
  find,
  ROWS,
  search,
  SECONDS,
  summary,
  type Cell,
  type Found,
  type Left,
  type Progress,
  type Table,
  type Wanted,
} from "./search.ts";
import type { Sidecar } from "./sidecar.ts";
import { ICONS } from "./tree.ts";

type Item =
  | { type: "found"; found: Found }
  | { type: "column"; found: Found; name: string }
  | { type: "cell"; found: Found; cell: Cell }
  | { type: "lefts" }
  | { type: "left"; left: Left };

interface Scope {
  connection: Connection;
  path: string[];
}

const REFRESH_MS = 200;
const { None, Collapsed, Expanded } = vscode.TreeItemCollapsibleState;

const setContext = (key: string, value: boolean): void =>
  void vscode.commands.executeCommand("setContext", key, value);

/** The view with what the last search found. It is hidden until the first one. */
export class SearchView implements vscode.TreeDataProvider<Item>, vscode.Disposable {
  readonly #extensionUri: vscode.Uri;
  readonly #sidecar: Sidecar;
  readonly #connections: Connections;
  readonly #changed = new vscode.EventEmitter<void>();
  readonly onDidChangeTreeData = this.#changed.event;
  readonly #view: vscode.TreeView<Item>;
  #running: AbortController | undefined;
  #scope: Scope | undefined;
  #text = "";
  #found: Found[] = [];
  #left: Left[] = [];

  constructor(extensionUri: vscode.Uri, sidecar: Sidecar, connections: Connections) {
    this.#extensionUri = extensionUri;
    this.#sidecar = sidecar;
    this.#connections = connections;
    this.#view = vscode.window.createTreeView("rowdeo.search", {
      treeDataProvider: this,
      showCollapseAll: true,
    });
  }

  dispose(): void {
    this.stop();
    this.#view.dispose();
    this.#changed.dispose();
  }

  stop(): void {
    this.#running?.abort();
  }

  /** Forgets what was found: these are values of the database. */
  clear(): void {
    this.stop();
    this.#running = undefined;
    this.#found = [];
    this.#left = [];
    this.#text = "";
    this.#changed.fire();
    setContext("rowdeo.searched", false);
    setContext("rowdeo.searching", false);
  }

  /** Asks what to look for, below `scope` or in a connection to choose, then looks for it. */
  async open(scope?: Scope): Promise<void> {
    const where = scope ?? (await this.#chooseConnection());
    if (!where) {
      return;
    }
    const { connection, path } = where;
    const products = await this.#sidecar.products();
    const product = products.find(({ id }) => id === connection.driver);
    if (!product?.capabilities.search) {
      throw new Error(`The search does not work with ${product?.name ?? "this database"} yet`);
    }
    const asked = await this.#ask([connection.name, ...path].join(" › "));
    if (asked && (!asked.values || (await agreeToRead(connection, "every table")))) {
      await this.#run(where, { ...asked, path });
    }
  }

  async #chooseConnection(): Promise<Scope | undefined> {
    const products = await this.#sidecar.products();
    const able = products.filter(({ capabilities }) => capabilities.search).map(({ id }) => id);
    const list = this.#connections.list().filter(({ driver }) => able.includes(driver));
    const picked =
      list.length === 1
        ? { connection: list[0] }
        : await vscode.window.showQuickPick(
            list.map((connection) => ({
              label: connection.name,
              iconPath: driverIcon(this.#extensionUri, connection.driver),
              connection,
            })),
            { title: "Search in", placeHolder: "Choose a connection" },
          );
    return picked?.connection && { connection: picked.connection, path: [] };
  }

  #ask(where: string): Promise<Pick<Wanted, "text" | "values"> | undefined> {
    const input = vscode.window.createQuickPick<vscode.QuickPickItem & { values: boolean }>();
    input.title = `Search in ${where}`;
    input.placeholder = "Text to find, in upper or lower case";
    input.items = [
      {
        label: "Search names and values",
        detail: `Reads every table on the server, ${String(SECONDS)} seconds each at most, and shows ${String(ROWS)} rows of each`,
        iconPath: new vscode.ThemeIcon("search"),
        alwaysShow: true,
        values: true,
      },
      {
        label: "Search names only",
        detail: "Tables, views and columns. Reads no rows",
        iconPath: new vscode.ThemeIcon("symbol-field"),
        alwaysShow: true,
        values: false,
      },
    ];
    return new Promise((resolve) => {
      input.onDidAccept(() => {
        const [item] = input.activeItems;
        if (item && input.value.trim() !== "") {
          resolve({ text: input.value, values: item.values });
          input.hide();
        }
      });
      input.onDidHide(() => {
        resolve(undefined);
        input.dispose();
      });
      input.show();
    });
  }

  async #run(scope: Scope, wanted: Wanted): Promise<void> {
    this.stop();
    const running = new AbortController();
    const { signal } = running;
    this.#running = running;
    // Another search, or `clear`, may take the place of this one.
    const current = (): boolean => this.#running === running;
    this.#scope = scope;
    this.#text = wanted.text;
    const found: Found[] = (this.#found = []);
    const left: Left[] = (this.#left = []);
    const { connection, path } = scope;
    this.#view.description = `“${wanted.text}” in ${[connection.name, ...path].join(" › ")}`;
    setContext("rowdeo.searched", true);
    setContext("rowdeo.searching", true);

    let progress: Progress = { listing: true, tables: 0, done: 0, unread: 0 };
    let timer: NodeJS.Timeout | undefined;
    const show = (state: Parameters<typeof summary>[1]): void => {
      clearTimeout(timer);
      timer = undefined;
      if (current()) {
        const counts = { found: found.length, left: left.length, values: wanted.values };
        this.#view.message = summary(progress, state, counts);
        this.#changed.fire();
      }
    };
    const later = (): void => {
      timer ??= setTimeout(show, REFRESH_MS, "running");
    };
    show("running");
    void vscode.commands.executeCommand("rowdeo.search.focus");
    const work = async (): Promise<void> => {
      try {
        const sessionId = await this.#connections.session(connection.id);
        await search(
          (method, params) => this.#sidecar.request(method, { sessionId, ...params }),
          wanted,
          signal,
          {
            progress: (now) => {
              progress = now;
              later();
            },
            found: (table) => found.push(table),
            left: (table) => left.push(table),
          },
        );
        show(signal.aborted ? "stopped" : "done");
      } catch (error) {
        // What the other tables were reading has no use any more.
        running.abort();
        show(error instanceof Error ? error : new Error(String(error)));
      }
    };
    await vscode.window.withProgress({ location: { viewId: "rowdeo.search" } }, work);
    if (current()) {
      this.#running = undefined;
      setContext("rowdeo.searching", false);
    }
  }

  getChildren(item?: Item): Item[] {
    if (!item) {
      const found = this.#found.map((table) => ({ type: "found" as const, found: table }));
      return this.#left.length > 0 ? [...found, { type: "lefts" }] : found;
    }
    if (item.type === "lefts") {
      return this.#left.map((left) => ({ type: "left", left }));
    }
    if (item.type !== "found") {
      return [];
    }
    const { found } = item;
    return [
      ...found.columns.map((name) => ({ type: "column" as const, found, name })),
      ...found.cells.map((cell) => ({ type: "cell" as const, found, cell })),
    ];
  }

  getTreeItem(item: Item): vscode.TreeItem {
    if (item.type === "lefts") {
      const group = new vscode.TreeItem("Not read in full", Collapsed);
      group.id = "lefts";
      group.iconPath = new vscode.ThemeIcon("warning");
      group.description = String(this.#left.length);
      return group;
    }
    if (item.type === "left") {
      const { left } = item;
      const row = this.#tableItem(left, None, left.reason, left.filter);
      // The side bar is narrow, and the reason matters more than the place.
      row.description = left.reason;
      row.id = JSON.stringify(["left", left.path]);
      row.tooltip = `${left.path.join(".")}\n${left.reason}`;
      return row;
    }
    const { found } = item;
    if (item.type === "found") {
      const { rows, more, columns, cells } = found;
      const size = `${more ? "more than " : ""}${String(rows)} ${rows === 1 ? "row" : "rows"}`;
      const state = columns.length + cells.length > 0 ? Expanded : None;
      const row = this.#tableItem(found, state, rows > 0 ? size : "", found.filter);
      row.id = JSON.stringify(found.path);
      return row;
    }
    const [label, match] =
      item.type === "cell"
        ? [item.cell.text, item.cell.match]
        : [item.name, find(item.name, this.#text)];
    const row = new vscode.TreeItem({ label, ...(match && { highlights: [match] }) }, None);
    if (item.type === "cell") {
      row.description = item.cell.column;
      row.tooltip = `${item.cell.column}: ${label}`;
    } else {
      row.iconPath = new vscode.ThemeIcon(ICONS.column);
      row.description = "column";
    }
    this.#opens(row, found, item.type === "cell" ? found.filter : null);
    return row;
  }

  #tableItem(
    table: Table,
    state: vscode.TreeItemCollapsibleState,
    fact: string,
    filter: string | null,
  ): vscode.TreeItem {
    const label = table.path.at(-1) ?? "";
    const match = find(label, this.#text);
    const row = new vscode.TreeItem({ label, ...(match && { highlights: [match] }) }, state);
    const parent = table.path.slice(this.#scope?.path.length ?? 0, -1).join(".");
    row.iconPath = new vscode.ThemeIcon(ICONS[table.kind]);
    row.description = [parent, fact].filter((part) => part !== "").join(" · ");
    row.tooltip = table.path.join(".");
    if (table.kind !== "database" && table.kind !== "schema") {
      this.#opens(row, table, filter);
    }
    return row;
  }

  /** A click shows the rows that were found, or the whole table. */
  #opens(row: vscode.TreeItem, { path, kind }: Table, filter: string | null): void {
    row.command = {
      command: "rowdeo.openTable",
      title: "Open Table",
      arguments: [this.#scope?.connection, path, ICONS[kind], filter],
    };
  }
}
