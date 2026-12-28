import * as vscode from "vscode";
import { keptId } from "./account.ts";
import type { Connections } from "./connections.ts";
import { errorMessage } from "./form.ts";
import {
  byDay,
  firstLine,
  outcome,
  type Day,
  type History,
  type Ran,
  type Remembered,
} from "./history.ts";
import type { Connection } from "./messages.ts";
import type { Kept } from "./shelf.ts";
import type { Sidecar } from "./sidecar.ts";
import { watchShelf } from "./watchShelf.ts";

export const SETTING = "history.enabled";

/** What the results view says about a run that is over. */
export type Ended = Pick<Ran, "ms" | "end" | "rows" | "affected">;

interface Running {
  connection: Connection;
  sql: string;
  at: number;
}

export type HistoryItem =
  | { type: "running"; running: Running }
  | { type: "day"; day: Day<Kept<Ran>> }
  | { type: "run"; run: Kept<Ran> };

const { None, Collapsed, Expanded } = vscode.TreeItemCollapsibleState;
const ICONS = { done: "check", failed: "error", cancelled: "circle-slash" };
/** Of a query, in a tooltip. */
const SHOWN = 2000;

/** The view with what runs and what ran. */
export class HistoryView implements vscode.TreeDataProvider<HistoryItem>, vscode.Disposable {
  readonly #sidecar: Sidecar;
  readonly #connections: Connections;
  readonly #history: History;
  readonly #changed = new vscode.EventEmitter<void>();
  readonly onDidChangeTreeData = this.#changed.event;
  readonly #view: vscode.TreeView<HistoryItem>;
  readonly #others: vscode.Disposable;
  readonly #running = new Set<Running>();
  #problem: string | undefined;

  constructor(sidecar: Sidecar, connections: Connections, history: History) {
    this.#sidecar = sidecar;
    this.#connections = connections;
    this.#history = history;
    this.#view = vscode.window.createTreeView("rowdeo.history", { treeDataProvider: this });
    const refresh = (): void => void this.#refresh();
    this.#others = vscode.Disposable.from(
      watchShelf(history.folder, refresh),
      connections.onDidChange(refresh),
      vscode.workspace.onDidChangeConfiguration((event) => {
        if (event.affectsConfiguration(`rowdeo.${SETTING}`)) {
          refresh();
        }
      }),
    );
    refresh();
  }

  dispose(): void {
    this.#others.dispose();
    this.#view.dispose();
    this.#changed.dispose();
  }

  /** Something runs. What comes back is to be called when it is over. */
  started(connection: Connection, sql: string): (ended: Ended) => void {
    const running = { connection, sql, at: Date.now() };
    this.#running.add(running);
    this.#changed.fire();
    return (ended) => {
      this.#running.delete(running);
      void this.#keep(running, ended);
    };
  }

  async #keep({ connection, sql, at }: Running, ended: Ended): Promise<void> {
    try {
      if (isOn()) {
        // Nothing is written before the sidecar has taken out what looks like a secret.
        const params = { product: connection.driver, sql };
        const { text, whole } = await this.#sidecar.request<Remembered>("remember", params);
        // It may have been deleted, or the history turned off, meanwhile.
        if (isOn() && this.#connections.get(connection.id)) {
          await this.#history.add({ connection: keptId(connection), at, text, whole, ...ended });
        }
      }
      this.#problem = undefined;
    } catch (error) {
      this.#problem = `The last run was not kept: ${errorMessage(error)}`;
    }
    await this.#refresh();
  }

  async clear(): Promise<void> {
    const clear = "Clear History";
    const answer = await vscode.window.showWarningMessage(
      "Clear the history of every connection?",
      { modal: true, detail: "The library and the databases are not touched." },
      clear,
    );
    if (answer === clear) {
      await this.#history.clear();
      await this.#refresh();
    }
  }

  async remove(id: string): Promise<void> {
    await this.#history.remove(id);
    await this.#refresh();
  }

  async #refresh(): Promise<void> {
    const empty = await this.#history.isEmpty();
    this.#view.message = this.#problem ?? messageOf(isOn(), empty);
    void vscode.commands.executeCommand("setContext", "rowdeo.hasHistory", !empty);
    this.#changed.fire();
  }

  async getChildren(item?: HistoryItem): Promise<HistoryItem[]> {
    if (item) {
      return item.type === "day" ? item.day.runs.map((run) => ({ type: "run", run })) : [];
    }
    const running = [...this.#running].map((one) => ({ type: "running" as const, running: one }));
    const days = byDay(await this.#history.list(), Date.now());
    return [...running, ...days.map((day) => ({ type: "day" as const, day }))];
  }

  getTreeItem(item: HistoryItem): vscode.TreeItem {
    if (item.type === "day") {
      const { at, label, runs } = item.day;
      const row = new vscode.TreeItem(label, label === "Today" ? Expanded : Collapsed);
      row.id = `day:${String(at)}`;
      row.description = String(runs.length);
      return row;
    }
    if (item.type === "running") {
      const { connection, sql } = item.running;
      const row = new vscode.TreeItem(firstLine(sql), None);
      row.iconPath = new vscode.ThemeIcon("loading~spin");
      row.description = `Running · ${connection.name}`;
      row.tooltip = `Running on ${connection.name}\n\n${sql.slice(0, SHOWN)}`;
      row.contextValue = "running";
      return row;
    }
    const { run } = item;
    const connection = this.#connections.get(run.connection)?.name ?? "Unknown connection";
    const row = new vscode.TreeItem(firstLine(run.text), None);
    row.id = run.id;
    row.iconPath = new vscode.ThemeIcon(ICONS[run.end]);
    row.description = [outcome(run), ...(run.whole ? [] : ["not all kept"]), connection].join(
      " · ",
    );
    row.contextValue = run.whole ? "run:whole" : "run:part";
    const when = new Date(run.at).toLocaleString("en-US", {
      dateStyle: "medium",
      timeStyle: "medium",
    });
    row.tooltip = [
      `${outcome(run)}, on ${connection}\n${when}`,
      ...(run.whole ? [] : ["Not all of it was kept, so it cannot run again from here."]),
      run.text.slice(0, SHOWN),
    ].join("\n\n");
    row.command = { command: "rowdeo.openRun", title: "Open in Editor", arguments: [item] };
    return row;
  }
}

const isOn = (): boolean => vscode.workspace.getConfiguration("rowdeo").get(SETTING, true);

function messageOf(on: boolean, empty: boolean): string {
  if (!on) {
    return empty
      ? "The history is off: new runs are not kept."
      : "The history is off: new runs are not kept. Those below stay until you clear them.";
  }
  return empty
    ? "The queries you run show up here. They stay on this computer, and the gear above turns this off."
    : "Kept on this computer only. The gear above turns this off.";
}
