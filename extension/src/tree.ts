import * as vscode from "vscode";
import { addressOf, type Connections } from "./connections.ts";
import { errorMessage } from "./form.ts";
import { connectionUri, driverIcon } from "./icons.ts";
import type { Connection, Node, Product } from "./messages.ts";
import { tablesBelow } from "./search.ts";
import {
  byPrefix,
  hiddenText,
  inOrder,
  matcher,
  qualified,
  type Layout,
  type Shapes,
} from "./shaping.ts";
import type { Sidecar } from "./sidecar.ts";

type NodeKind = Node["kind"];
type Can = Product["capabilities"];
const NOTHING: Can = {
  databases: null,
  explain: false,
  measure: false,
  planningRuns: false,
  explore: false,
  search: false,
  builder: false,
  lists: false,
  import: false,
  listen: false,
  backup: false,
  restore: false,
  newTable: null,
  transactions: false,
  actions: { rename: [], empty: [], drop: [] },
  indexes: false,
  migrations: false,
  activity: false,
  access: null,
  structure: false,
  editor: null,
  diagram: null,
  routines: null,
};

interface NodeElement {
  type: "node";
  connection: Connection;
  path: string[];
  node: Node;
  can: Can;
  /** Shown instead of its name. */
  label?: string;
}

export type Element =
  | { type: "connection"; connection: Connection }
  | NodeElement
  | { type: "group"; label: string; open: boolean; children: Element[] }
  | { type: "message"; text: string; failed: boolean };

export const ICONS: Record<NodeKind, string> = {
  database: "database",
  schema: "symbol-namespace",
  table: "table",
  view: "eye",
  materializedView: "layers",
  column: "symbol-field",
  procedure: "symbol-method",
  function: "symbol-function",
};

/** Tables and views are shown by kind. */
const GROUPS: Partial<Record<NodeKind, string>> = {
  table: "Tables",
  view: "Views",
  materializedView: "Materialized Views",
};

/** Read apart from the tables. */
const ROUTINES: Partial<Record<NodeKind, string>> = {
  procedure: "Procedures",
  function: "Functions",
};

/** What is missing below an element. A database holds schemas or tables: it depends on the server. */
function emptyText(parent: Element): string {
  switch (parent.type === "node" ? parent.node.kind : undefined) {
    case "database":
      return "Nothing in this database yet";
    case "schema":
      return "No tables or views in this schema yet";
    case undefined:
      return "No database to show";
    default:
      return "No columns";
  }
}

const hiddenBy = (hidden: number, shown: number): Element[] =>
  hidden > 0 ? [{ type: "message", text: hiddenText(hidden, shown), failed: false }] : [];

/** One group for each kind that is there. Tables are open at first. */
const byKind = (kinds: Partial<Record<NodeKind, string>>, children: NodeElement[]): Element[] =>
  Object.entries(kinds)
    .map(([kind, label]) => ({
      type: "group" as const,
      label,
      open: kind === "table",
      children: children.filter(({ node }) => node.kind === kind),
    }))
    .filter((group) => group.children.length > 0);

/** The tables and views of one place. */
function arrange(children: NodeElement[], layout: Layout, collections: boolean): Element[] {
  const nameOf = ({ node }: NodeElement): string => node.name;
  if (layout === "type") {
    return byKind(collections ? { ...GROUPS, table: "Collections" } : GROUPS, children);
  }
  if (layout === "prefix") {
    const { groups, alone } = byPrefix(children, nameOf);
    return [
      ...groups.map(({ label, items }) => ({
        type: "group" as const,
        label,
        open: false,
        children: items,
      })),
      ...alone,
    ];
  }
  return inOrder(children, nameOf);
}

export class ConnectionTree implements vscode.TreeDataProvider<Element> {
  readonly #extensionUri: vscode.Uri;
  readonly #sidecar: Sidecar;
  readonly #connections: Connections;
  readonly #shapes: Shapes;
  readonly #changed = new vscode.EventEmitter<Element | undefined>();
  readonly onDidChangeTreeData = this.#changed.event;

  constructor(
    extensionUri: vscode.Uri,
    sidecar: Sidecar,
    connections: Connections,
    shapes: Shapes,
  ) {
    this.#shapes = shapes;
    this.#extensionUri = extensionUri;
    this.#sidecar = sidecar;
    this.#connections = connections;
    connections.onDidChange(() => {
      this.refresh();
    });
  }

  refresh(element?: Element): void {
    this.#changed.fire(element);
  }

