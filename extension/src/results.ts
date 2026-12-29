import { randomUUID } from "node:crypto";
import * as vscode from "vscode";
import type { Connections } from "./connections.ts";
import { copyAs, rowPlaces, rowsJson, setFocus } from "./copy.ts";
import { chooseFormat } from "./chooseFormat.ts";
import { exportHeld } from "./export.ts";
import type { Ended } from "./historyView.ts";
import { errorMessage, showError } from "./form.ts";
import { chooseButtons, chooseColumn, gridButtons, onButtons } from "./gridTools.ts";
import { prepare, type Script } from "./launch.ts";
import type {
  Batch,
  Connection,
  FromResults,
  GridCommand,
  Statement,
  ToResults,
} from "./messages.ts";
import { openLink } from "./openLink.ts";
import { SidecarError, type Sidecar } from "./sidecar.ts";
import type { Transactions } from "./transactions.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";

/** Upper bound of a batch; the sidecar also bounds its size. */
const BATCH_ROWS = 5000;

interface Run {
  queryId: string;
  /** The sidecar knows the query: there is something to cancel. */
  sent: boolean;
  /** `undefined` for rows that were combined. */
  source: Script | undefined;
  statements: Statement[];
  /** The connection, when its auto-commit is off. */
  manual: Connection | undefined;
  /** Something else is in its transaction. */
  joined: boolean;
  /** Closes the question on screen. */
  stop: AbortController;
  /** For the history: told once, when it is over. */
  ended: ((ended: Ended) => void) | undefined;
  rows: number | null;
  affected: number | null;
  /** Spent waiting for the server, and since when it is waited for. */
  ms: number;
  since: number | undefined;
}

/** What the rows of a run come from. */
interface From {
  name: string;
  /** Id of a `Product`. */
  product: string;
  readOnly: boolean;
  last: { connection: Connection; source: Script } | undefined;
}

/** The results view of the bottom panel: one run at a time. */
export class ResultsView implements vscode.WebviewViewProvider {
  static readonly id = "rowdeo.results";

