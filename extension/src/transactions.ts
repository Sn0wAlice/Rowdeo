import * as vscode from "vscode";
import { isPartOf, savedPart } from "./account.ts";
import { manualKey } from "./byTable.ts";
import type { Connections } from "./connections.ts";
import { showError } from "./form.ts";
import { describe, epilogue, shownOf, type Marks, type Open } from "./manual.ts";
import type { Connection } from "./messages.ts";
import type { Sidecar } from "./sidecar.ts";

const MARKS = "transactions";

/**
 * The connections whose auto-commit is off, and their open transactions: one for each database where
 * something runs.
 */
export class Transactions {
  readonly #sidecar: Sidecar;
  readonly #connections: Connections;
  readonly #settings: vscode.Memento;
  readonly #workspace: vscode.Memento;
  /** The file on screen. */
  readonly #current: () => Connection | undefined;
  /** By connection. */
  readonly #open = new Map<string, Open>();
  readonly #committing = new Set<string>();
  /** Products that can keep a transaction open. */
  #able: Set<string> | undefined;
  readonly #mode = item("rowdeo.transaction", "Rowdeo Transaction", 99);
  readonly #commit = item("rowdeo.commit", "Rowdeo Commit", 98);
  readonly #rollback = item("rowdeo.rollback", "Rowdeo Roll Back", 97);

