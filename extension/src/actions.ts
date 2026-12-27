// Renames, empties and drops the tables and views of the tree, and writes scripts from them.

import * as vscode from "vscode";
import { done, nameOf, question, type Subject, titleOf } from "./asking.ts";
import type { Connections } from "./connections.ts";
import type { Action, ActionReview } from "./messages.ts";
import type { Sidecar } from "./sidecar.ts";
import type { Element } from "./tree.ts";

type NodeElement = Extract<Element, { type: "node" }>;

export class TableActions {
  readonly #sidecar: Sidecar;
  readonly #connections: Connections;
  readonly #changed: () => void;

  constructor(sidecar: Sidecar, connections: Connections, changed: () => void) {
    this.#sidecar = sidecar;
    this.#connections = connections;
    this.#changed = changed;
  }

  async start(type: Action["type"], element: NodeElement): Promise<void> {
    const { connection, path, node } = element;
    const subject: Subject = {
      kind: node.kind,
      path,
      detail: node.detail,
      connection: connection.name,
      language: await this.#sidecar.language(connection.driver),
    };
    const action = type === "rename" ? await askName(subject) : { type };
    if (!action) {
      return;
    }
    const sessionId = await this.#connections.session(connection.id);
    const what = { sessionId, path, kind: node.kind, action };
    const review = await this.#sidecar.request<ActionReview>("reviewAction", what);
    const { message, detail, button } = question(action, subject, review);
    const options = { modal: true, detail };
    if ((await vscode.window.showWarningMessage(message, options, button)) !== button) {
      return;
    }
    const { sql, state } = review;
    const progress = {
      location: vscode.ProgressLocation.Notification,
      title: `${titleOf(type, subject)}: ${nameOf(subject)}…`,
    };
    try {
      await vscode.window.withProgress(progress, () =>
        this.#sidecar.request("act", { ...what, sql, state }),
      );
    } finally {
      // Also after an error: the tree may be what was out of date.
      this.#changed();
    }
    void vscode.window.showInformationMessage(done(action, subject));
  }

  /** The text of the script that the user picks. */
  async script({ connection, path, node }: NodeElement): Promise<string | undefined> {
    const sessionId = await this.#connections.session(connection.id);
    const { scripts } = await this.#sidecar.request<{ scripts: { name: string; sql: string }[] }>(
      "scripts",
      { sessionId, path, kind: node.kind },
    );
    const [only] = scripts;
    if (!only) {
      throw new Error(`The database does not say how “${node.name}” was made.`);
    }
    if (scripts.length === 1) {
      return only.sql;
    }
    const items = scripts.map(({ name, sql }) => ({ label: name, sql }));
    const title = `Generate a script for “${node.name}”`;
    const placeHolder = "It opens in an editor, and nothing runs";
    return (await vscode.window.showQuickPick(items, { title, placeHolder }))?.sql;
  }
}

async function askName(subject: Subject): Promise<Action | undefined> {
  const old = nameOf(subject);
  const name = await vscode.window.showInputBox({
    title: titleOf("rename", subject),
    prompt: `New name of “${old}”. You review the statement before it runs.`,
    value: old,
    validateInput: (text) => {
      if (text.trim() === "") {
        return "Give it a name.";
      }
      return text === old
        ? { message: "This is its name now.", severity: vscode.InputBoxValidationSeverity.Info }
        : undefined;
    },
  });
  return name === undefined || name === old ? undefined : { type: "rename", name };
}