  readonly #extensionUri: vscode.Uri;
  readonly #sidecar: Sidecar;
  readonly #connections: Connections;
  readonly #transactions: Transactions;
  readonly #askGrid = (type: GridCommand): void => {
    this.#post({ type });
  };
  #view: vscode.WebviewView | undefined;
  #ready = Promise.withResolvers<undefined>();
  #run: Run | undefined;
  /** Who waits for the rows of an export. */
  #taken: ((rows: string | null | undefined) => void) | undefined;
  /** What gave the rows on screen. */
  #last: { connection: Connection; source: Script } | undefined;
  readonly #compare: (connection: Connection, sql: string) => Promise<void>;
  readonly #started: (connection: Connection, sql: string) => (ended: Ended) => void;
  /** Id of the `Product` that the rows on screen come from. */
  #product = "";

  constructor(
    extensionUri: vscode.Uri,
    sidecar: Sidecar,
    connections: Connections,
    transactions: Transactions,
    compare: (connection: Connection, sql: string) => Promise<void>,
    started: (connection: Connection, sql: string) => (ended: Ended) => void,
  ) {
    this.#started = started;
    this.#compare = compare;
    this.#extensionUri = extensionUri;
    this.#sidecar = sidecar;
    this.#connections = connections;
    this.#transactions = transactions;
  }

  resolveWebviewView(view: vscode.WebviewView): void {
    const root = webviewRoot(this.#extensionUri);
    this.#view = view;
    view.webview.options = { enableScripts: true, localResourceRoots: [root] };
    view.webview.onDidReceiveMessage(async (message: FromResults) => {
      if (message.type === "ready") {
        this.#post(gridButtons());
        this.#ready.resolve(undefined);
      } else if (message.type === "fetch") {
        await this.#fetch();
      } else if (message.type === "goTo") {
        await this.#goTo(message.line).catch(showError);
      } else if (message.type === "newQuery") {
        await vscode.commands.executeCommand("rowdeo.newQuery");
      } else if (message.type === "focus") {
        setFocus(this.#askGrid, message.focused);
      } else if (message.type === "compare") {
        if (this.#last) {
          await this.#compare(this.#last.connection, this.#last.source.sql).catch(showError);
        }
      } else if (message.type === "exportRows") {
        this.#taken?.(message.rows);
      } else if (message.type === "export") {
        const next = (): Promise<string | null | undefined> =>
          new Promise((resolve) => {
            this.#taken = resolve;
            if (this.#view) {
              this.#post({ type: "exportNext" });
            } else {
              resolve(undefined);
            }
          });
        const { columns, count } = message;
        await exportHeld(this.#sidecar, this.#product, columns, count, next).catch(showError);
        this.#post({ type: "exportEnd" });
      } else if (message.type === "format") {
        const formatted = await chooseFormat(message, () => {
          view.show(false);
        });
        if (formatted) {
          this.#post(formatted);
        }
      } else if (message.type === "goToColumn") {
        const answer = await chooseColumn(message, () => {
          view.show(false);
        });
        if (answer) {
          this.#post(answer);
        }
      } else if (message.type === "chooseButtons") {
        await chooseButtons().catch(showError);
      } else if (message.type === "openLink") {
        await openLink(message.url).catch(showError);
      } else if (message.type === "json") {
        this.#post(await rowsJson(this.#sidecar, this.#product, message));
      } else if (message.type === "places") {
        this.#post(await rowPlaces(this.#sidecar, this.#product, message));
      } else if (message.type === "copyAs" || message.type === "copyRefused") {
        await copyAs(this.#sidecar, this.#product, message, () => {
          view.show(false);
        }).catch(showError);
      } else {
        await this.askCancel();
      }
    });
    const buttons = onButtons((message) => {
      this.#post(message);
    });
    view.onDidDispose(() => {
      buttons.dispose();
      this.#view = undefined;
      this.#taken?.(undefined);
      setFocus(this.#askGrid, false);
      this.#ready = Promise.withResolvers();
      void this.cancel();
    });
    view.webview.html = webviewHtml(view.webview, root, "grid");
  }

  /** Makes room for new rows. Undefined when the user keeps those that are coming. */
  async #begin(queryId: string, from: From): Promise<Run | undefined> {
    if (this.#run) {
      const replace = "Cancel It and Run";
      const loses = this.#run.manual !== undefined && this.#run.sent;
      const question = loses
        ? "Rowdeo is still running a query. Cancelling it rolls back its whole transaction."
        : "Rowdeo is still running a query.";
      if ((await vscode.window.showWarningMessage(question, replace)) !== replace) {
        return undefined;
      }
      await this.cancel();
    }
    const stop = new AbortController();
    const { connection, source } = from.last ?? {};
    const manual = connection && this.#transactions.isManual(connection) ? connection : undefined;
    const run: Run = {
      ...{ queryId, sent: false, source, stop, manual },
      ...{ statements: [], joined: false, ended: undefined },
      ...{ rows: null, affected: null, ms: 0, since: undefined },
    };
    this.#run = run;
    if (this.#view) {
      this.#view.show(true);
    } else {
      await vscode.commands.executeCommand(`${ResultsView.id}.focus`, { preserveFocus: true });
    }
    await this.#ready.promise;
    this.#product = from.product;
    this.#last = from.last;
    this.#post({
      type: "start",
      connection: from.name,
      colour: from.last?.connection.colour ?? null,
      readOnly: from.readOnly,
      compares: from.last !== undefined,
      maxRows: vscode.workspace.getConfiguration("rowdeo").get("results.maxRows", 1_000_000),
    });
    return run;
  }

  /** Shows the rows of a query that is open already, and that Rowdeo made itself. */
  async take(queryId: string, name: string): Promise<void> {
    const from = { name, product: "duckdb", readOnly: true, last: undefined };
    const run = await this.#begin(queryId, from);
    if (!run || this.#run !== run) {
      await this.#sidecar.request("cancel", { queryId });
      return;
    }
    run.sent = true;
    const statement: Statement = { line: 1, text: name, warning: null, counts: false };
    this.#post({ type: "script", statements: [statement] });
    this.#post({ type: "opened" });
  }

  async run(connection: Connection, source: Script): Promise<void> {
    const { name, driver, readOnly } = connection;
    const from = { name, product: driver, readOnly, last: { connection, source } };
    const run = await this.#begin(randomUUID(), from);
    if (!run) {
      return;
    }
    const { stop } = run;
    try {
      const [sidecar, connections] = [this.#sidecar, this.#connections];
      const launch = await prepare(sidecar, connections, connection, source, stop.signal);
      if (this.#run !== run) {
        return;
      }
      if (!launch) {
        await this.cancel();
        return;
      }
      const sessionId = await connections.session(connection.id);
      if (this.#run !== run) {
        return;
      }
      this.#post({ type: "script", statements: launch.statements });
      const { parameters } = launch;
      const { queryId } = run;
      const manualCommit = run.manual !== undefined;
      const query = { sessionId, queryId, sql: source.sql, parameters, manualCommit };
      run.sent = true;
      run.statements = launch.statements;
      if (manualCommit) {
        run.joined = this.#transactions.isOpen(connection.id);
        this.#transactions.started(connection);
      }
      run.ended = this.#started(connection, source.sql);
      await this.#timed(run, sidecar.request("query", query));
      if (this.#run === run) {
        // From here the webview asks for each batch, when it has room for it.
        this.#post({ type: "opened" });
      }
    } catch (error) {
      this.#fail(run, error);
    }
  }

  /** Cancelling closes the connection of the run, and its transaction goes with it. */
  async askCancel(): Promise<void> {
    const run = this.#run;
    if (run?.manual && run.joined) {
      const cancel = "Cancel and Roll Back";
      const answer = await vscode.window.showWarningMessage(
        "Cancel this query and roll back the open transaction?",
        {
          modal: true,
          detail: `What you ran before in the transaction on ${run.manual.name} is undone too.`,
        },
        cancel,
      );
      if (answer !== cancel || this.#run !== run) {
        return;
      }
    }
    await this.cancel();
  }

  async cancel(): Promise<void> {
    const run = this.#run;
    if (!run) {
      return;
    }
    this.#run = undefined;
    run.stop.abort();
    this.#post({ type: "cancelled" });
    this.#tell(run, "cancelled");
    if (run.sent) {
      try {
        const { queryId } = run;
        const { cancelled } = await this.#sidecar.request<{ cancelled: boolean }>("cancel", {
          queryId,
        });
        if (cancelled && run.manual) {
          void vscode.window.showInformationMessage(
            `Query cancelled: its transaction on ${run.manual.name} was rolled back.`,
          );
        }
      } catch (error) {
        void vscode.window.showErrorMessage(
          `Rowdeo could not cancel the query: ${errorMessage(error)}`,
        );
      }
      // Before another run starts.
      await this.#over(run);
    }
  }

  async #fetch(): Promise<void> {
    const run = this.#run;
    if (!run) {
      return;
    }
    try {
      const params = { queryId: run.queryId, maxRows: BATCH_ROWS };
      const batch = await this.#timed(run, this.#sidecar.request<Batch>("fetch", params));
      if (this.#run !== run) {
        return;
      }
      if (batch.columns?.length || batch.rows.length > 0) {
        run.rows = (run.rows ?? 0) + batch.rows.length;
      }
      // PostgreSQL also counts 0 rows for a SET or a CREATE.
      if (batch.affected || (batch.affected === 0 && run.statements[batch.statement]?.counts)) {
        run.affected = (run.affected ?? 0) + batch.affected;
      }
      if (batch.done) {
        this.#run = undefined;
        this.#tell(run, "done");
        void this.#over(run);
      }
      if (batch.transactionEnded && run.manual) {
        const line = run.statements[batch.statement]?.line ?? 1;
        void vscode.window.showWarningMessage(
          `Line ${String(line)} ended the transaction on ${run.manual.name}: it can no longer be rolled back, nor what ran before it.`,
        );
      }
      const rows = JSON.stringify(batch.rows);
      this.#post({ type: "batch", ...batch, rows, count: batch.rows.length });
    } catch (error) {
      this.#fail(run, error);
    }
  }

  #fail(run: Run, error: unknown): void {
    if (this.#run !== run) {
      return;
    }
    this.#run = undefined;
    void this.#over(run);
    // The connection was closed or edited meanwhile.
    const cancelled = error instanceof SidecarError && error.kind === "cancelled";
    this.#tell(run, cancelled ? "cancelled" : "failed");
    const line = error instanceof SidecarError ? error.line : undefined;
    this.#post(
      cancelled
        ? { type: "cancelled" }
        : {
            type: "error",
            message: errorMessage(error),
            line: line === undefined || !run.source?.uri ? null : line + run.source.linesBefore,
          },
    );
  }

  /** What the user takes to look at the rows does not count. */
  async #timed<T>(run: Run, request: Promise<T>): Promise<T> {
    run.since = performance.now();
    try {
      return await request;
    } finally {
      run.ms += performance.now() - run.since;
      run.since = undefined;
    }
  }

  #tell({ ended, ms, since, rows, affected }: Run, end: Ended["end"]): void {
    const waited = since === undefined ? 0 : performance.now() - since;
    ended?.({ ms: ms + waited, end, rows, affected });
  }

  /** Whatever happened, the sidecar knows what is still open. */
  async #over({ sent, manual }: Run): Promise<void> {
    if (sent && manual) {
      await this.#transactions.refresh(manual).catch(showError);
    }
  }

  /** The text may have changed since it ran: VS Code keeps to the lines that exist. */
  async #goTo(line: number): Promise<void> {
    if (this.#last?.source.uri) {
      const start = new vscode.Position(line - 1, 0);
      const selection = new vscode.Range(start, start);
      await vscode.window.showTextDocument(this.#last.source.uri, { selection });
    }
  }

  #post(message: ToResults): void {
    void this.#view?.webview.postMessage(message);
  }
}
