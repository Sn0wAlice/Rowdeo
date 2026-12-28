import * as vscode from "vscode";
import { keptId } from "./account.ts";
import type { Connections } from "./connections.ts";
import { errorMessage } from "./form.ts";
import type { Remembered } from "./history.ts";
import { arrange, labelOf, type Group, type Item, type Library } from "./library.ts";
import type { Connection, Node } from "./messages.ts";
import type { Kept } from "./shelf.ts";
import type { Sidecar } from "./sidecar.ts";
import { ICONS } from "./tree.ts";
import { watchShelf } from "./watchShelf.ts";

export type LibraryItem = { type: "group"; group: Group } | { type: "item"; item: Kept<Item> };

const { None, Expanded } = vscode.TreeItemCollapsibleState;
const GROUPS = { folder: "folder", drafts: "edit", tables: "star-full" };
/** Of a query, in a tooltip. */
const SHOWN = 2000;

/** The view with the queries, the drafts and the tables that the user keeps. */
export class LibraryView implements vscode.TreeDataProvider<LibraryItem>, vscode.Disposable {
  readonly #sidecar: Sidecar;
  readonly #connections: Connections;
  readonly #library: Library;
  readonly #changed = new vscode.EventEmitter<void>();
  readonly onDidChangeTreeData = this.#changed.event;
  readonly #view: vscode.TreeView<LibraryItem>;
  readonly #others: vscode.Disposable;