  /** What the database of a connection can do. Nothing while Rowdeo cannot start. */
  async #can(connection: Connection): Promise<Can> {
    const products = await this.#sidecar.products().catch(() => []);
    const product = products.find(({ id }) => id === connection.driver);
    return product?.capabilities ?? NOTHING;
  }

  async getTreeItem(element: Element): Promise<vscode.TreeItem> {
    const { None, Collapsed, Expanded } = vscode.TreeItemCollapsibleState;
    if (element.type === "message") {
      // What is not there is said in the quiet tone of a description.
      const item = new vscode.TreeItem(element.failed ? element.text : "", None);
      item.tooltip = element.text;
      if (element.failed) {
        const color = new vscode.ThemeColor("problemsErrorIcon.foreground");
        item.iconPath = new vscode.ThemeIcon("error", color);
      } else {
        item.description = element.text;
      }
      return item;
    }
    if (element.type === "group") {
      const { label, open, children } = element;
      const item = new vscode.TreeItem(label, open ? Expanded : Collapsed);
      item.description = String(children.length);
      return item;
    }
    if (element.type === "connection") {
      const { connection } = element;
      const connected = this.#connections.isConnected(connection.id);
      const item = new vscode.TreeItem(connection.name, Collapsed);
      // A new id after each disconnection folds the item. Left open, it would reconnect.
      item.id = `${connection.id}:${String(this.#connections.timesClosed(connection.id))}`;
      const {
        search,
        builder,
        backup,
        restore,
        newTable,
        indexes,
        migrations,
        activity,
        access,
        structure,
        editor,
        diagram,
      } = await this.#can(connection);
      const { filter } = this.#shapes.get(connection.id);
      item.contextValue = [
        `connection:${connected ? "on" : "off"}`,
        ...(filter ? ["filtered"] : []),
        ...(search ? ["search"] : []),
        ...(builder ? ["builder"] : []),
        ...(indexes && newTable === "connection" ? ["indexes"] : []),
        ...(migrations && newTable === "connection" ? ["migrations"] : []),
        ...(activity ? ["activity"] : []),
        ...(access ? ["access"] : []),
        ...(structure && newTable === "connection" ? ["structure"] : []),
        ...(backup && connection.file ? ["backup"] : []),
        // Into a new file, or a new database of the server.
        ...(restore && (connection.file || !connection.readOnly) ? ["restore"] : []),
        ...(diagram === "connection" ? ["diagram"] : []),
        ...(connected && !connection.readOnly && newTable === "connection"
          ? ["newTable", ...(editor ? ["create"] : [])]
          : []),
      ].join(":");
      const { label, reason } = this.#connections.mode(connection);
      item.description = filter ? `filtered, ${label}` : label;
      // Also what screen readers say instead of the label, hence the name.
      item.tooltip = `${connection.name}: ${addressOf(connection)}, ${label}${reason ? `. ${reason}` : ""}${filter ? `. Filter: ${filter}` : ""}`;
      item.iconPath = driverIcon(this.#extensionUri, connection.driver, connected);
      item.resourceUri = connectionUri(connection);
      return item;
    }
    const { node } = element;
    const item = new vscode.TreeItem(
      element.label ?? node.name,
      node.kind === "column" || node.kind in ROUTINES ? None : Collapsed,
    );
    const {
      databases,
      explore,
      search,
      builder,
      import: canImport,
      listen,
      backup,
      newTable,
      actions,
      indexes,
      migrations,
      structure,
      editor,
      diagram,
      routines,
    } = element.can;
    const writable = !element.connection.readOnly;
    // The menu shows what each word allows.
    item.contextValue = [
      node.kind,
      ...(explore && node.kind in GROUPS ? ["explore"] : []),
      ...(builder && node.kind in GROUPS ? ["builder"] : []),
      ...(search && (node.kind === "database" || node.kind === "schema") ? ["search"] : []),
      ...(diagram === node.kind ? ["diagram"] : []),
      ...(listen && node.kind === "database" ? ["listen"] : []),
      ...(databases && (node.kind === "database" || node.kind === "schema" || node.kind in GROUPS)
        ? ["query"]
        : []),
      ...(backup && !element.connection.file && node.kind === "database" ? ["backup"] : []),
      ...(canImport && writable && node.kind === "table" ? ["import"] : []),
      ...(indexes && newTable === node.kind ? ["indexes"] : []),
      ...(migrations && newTable === node.kind ? ["migrations"] : []),
      ...(structure && newTable === node.kind ? ["structure"] : []),
      ...(newTable === node.kind && writable ? ["newTable"] : []),
      ...(newTable === node.kind && writable && editor ? ["create"] : []),
      ...(editor && writable && node.kind === "table" ? ["design"] : []),
      ...(routines?.edit && writable && node.kind in ROUTINES ? ["editRoutine"] : []),
      ...Object.entries(actions).flatMap(([action, kinds]) =>
        writable && kinds.includes(node.kind) ? [action] : [],
      ),
    ].join(":");
    item.iconPath = new vscode.ThemeIcon(ICONS[node.kind]);
    if (node.detail !== null) {
      item.description = node.detail;
    }
    if (node.kind in GROUPS) {
      const { connection, path } = element;
      item.command = {
        command: "rowdeo.openTable",
        title: "Open Table",
        arguments: [connection, path, ICONS[node.kind]],
      };
    }
    if (node.kind in ROUTINES) {
      item.command = {
        command: "rowdeo.openRoutine",
        title: "Open Definition",
        arguments: [element],
      };
    }
    return item;
  }

  /** The procedures and functions of what is at `path`, by kind. */
  async #routines(
    connection: Connection,
    path: string[],
    can: Can,
  ): Promise<{ groups: Element[]; hidden: number }> {
    try {
      const sessionId = await this.#connections.session(connection.id);
      const params = { sessionId, path };
      const { nodes } = await this.#sidecar.request<{ nodes: Node[] }>("routines", params);
      const matches = matcher(this.#shapes.get(connection.id).filter);
      const children = nodes
        .map((node) => ({
          type: "node" as const,
          connection,
          path: [...path, node.name],
          node,
          can,
        }))
        // The types of what it takes are no part of its name.
        .filter(({ node }) => matches([...path, node.name.replace(/\(.*\)$/s, "")]));
      const groups = byKind(ROUTINES, children);
      return { groups, hidden: nodes.length - children.length };
    } catch (error) {
      // The tables are there all the same.
      const text = `Procedures and functions: ${errorMessage(error)}`;
      return { groups: [{ type: "message", text, failed: true }], hidden: 0 };
    }
  }

  /** Every table of a connection, in one list. */
  async #all(connection: Connection, filter: string): Promise<Element[]> {
    const sessionId = await this.#connections.session(connection.id);
    const can = await this.#can(connection);
    const found: NodeElement[] = [];
    const left: Element[] = [];
    await tablesBelow(
      (method, params) => this.#sidecar.request(method, { sessionId, ...params }),
      [],
      new AbortController().signal,
      {
        table: ({ path, node }) => {
          found.push({ type: "node", connection, path, node, can });
        },
        left: ({ path }, reason) => {
          left.push({ type: "message", text: `${path.join(".")}: ${reason}`, failed: true });
        },
        listed: () => undefined,
      },
    );
    if (found.length === 0) {
      const text = "No tables or views in this connection yet";
      return left.length > 0 ? left : [{ type: "message", text, failed: false }];
    }
    const label = qualified(found.map(({ path }) => path));
    const matches = matcher(filter);
    const shown = found
      .filter(({ path }) => matches(path))
      .map((element) => ({ ...element, label: label(element.path) }));
    return [
      ...inOrder(shown, (element) => element.label),
      ...hiddenBy(found.length - shown.length, shown.length),
      ...left,
    ];
  }

  async getChildren(element?: Element): Promise<Element[]> {
    if (!element) {
      return this.#connections
        .list()
        .map((connection) => ({ type: "connection" as const, connection }));
    }
    if (element.type === "message") {
      return [];
    }
    if (element.type === "group") {
      return element.children;
    }
    const { connection } = element;
    const path = element.type === "node" ? element.path : [];
    const { layout, filter } = this.#shapes.get(connection.id);
    try {
      if (layout === "all" && element.type === "connection") {
        return await this.#all(connection, filter);
      }
      const sessionId = await this.#connections.session(connection.id);
      const { nodes } = await this.#sidecar.request<{ nodes: Node[] }>("introspect", {
        sessionId,
        path,
      });
      const can = await this.#can(connection);
      const place = element.type === "node" ? element.node.kind : "connection";
      const routines =
        can.routines?.within === place
          ? await this.#routines(connection, path, can)
          : { groups: [], hidden: 0 };
      if (nodes.length === 0) {
        return [
          { type: "message", text: emptyText(element), failed: false },
          ...routines.groups,
          ...hiddenBy(routines.hidden, routines.groups.length),
        ];
      }
      const children = nodes.map((node) => ({
        type: "node" as const,
        connection,
        path: [...path, node.name],
        node,
        can,
      }));
      // Databases, schemas and columns are not filtered.
      if (!nodes.some(({ kind }) => kind in GROUPS)) {
        return [
          ...children,
          ...routines.groups,
          ...hiddenBy(routines.hidden, routines.groups.length + children.length),
        ];
      }
      const matches = matcher(filter);
      const shown = children.filter((child) => matches(child.path));
      const collections = (await this.#sidecar.language(connection.driver)) === "mongodb";
      return [
        ...arrange(shown, layout, collections),
        ...routines.groups,
        ...hiddenBy(
          children.length - shown.length + routines.hidden,
          shown.length + routines.groups.length,
        ),
      ];
    } catch (error) {
      return [{ type: "message", text: errorMessage(error), failed: true }];
    }
  }
}