  constructor(
    sidecar: Sidecar,
    connections: Connections,
    { globalState, workspaceState, subscriptions }: vscode.ExtensionContext,
    current: () => Connection | undefined,
  ) {
    this.#sidecar = sidecar;
    this.#connections = connections;
    this.#settings = globalState;
    this.#workspace = workspaceState;
    this.#current = current;
    this.#commit.text = "$(check) Commit";
    this.#commit.command = "rowdeo.commit";
    this.#rollback.text = "$(discard) Roll Back";
    this.#rollback.command = "rowdeo.rollback";
    subscriptions.push(this.#mode, this.#commit, this.#rollback);
    connections.mayClose = (id) => this.settle(id);
    connections.onDidChange(() => {
      for (const id of this.#open.keys()) {
        if (!connections.isConnected(id)) {
          this.#open.delete(id);
        }
      }
      this.#changed();
    });
    this.#tellLost("its window closed");
  }

  /** Nothing is saved before a commit. A read-only connection has nothing to save. */
  isManual({ id, readOnly }: Connection): boolean {
    return !readOnly && this.#settings.get(manualKey(savedPart(id)), false);
  }

  isOpen(id: string): boolean {
    return this.#open.has(id);
  }

  /** A run starts with auto-commit off: it opens a transaction, unless there is one. */
  started({ id, name }: Connection): void {
    this.#open.set(id, { connection: id, name, state: "open" });
    this.#changed();
  }

  /** Asks the sidecar what a run left open. */
  async refresh({ id, name }: Connection): Promise<void> {
    let state = "none";
    if (this.#connections.isConnected(id)) {
      const sessionId = await this.#connections.session(id);
      ({ state } = await this.#sidecar.request<{ state: string }>("transaction", { sessionId }));
    }
    if (state === "none") {
      this.#open.delete(id);
    } else {
      this.#open.set(id, { connection: id, name, state: state === "failed" ? "failed" : "open" });
    }
    this.#changed();
  }

  /** Commits or rolls back the transaction that the status bar shows. */
  async endShown(commit: boolean): Promise<void> {
    const shown = shownOf([...this.#open.values()], this.#current()?.id);
    if (shown) {
      await this.#end(shown, commit);
    }
  }

  /** For the whole connection, whatever the database. */
  async toggle(connection: Connection): Promise<void> {
    const saved = savedPart(connection.id);
    if (this.isManual(connection)) {
      if (await this.settle(saved)) {
        await this.#settings.update(manualKey(saved), undefined);
      }
    } else if (connection.readOnly) {
      throw new Error(`${connection.name} is read-only: there is nothing to commit.`);
    } else if (await this.#isAble(connection)) {
      await this.#settings.update(manualKey(saved), true);
    } else {
      throw new Error(`Rowdeo cannot keep a transaction open on ${connection.name}.`);
    }
    this.#changed();
  }

  /** Before a connection closes, asks what to do with its transactions. False to keep it open. */
  async settle(id: string): Promise<boolean> {
    for (const open of [...this.#open.values()]) {
      if (isPartOf(open.connection, id) && !(await this.#settle(open))) {
        return false;
      }
    }
    return true;
  }

  async #settle(open: Open): Promise<boolean> {
    const failed = open.state === "failed";
    const answer = await vscode.window.showWarningMessage(
      `A transaction is ${failed ? "waiting for a rollback" : "open"} on ${open.name}.`,
      {
        modal: true,
        detail: failed
          ? "It failed: nothing of it can be saved."
          : "What it changed is not saved yet.",
      },
      ...(failed ? [] : ["Commit"]),
      "Roll Back",
    );
    if (answer === undefined) {
      return false;
    }
    await this.#end(open, answer === "Commit");
    return !this.#open.has(open.connection);
  }

  /** The sidecar died. To call before its sessions are forgotten. */
  crashed(): void {
    this.#tellLost("Rowdeo's database process stopped");
    this.#open.clear();
    this.#changed();
  }

  /** The status bar, for the file on screen. An open transaction shows whatever the file. */
  show(): void {
    const connection = this.#current();
    const open = [...this.#open.values()];
    const shown = shownOf(open, connection?.id);
    void vscode.commands.executeCommand("setContext", "rowdeo.transaction", shown?.state);
    this.#commit.hide();
    this.#rollback.hide();
    if (shown) {
      const { text, tooltip } = describe(shown, open.length, connection?.id);
      this.#mode.text = text;
      this.#mode.tooltip = tooltip;
      this.#mode.command = undefined;
      const failed = shown.state === "failed";
      this.#mode.backgroundColor = new vscode.ThemeColor(
        `statusBarItem.${failed ? "error" : "warning"}Background`,
      );
      this.#mode.show();
      this.#commit.tooltip = `Save what the transaction changed on ${shown.name}`;
      this.#rollback.tooltip = `Undo what the transaction changed on ${shown.name}`;
      if (!failed) {
        this.#commit.show();
      }
      this.#rollback.show();
      return;
    }
    const manual = connection !== undefined && this.isManual(connection);
    if (!connection || connection.readOnly || (!manual && !this.#able?.has(connection.driver))) {
      this.#mode.hide();
      // Known once the connection opens: the status bar alone starts nothing.
      if (connection && !this.#able && this.#connections.isConnected(connection.id)) {
        this.#isAble(connection).then(() => {
          this.show();
        }, showError);
      }
      return;
    }
    this.#mode.text = manual ? "$(git-commit) Manual commit" : "Auto-commit";
    this.#mode.tooltip = manual
      ? `The next query on ${connection.name} opens a transaction, and nothing is saved before you commit. Click to turn auto-commit on.`
      : `Each statement on ${connection.name} is saved as soon as it runs. Click to turn auto-commit off.`;
    this.#mode.command = "rowdeo.toggleAutoCommit";
    this.#mode.backgroundColor = undefined;
    this.#mode.show();
  }

  async #isAble({ driver }: Connection): Promise<boolean> {
    const products = await this.#connections.products();
    const able = products.filter(({ capabilities }) => capabilities.transactions);
    this.#able = new Set(able.map(({ id }) => id));
    return this.#able.has(driver);
  }

  async #end({ connection: id, name }: Open, commit: boolean): Promise<void> {
    if (this.#committing.has(id)) {
      return;
    }
    const sessionId = await this.#connections.session(id);
    if (commit) {
      this.#committing.add(id);
      this.#mark();
    }
    try {
      await this.#sidecar.request("endTransaction", { sessionId, commit });
      this.#open.delete(id);
      const done = commit ? "$(check) Committed on" : "$(discard) Rolled back on";
      vscode.window.setStatusBarMessage(`${done} ${name}`, 5000);
    } catch (error) {
      showError(error);
      const connection = this.#connections.get(id);
      if (connection) {
        await this.refresh(connection);
      }
    } finally {
      this.#committing.delete(id);
      this.#changed();
    }
  }

  #changed(): void {
    this.#mark();
    this.show();
  }

  /** Nobody can be asked when a window closes: the next one tells. */
  #mark(): void {
    const marks: Marks = {};
    for (const { connection, name } of this.#open.values()) {
      marks[name] = this.#committing.has(connection) ? "committing" : "open";
    }
    const next = this.#open.size > 0 ? marks : undefined;
    if (JSON.stringify(next) !== JSON.stringify(this.#workspace.get(MARKS))) {
      void this.#workspace.update(MARKS, next);
    }
  }

  #tellLost(why: string): void {
    for (const message of epilogue(this.#workspace.get<Marks>(MARKS, {}), why)) {
      void vscode.window.showWarningMessage(message);
    }
    void this.#workspace.update(MARKS, undefined);
  }
}

function item(id: string, name: string, priority: number): vscode.StatusBarItem {
  const item = vscode.window.createStatusBarItem(id, vscode.StatusBarAlignment.Right, priority);
  item.name = name;
  return item;
}