  constructor(sidecar: Sidecar, connections: Connections, library: Library) {
    this.#sidecar = sidecar;
    this.#connections = connections;
    this.#library = library;
    this.#view = vscode.window.createTreeView("rowdeo.library", { treeDataProvider: this });
    const refresh = (): void => {
      this.#changed.fire();
    };
    this.#others = vscode.Disposable.from(
      watchShelf(library.folder, refresh),
      connections.onDidChange(refresh),
    );
  }

  dispose(): void {
    this.#others.dispose();
    this.#view.dispose();
    this.#changed.dispose();
  }

  /**
   * Asks for a folder and a name, then keeps the query. `known` is what it was opened from, or the
   * draft that gets a name.
   */
  async saveQuery(
    connection: string,
    product: string,
    sql: string,
    known?: Kept<Item>,
  ): Promise<void> {
    if (!(await this.#mayKeep(product, sql))) {
      return;
    }
    const place = await this.#askPlace(known);
    if (!place) {
      return;
    }
    const { folder, name } = place;
    const same = await this.#library.find(folder, name);
    if (same && same.id !== known?.id) {
      const replace = "Replace";
      const where = folder === "" ? "the library" : `"${folder}"`;
      const question = `Replace "${name}" in ${where}?`;
      const options = { modal: true, detail: "Its query is lost." };
      if ((await vscode.window.showWarningMessage(question, options, replace)) !== replace) {
        return;
      }
    }
    await this.#library.save(
      { type: "query", name, folder, sql, connection },
      same?.id ?? known?.id,
    );
    if (same && known && same.id !== known.id) {
      await this.#library.remove(known.id);
    }
    this.#show();
  }

  async saveDraft(connection: Connection, sql: string, known?: Kept<Item>): Promise<void> {
    if (await this.#mayKeep(connection.driver, sql)) {
      const id = known?.type === "draft" ? known.id : undefined;
      const draft = { type: "draft" as const, sql, connection: keptId(connection), at: Date.now() };
      await this.#library.save(draft, id);
      this.#show();
    }
  }

  /** Another name or folder for a query, or a first one for a draft. */
  async rename(item: Kept<Item>): Promise<void> {
    if (item.type !== "table") {
      const product = this.#connections.get(item.connection)?.driver;
      // Without its connection, nothing says how to read it, and the user kept it already.
      await this.saveQuery(item.connection, product ?? "", item.sql, item);
    }
  }

  async addTable(connection: Connection, path: string[], kind: Node["kind"]): Promise<void> {
    await this.#library.addTable({ connection: connection.id, path, kind });
    this.#show();
  }

  async remove(item: Kept<Item>): Promise<void> {
    if (item.type !== "table") {
      const remove = "Delete";
      const question = `Delete "${labelOf(item)}" from the library?`;
      if ((await vscode.window.showWarningMessage(question, { modal: true }, remove)) !== remove) {
        return;
      }
    }
    await this.#library.remove(item.id);
    this.#changed.fire();
  }

  #show(): void {
    this.#changed.fire();
    void vscode.commands.executeCommand("rowdeo.library.focus");
  }

  /** The user decides, once they know. */
  async #mayKeep(product: string, sql: string): Promise<boolean> {
    if (sql.trim() === "") {
      throw new Error("There is no query to save");
    }
    if (product === "") {
      return true;
    }
    const { whole } = await this.#sidecar.request<Remembered>("remember", { product, sql });
    if (whole) {
      return true;
    }
    const save = "Save Anyway";
    const answer = await vscode.window.showWarningMessage(
      "Save this query with what may be a secret?",
      {
        modal: true,
        detail:
          "It may hold a password or a key, or is too long to check. The library keeps it as it is on this computer, and does not encrypt it.",
      },
      save,
    );
    return answer === save;
  }

  async #askPlace(known?: Kept<Item>): Promise<{ folder: string; name: string } | undefined> {
    const title = "Save Query to Library";
    const [was, other] = known?.type === "query" ? [known.folder, known.name] : ["", ""];
    const { groups } = arrange(await this.#library.list());
    const folders = groups.filter(({ kind }) => kind === "folder").map(({ label }) => label);
    const create = { label: "New Folder…", iconPath: new vscode.ThemeIcon("new-folder") };
    const places = [
      { label: "No Folder", iconPath: new vscode.ThemeIcon("library"), folder: "" },
      ...folders.map((folder) => ({
        ...{ label: folder, folder, iconPath: new vscode.ThemeIcon("folder") },
      })),
    ];
    const current = places.filter(({ folder }) => folder === was);
    const picked = await vscode.window.showQuickPick<vscode.QuickPickItem & { folder?: string }>(
      [...current, ...places.filter((place) => !current.includes(place)), create],
      {
        ...{ title, placeHolder: "Choose a folder" },
      },
    );
    if (!picked) {
      return undefined;
    }
    const isEmpty = (text: string): string | undefined =>
      text.trim() === "" ? "Give it a name" : undefined;
    const folder =
      picked.folder ??
      (await vscode.window.showInputBox({
        title,
        prompt: "Name of the folder",
        validateInput: isEmpty,
      }));
    if (folder === undefined) {
      return undefined;
    }
    const name = await vscode.window.showInputBox({
      ...{ title, prompt: "Name of the query", value: other, validateInput: isEmpty },
    });
    return name === undefined ? undefined : { folder: folder.trim(), name: name.trim() };
  }

  async getChildren(item?: LibraryItem): Promise<LibraryItem[]> {
    const items = (kept: Kept<Item>[]): LibraryItem[] =>
      kept.map((one) => ({ type: "item", item: one }));
    if (item) {
      return item.type === "group" ? items(item.group.items) : [];
    }
    try {
      const { groups, loose } = arrange(await this.#library.list());
      const all = [...groups.map((group) => ({ type: "group" as const, group })), ...items(loose)];
      this.#view.message =
        all.length > 0
          ? ""
          : "Nothing here yet. Right-click in a SQL file to save its query, or on a table to add it. All of it stays on this computer.";
      return all;
    } catch (error) {
      this.#view.message = errorMessage(error);
      return [];
    }
  }

  getTreeItem(element: LibraryItem): vscode.TreeItem {
    if (element.type === "group") {
      const { label, kind, items } = element.group;
      const row = new vscode.TreeItem(label, Expanded);
      row.id = `${kind}:${label}`;
      row.iconPath = new vscode.ThemeIcon(GROUPS[kind]);
      row.description = String(items.length);
      return row;
    }
    const { item } = element;
    const connection = this.#connections.get(item.connection);
    const row = new vscode.TreeItem(labelOf(item), None);
    row.id = item.id;
    row.contextValue = item.type;
    row.description = connection?.name ?? "";
    if (item.type === "table") {
      row.iconPath = new vscode.ThemeIcon(ICONS[item.kind]);
      row.tooltip = [connection?.name, ...item.path].join(" › ");
      row.command = {
        command: "rowdeo.openTable",
        title: "Open Table",
        arguments: [connection, item.path, ICONS[item.kind]],
      };
    } else {
      row.iconPath = new vscode.ThemeIcon("file-code");
      row.tooltip = item.sql.slice(0, SHOWN);
      row.command = { command: "rowdeo.openSaved", title: "Open Query", arguments: [element] };
    }
    return row;
  }
}
