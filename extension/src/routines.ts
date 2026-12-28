// Opens, edits and calls the procedures and functions of the tree. An edit is a file that is not
// saved yet: running it shows what would run next to the text of the server, then asks.

import * as vscode from "vscode";
import type { Connections } from "./connections.ts";
import type { Connection, Node } from "./messages.ts";
import {
  isRoutine,
  nameOf,
  question,
  type Routine as Named,
  type RoutineKind,
  scriptOf,
} from "./replacing.ts";
import type { Sidecar } from "./sidecar.ts";
import type { Element } from "./tree.ts";

const SCHEME = "rowdeo-review";

/** Its text, and what tells that it changed. */
interface Text {
  sql: string;
  state: string;
}

type Answer =
  | { type: "ready"; statements: string[]; notes: string[] }
  | { type: "same" }
  | ({ type: "changed" } & Text);

/** What a file edits. This is kept with the window. */
interface Target {
  connection: string;
  path: string[];
  kind: RoutineKind;
}

interface Review {
  target: Target;
  document: vscode.Uri;
  sql: string;
  state: string;
  statements: string[];
  notes: string[];
}

interface Services {
  sidecar: Sidecar;
  connections: Connections;
  storage: vscode.Memento;
  newQuery: (connection: Connection, sql: string) => Promise<vscode.TextDocument>;
  /** The server has another text now. */
  changed: () => void;
}

export class Routines implements vscode.TextDocumentContentProvider, vscode.Disposable {
  static readonly scheme = SCHEME;

  readonly #services: Services;
  /** By file: the text of the server that the user started from. Never written anywhere, since it
   * may hold secrets: after VS Code starts again, the user first compares. */
  readonly #bases = new Map<string, Text>();
  readonly #texts = new Map<string, string>();
  readonly #reviews = new Map<string, Review>();
  readonly #closing: vscode.Disposable;
  #count = 0;

