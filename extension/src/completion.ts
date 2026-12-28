// Suggestions of the editor: feeds `complete.ts` and `completeMongodb.ts` with what the servers say.

import * as vscode from "vscode";
import { complete, type Catalog, type Suggestion } from "./complete.ts";
import { completeMongodb } from "./completeMongodb.ts";
import type { Connections } from "./connections.ts";
import type { Connection, Node, Syntax } from "./messages.ts";
import { languageOf } from "./languages.ts";
import type { Sidecar } from "./sidecar.ts";

/** After that, a table created meanwhile shows up without a refresh. */
const KEEP_MS = 60_000;

const { CompletionItemKind } = vscode;
const KINDS: Record<Suggestion["kind"], vscode.CompletionItemKind> = {
  column: CompletionItemKind.Field,
  table: CompletionItemKind.Struct,
  view: CompletionItemKind.Interface,
  container: CompletionItemKind.Module,
  alias: CompletionItemKind.Variable,
  value: CompletionItemKind.EnumMember,
  keyword: CompletionItemKind.Keyword,
  function: CompletionItemKind.Function,
};

const STANDARD: Syntax = {
  language: "sql",
  quote: '"',
  foldsCase: false,
  backslashEscapes: false,
  hashComments: false,
};

export class Completion implements vscode.CompletionItemProvider {
  static readonly triggers = [".", "'", '"', "`", "["];
  static readonly mongodbTriggers = [".", "'", '"', "$"];

  readonly #sidecar: Sidecar;
  readonly #connections: Connections;
  readonly #connectionOf: (uri: vscode.Uri) => Connection | undefined;
  readonly #known = new Map<string, { nodes: Promise<Node[]>; until: number }>();

  constructor(
    sidecar: Sidecar,
    connections: Connections,
    connectionOf: (uri: vscode.Uri) => Connection | undefined,
  ) {
    this.#sidecar = sidecar;
    this.#connections = connections;
    this.#connectionOf = connectionOf;
  }

  forget(): void {
    this.#known.clear();
  }

  async provideCompletionItems(
    document: vscode.TextDocument,
    position: vscode.Position,
  ): Promise<vscode.CompletionItem[]> {
    const sql = document.getText();
    const suggest = languageOf(document) === "mongodb" ? completeMongodb : complete;
    const { start, end, items } = await suggest(
      sql,
      document.offsetAt(position),
      await this.catalog(this.#connectionOf(document.uri)),
    );
    const range = new vscode.Range(document.positionAt(start), document.positionAt(end));
    // The editor only accepts to replace something on the line of the cursor.
    if (!range.isSingleLine) {
      return [];
    }
    const quoted = /^['"`[]/.test(sql.slice(start, end));
    return items.map((suggestion, index) => {
      const { kind, label, insert, detail, from } = suggestion;
      const item = new vscode.CompletionItem(
        {
          label,
          ...(detail !== undefined && { detail: ` ${detail}` }),
          ...(from !== undefined && { description: from }),
        },
        KINDS[kind],
      );
      item.insertText = insert;
      item.range = range;
      item.filterText = quoted ? insert : label;
      item.sortText = String(index).padStart(6, "0");
      if (insert.endsWith(".")) {
        item.command = { command: "editor.action.triggerSuggest", title: "Suggest" };
      }
      return item;
    });
  }

  /** Typing never opens a connection: without one, nothing is known of the database. */
  async catalog(connection: Connection | undefined): Promise<Catalog> {
    const nothing = { syntax: STANDARD, location: [], children: () => Promise.resolve([]) };
    if (!connection || !this.#connections.isConnected(connection.id)) {
      return nothing;
    }
    try {
      const { sessionId, location } = await this.#connections.open(connection.id);
      const products = await this.#sidecar.products();
      const product = products.find(({ id }) => id === connection.driver);
      const syntax = product?.syntax ?? STANDARD;
      // No name leads out of the database.
      const alone = product?.capabilities.databases === "apart";
      const children = (path: string[]): Promise<Node[]> =>
        alone && path.length === 0 ? Promise.resolve([]) : this.#children(sessionId, path);
      return { syntax, location, children };
    } catch {
      // Running the file says why it cannot connect.
      return nothing;
    }
  }

  #children(sessionId: string, path: string[]): Promise<Node[]> {
    const key = JSON.stringify([sessionId, ...path]);
    const known = this.#known.get(key);
    if (known && known.until > Date.now()) {
      return known.nodes;
    }
    const nodes = this.#sidecar
      .request<{ nodes: Node[] }>("introspect", { sessionId, path })
      .then((reply) => reply.nodes)
      .catch(() => {
        this.#known.delete(key);
        return [];
      });
    this.#known.set(key, { nodes, until: Date.now() + KEEP_MS });
    return nodes;
  }
}
