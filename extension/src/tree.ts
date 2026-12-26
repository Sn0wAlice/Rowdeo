import * as vscode from "vscode";
import type { Connections } from "./connections.ts";
import { errorMessage } from "./form.ts";
import { connectionUri, driverIcon } from "./icons.ts";
import type { Connection } from "./messages.ts";
import type { Sidecar } from "./sidecar.ts";

type NodeKind = "database" | "schema" | "table" | "view" | "materializedView" | "column";

interface Node {
  kind: NodeKind;
  name: string;
  detail: string | null;
}

export type Element =
  | { type: "connection"; connection: Connection }
  | { type: "node"; connection: Connection; path: string[]; node: Node }
  | { type: "message"; text: string; failed: boolean };

const ICONS: Record<NodeKind, string> = {
  database: "database",
  schema: "symbol-namespace",
  table: "table",
  view: "eye",
  materializedView: "layers",
  column: "symbol-field",
};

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

  getTreeItem(element: Element): vscode.TreeItem {
    const { None, Collapsed } = vscode.TreeItemCollapsibleState;
    if (element.type === "message") {
      const item = new vscode.TreeItem(element.text, None);
      item.tooltip = element.text;
      item.iconPath = new vscode.ThemeIcon(element.failed ? "error" : "info");
      return item;
    }
    if (element.type === "connection") {
      const { connection } = element;
      const connected = this.#connections.isConnected(connection.id);
      const item = new vscode.TreeItem(connection.name, Collapsed);
      // A new id after each disconnection folds the item. Left open, it would reconnect.
      item.id = `${connection.id}:${String(this.#connections.timesClosed(connection.id))}`;
      item.contextValue = connected ? "connection:on" : "connection:off";
      item.description = connection.readOnly ? "read-only" : "read-write";
      // Also what screen readers say instead of the label, hence the name.
      item.tooltip = `${connection.name}: ${connection.user}@${connection.host}:${String(connection.port)}, ${item.description}`;
      item.iconPath = driverIcon(this.#extensionUri, connection.driver, connected);
      item.resourceUri = connectionUri(connection);
      return item;
    }
    const { node } = element;
    const item = new vscode.TreeItem(node.name, node.kind === "column" ? None : Collapsed);
    item.contextValue = node.kind;
    item.iconPath = new vscode.ThemeIcon(ICONS[node.kind]);
    if (node.detail !== null) {
      item.description = node.detail;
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
    const { connection } = element;
    const path = element.type === "node" ? element.path : [];
    try {
      const sessionId = await this.#connections.session(connection.id);
      const { nodes } = await this.#sidecar.request<{ nodes: Node[] }>("introspect", {
        sessionId,
        path,
      });
      if (nodes.length === 0) {
        return [{ type: "message", text: "Empty", failed: false }];
      }
      return nodes.map((node) => ({
        type: "node" as const,
        connection,
        path: [...path, node.name],
        node,
      }));
    } catch (error) {
      return [{ type: "message", text: errorMessage(error), failed: true }];
    }
  }
}