  constructor(services: Services) {
    this.#services = services;
    this.#closing = vscode.workspace.onDidCloseTextDocument(({ uri }) => {
      const key = uri.toString();
      this.#texts.delete(key);
      this.#reviews.delete(key);
      // A file whose language changes closes too, and is open again right after.
      setTimeout(() => {
        if (!documentOf(key)) {
          this.forget(uri);
        }
      });
    });
  }

  dispose(): void {
    this.#closing.dispose();
  }

  provideTextDocumentContent(uri: vscode.Uri): string {
    return (
      this.#texts.get(uri.toString()) ?? "-- This review is over. Start it again from your text.\n"
    );
  }

  #target(uri: vscode.Uri): Target | undefined {
    return this.#services.storage.get<Target>(keyOf(uri));
  }

  isEdit(uri: vscode.Uri): boolean {
    return uri.scheme === "untitled" && this.#target(uri) !== undefined;
  }

  /** It is a query like any other from now on. */
  forget(uri: vscode.Uri): void {
    this.#bases.delete(uri.toString());
    if (this.#target(uri)) {
      void this.#services.storage.update(keyOf(uri), undefined);
    }
  }

  async edit(element: Element | undefined): Promise<void> {
    const target = targetOf(element);
    if (!target) {
      return;
    }
    const same = vscode.workspace.textDocuments.find(
      ({ uri, isClosed }) =>
        !isClosed &&
        this.isEdit(uri) &&
        JSON.stringify(this.#target(uri)) === JSON.stringify(target.id),
    );
    if (same) {
      await vscode.window.showTextDocument(same);
      return;
    }
    const text = await this.#ask<Text>("routine", target.id);
    const document = await this.#newQuery(target, text.sql);
    this.#bases.set(document.uri.toString(), text);
    await this.#services.storage.update(keyOf(document.uri), target.id);
  }

  /** Opens a statement that calls it, for the user to complete and run. */
  async call(element: Element | undefined): Promise<void> {
    const target = targetOf(element);
    if (target) {
      const { sql } = await this.#ask<{ sql: string }>("callRoutine", target.id);
      await this.#newQuery(target, sql);
    }
  }

  /** In the database of the routine. */
  async #newQuery(
    { connection, id }: { connection: Connection; id: Target },
    sql: string,
  ): Promise<vscode.TextDocument> {
    const { connections, newQuery } = this.#services;
    return newQuery(await connections.at(connection, id.path), sql);
  }

  async review(document: vscode.TextDocument): Promise<void> {
    const target = this.#target(document.uri);
    if (!target) {
      return;
    }
    const key = document.uri.toString();
    const name = nameOf(target);
    const on = this.#connection(target).name;
    const base = this.#bases.get(key);
    const sql = document.getText();
    const answer = await this.#ask<Answer>("reviewRoutine", target, {
      sql,
      state: base?.state ?? "",
    });
    if (answer.type === "same") {
      void vscode.window.showInformationMessage(`“${name}” is already like this on ${on}.`);
      return;
    }
    if (answer.type === "changed") {
      const message = base
        ? `“${name}” changed on ${on} since you opened it. Nothing was done: compare it with your text first.`
        : `Rowdeo no longer knows which version of “${name}” you started from. Compare the one on ${on} with your text first.`;
      if ((await vscode.window.showWarningMessage(message, "Compare")) === "Compare") {
        const now = this.#show(name, answer.sql);
        await vscode.commands.executeCommand(
          "vscode.diff",
          now,
          document.uri,
          `${name}: on ${on} ↔ your text`,
        );
        // The user saw it: this is what the text replaces now.
        this.#bases.set(key, { sql: answer.sql, state: answer.state });
      }
      return;
    }
    const { statements, notes } = answer;
    const right = this.#show(name, scriptOf(statements));
    this.#reviews.set(right.toString(), {
      ...{ target, document: document.uri, sql, statements, notes },
      state: base?.state ?? "",
    });
    await vscode.commands.executeCommand(
      "vscode.diff",
      this.#show(name, base?.sql ?? ""),
      right,
      `${name}: on ${on} ↔ what runs`,
    );
  }

  /** Runs what a review shows. */
  async replace(uri: vscode.Uri | undefined): Promise<void> {
    const shown = uri ?? vscode.window.activeTextEditor?.document.uri;
    const review = shown && this.#reviews.get(shown.toString());
    if (!shown || !review) {
      throw new Error("This review is over. Start it again from your text.");
    }
    const { target, sql, state, statements, notes } = review;
    const connection = this.#connection(target).name;
    const named: Named = { kind: target.kind, path: target.path, connection };
    const { message, detail, button } = question(named, notes);
    const options = { modal: true, detail };
    if ((await vscode.window.showWarningMessage(message, options, button)) !== button) {
      return;
    }
    // Whatever happens next, it runs once.
    this.#reviews.delete(shown.toString());
    const progress = {
      location: vscode.ProgressLocation.Notification,
      title: `${button}: ${nameOf(target)}…`,
    };
    try {
      const now = await vscode.window.withProgress(progress, () =>
        this.#ask<Text>("replaceRoutine", target, { sql, state, statements }),
      );
      if (this.isEdit(review.document)) {
        this.#bases.set(review.document.toString(), now);
      }
    } finally {
      this.#services.changed();
    }
    await closeTab(shown);
    void vscode.window.showInformationMessage(`Replaced “${nameOf(target)}” on ${connection}.`);
  }

  #show(name: string, text: string): vscode.Uri {
    const uri = vscode.Uri.from({
      scheme: SCHEME,
      path: `/${name.replaceAll("/", "_")}.sql`,
      query: String(++this.#count),
    });
    this.#texts.set(uri.toString(), text);
    return uri;
  }

  #connection({ connection }: Target): Connection {
    const found = this.#services.connections.get(connection);
    if (!found) {
      throw new Error("The connection of this text is not in this window any more.");
    }
    return found;
  }

  async #ask<T>(method: string, { connection, path, kind }: Target, more = {}): Promise<T> {
    const sessionId = await this.#services.connections.session(connection);
    return this.#services.sidecar.request<T>(method, { sessionId, path, kind, ...more });
  }
}

const keyOf = (uri: vscode.Uri): string => `routine:${uri.toString()}`;

const documentOf = (key: string): vscode.TextDocument | undefined =>
  vscode.workspace.textDocuments.find(({ uri }) => uri.toString() === key);

function targetOf(
  element: Element | undefined,
): { connection: Connection; id: Target } | undefined {
  if (element?.type !== "node" || !isRoutine(element.node.kind)) {
    return undefined;
  }
  const { connection, path, node } = element;
  return { connection, id: { connection: connection.id, path, kind: kindOf(node) } };
}

const kindOf = ({ kind }: Node): RoutineKind => (kind === "procedure" ? kind : "function");

async function closeTab(uri: vscode.Uri): Promise<void> {
  const tabs = vscode.window.tabGroups.all.flatMap((group) => group.tabs);
  const shown = tabs.filter(
    ({ input }) =>
      input instanceof vscode.TabInputTextDiff && input.modified.toString() === uri.toString(),
  );
  await vscode.window.tabGroups.close(shown);
}
