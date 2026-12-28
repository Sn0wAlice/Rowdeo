// Goes to where a name of a query file is defined. For a table or a view, that is a document that
// cannot be edited, with the statements that make it. Procedures and functions open there too.

import * as vscode from "vscode";
import { define } from "./complete.ts";
import { defineMongodb } from "./completeMongodb.ts";
import type { Completion } from "./completion.ts";
import type { Connections } from "./connections.ts";
import { languageOf } from "./languages.ts";
import type { Connection, Node } from "./messages.ts";
import type { Sidecar } from "./sidecar.ts";

const SCHEME = "rowdeo-definition";

interface Target {
  connection: string;
  path: string[];
  /** Of a procedure or a function. */
  kind?: Node["kind"];
}

/** The connection of a document that this opened. */
export function connectionBehind(uri: vscode.Uri): string | undefined {
  return uri.scheme === SCHEME ? (JSON.parse(uri.query) as Target).connection : undefined;
}

/** It shows the text of a procedure or a function. */
export const isRoutineText = (uri: vscode.Uri): boolean =>
  uri.scheme === SCHEME && (JSON.parse(uri.query) as Target).kind !== undefined;

export class Definitions
  implements vscode.DefinitionProvider, vscode.TextDocumentContentProvider, vscode.Disposable
{
  static readonly scheme = SCHEME;

  readonly #sidecar: Sidecar;
  readonly #connections: Connections;
  readonly #completion: Completion;
  readonly #connectionOf: (uri: vscode.Uri) => Connection | undefined;
  readonly #changed = new vscode.EventEmitter<vscode.Uri>();
  readonly onDidChange = this.#changed.event;

  constructor(
    sidecar: Sidecar,
    connections: Connections,
    completion: Completion,
    connectionOf: (uri: vscode.Uri) => Connection | undefined,
  ) {
    this.#sidecar = sidecar;
    this.#connections = connections;
    this.#completion = completion;
    this.#connectionOf = connectionOf;
  }

  dispose(): void {
    this.#changed.dispose();
  }

  async provideDefinition(
    document: vscode.TextDocument,
    position: vscode.Position,
  ): Promise<vscode.Location | undefined> {
    const connection = this.#connectionOf(document.uri);
    const isMongodb = languageOf(document) === "mongodb";
    const found = await (isMongodb ? defineMongodb : define)(
      document.getText(),
      document.offsetAt(position),
      await this.#completion.catalog(connection),
    );
    if (!found) {
      return undefined;
    }
    if ("start" in found) {
      const [start, end] = [found.start, found.end].map((at) => document.positionAt(at));
      return start && end && new vscode.Location(document.uri, new vscode.Range(start, end));
    }
    if (!connection) {
      return undefined;
    }
    const { path } = found;
    const target: Target = { connection: connection.id, path };
    const uri = vscode.Uri.from({
      scheme: SCHEME,
      path: `/${(path.at(-1) ?? "").replaceAll("/", "_")}.${isMongodb ? "mongo" : "sql"}`,
      query: JSON.stringify(target),
    });
    if ((await this.#read(target)) === undefined) {
      return undefined;
    }
    // One that is already open may be out of date.
    this.#changed.fire(uri);
    return new vscode.Location(uri, new vscode.Position(0, 0));
  }

  /** Shows the text of a procedure or a function. */
  async show(connection: Connection, path: string[], kind: Node["kind"]): Promise<void> {
    const target: Target = { connection: connection.id, path, kind };
    const uri = vscode.Uri.from({
      scheme: SCHEME,
      path: `/${(path.at(-1) ?? "").replaceAll("/", "_")}.sql`,
      query: JSON.stringify(target),
    });
    // Otherwise the document would ask to connect.
    await this.#connections.session(connection.id);
    this.#changed.fire(uri);
    await vscode.window.showTextDocument(uri, { preview: true });
  }

  async provideTextDocumentContent(uri: vscode.Uri): Promise<string> {
    const target = JSON.parse(uri.query) as Target;
    const comment = uri.path.endsWith(".mongo") ? "//" : "--";
    // VS Code opens its tabs again when it starts: that is no reason to connect.
    return this.#connections.isConnected(target.connection)
      ? ((await this.#read(target, comment)) ??
          `${comment} This is not in the database any more.\n`)
      : `${comment} Connect to this database, then go to the definition again.\n`;
  }

  /** `undefined` when there is none. An error is the text of the document, or nobody would see it. */
  async #read({ connection, path, kind }: Target, comment = "--"): Promise<string | undefined> {
    try {
      const { sessionId } = await this.#connections.open(connection);
      const { sql } = await this.#sidecar.request<{ sql: string | null }>(
        kind ? "routine" : "definition",
        { sessionId, path, kind },
      );
      return sql ?? undefined;
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      return message.replaceAll(/^/gm, `${comment} `) + "\n";
    }
  }
}
