import * as vscode from "vscode";
import { addressOf, type Connections } from "./connections.ts";
import { errorMessage } from "./form.ts";
import { connectionUri, driverIcon } from "./icons.ts";
import type { Connection, Node, Product } from "./messages.ts";
import type { Sidecar } from "./sidecar.ts";

type NodeKind = Node["kind"];

export type Element =
  | { type: "connection"; connection: Connection }
  | {
      type: "node";
      connection: Connection;
      path: string[];
      node: Node;
      product: Product | undefined;
    }
  | { type: "group"; label: string; children: Element[] }
  | { type: "message"; text: string; failed: boolean };

export const ICONS: Record<NodeKind, string> = {
  database: "database",
  schema: "symbol-namespace",
  table: "table",
  view: "eye",
  materializedView: "layers",
  column: "symbol-field",
};

/** Tables and views are shown by kind. */
const GROUPS: Partial<Record<NodeKind, string>> = {
  table: "Tables",
  view: "Views",
  materializedView: "Materialized Views",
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

export class ConnectionTree implements vscode.TreeDataProvider<Element> {
  readonly #extensionUri: vscode.Uri;
  readonly #sidecar: Sidecar;
  readonly #connections: Connections;
  readonly #changed = new vscode.EventEmitter<Element | undefined>();
  readonly onDidChangeTreeData = this.#changed.event;

  constructor(extensionUri: vscode.Uri, sidecar: Sidecar, connections: Connections) {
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
      const { label, children } = element;
      const item = new vscode.TreeItem(label, label === GROUPS.table ? Expanded : Collapsed);
      item.description = String(children.length);
      return item;
    }
    if (element.type === "connection") {
      const { connection } = element;
      const connected = this.#connections.isConnected(connection.id);
      const item = new vscode.TreeItem(connection.name, Collapsed);
      // A new id after each disconnection folds the item. Left open, it would reconnect.
      item.id = `${connection.id}:${String(this.#connections.timesClosed(connection.id))}`;
      item.contextValue = connected ? "connection:on" : "connection:off";
      if (connected && !connection.readOnly) {
        const products = await this.#sidecar.products();
        const product = products.find(({ id }) => id === connection.driver);
        if (product?.capabilities.newTable === "connection") {
          item.contextValue += ":newTable";
        }
      }
      item.description = connection.readOnly ? "read-only" : "read-write";
      // Also what screen readers say instead of the label, hence the name.
      item.tooltip = `${connection.name}: ${addressOf(connection)}, ${item.description}`;
      item.iconPath = driverIcon(this.#extensionUri, connection.driver, connected);
      item.resourceUri = connectionUri(connection);
      return item;
    }
    const { node } = element;
    const item = new vscode.TreeItem(node.name, node.kind === "column" ? None : Collapsed);
    const { explore, import: canImport, newTable } = element.product?.capabilities ?? {};
    const writable = !element.connection.readOnly;
    // The menu shows what each word allows.
    item.contextValue = [
      node.kind,
      ...(explore && node.kind in GROUPS ? ["explore"] : []),
      ...(canImport && writable && node.kind === "table" ? ["import"] : []),
      ...(newTable === node.kind && writable ? ["newTable"] : []),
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
    return item;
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
    try {
      const sessionId = await this.#connections.session(connection.id);
      const { nodes } = await this.#sidecar.request<{ nodes: Node[] }>("introspect", {
        sessionId,
        path,
      });
      if (nodes.length === 0) {
        return [{ type: "message", text: emptyText(element), failed: false }];
      }
      const products = await this.#sidecar.products();
      const product = products.find(({ id }) => id === connection.driver);
      const children = nodes.map((node) => ({
        type: "node" as const,
        connection,
        path: [...path, node.name],
        node,
        product,
      }));
      if (!nodes.some(({ kind }) => kind in GROUPS)) {
        return children;
      }
      return Object.entries(GROUPS)
        .map(([kind, label]) => ({
          type: "group" as const,
          label,
          children: children.filter(({ node }) => node.kind === kind),
        }))
        .filter((group) => group.children.length > 0);
    } catch (error) {
      return [{ type: "message", text: errorMessage(error), failed: true }];
    }
  }
}
