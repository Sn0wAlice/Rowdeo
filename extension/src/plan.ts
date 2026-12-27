import { randomUUID } from "node:crypto";
import * as vscode from "vscode";
import { errorMessage } from "./form.ts";
import { askParameters, type Launch, type Source } from "./launch.ts";
import type { Connection, FromPlan, Plan, Product, ToPlan } from "./messages.ts";
import { SidecarError } from "./sidecar.ts";
import type { Services } from "./sources.ts";
import type { Transactions } from "./transactions.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";

/** Of the statement, in a question. */
const SHOWN = 200;

/** One statement, and all that is needed to explain it again. */
interface Job {
  connection: Connection;
  product: Product;
  sql: string;
  /** Of the file, before the first one of `sql`. */
  linesBefore: number;
  parameters: Launch["parameters"];
}

/** Opens the plans of statements, each in a tab of its own, so that two can be compared. */
export class Plans {
  readonly #services: Services;
  readonly #transactions: Transactions;

  constructor(services: Services, transactions: Transactions) {
    this.#services = services;
    this.#transactions = transactions;
  }

  /** `line`: where the cursor is in the source, from 1, when nothing is selected. */
  async start(
    connection: Connection,
    source: Source,
    line: number | undefined,
    measure: boolean,
  ): Promise<void> {
    const { sidecar, connections } = this.#services;
    const products = await connections.products();
    const product = products.find(({ id }) => id === connection.driver);
    if (!product?.capabilities[measure ? "measure" : "explain"]) {
      const what = measure ? "measure" : "show";
      throw new Error(
        `Rowdeo cannot ${what} execution plans of ${product?.name ?? "this database"}.`,
      );
    }
    let { sql, linesBefore } = source;
    if (line !== undefined) {
      const sessionId = await connections.session(connection.id);
      const params = { sessionId, sql, line };
      const found = await sidecar.request<{ sql: string; line: number } | null>(
        "statementAt",
        params,
      );
      if (!found) {
        throw new Error("There is no statement to explain.");
      }
      [sql, linesBefore] = [found.sql, linesBefore + found.line - 1];
    }
    if (measure && !(await this.#mayRun(connection, sql))) {
      return;
    }
    const parameters = await askParameters(sidecar, connections, connection, sql);
    if (parameters) {
      this.#open({ connection, product, sql, linesBefore, parameters }, measure);
    }
  }

  /** On a read-only connection, the server refuses what writes: there is nothing to ask. */
  async #mayRun(connection: Connection, sql: string): Promise<boolean> {
    if (connection.readOnly) {
      return true;
    }
    const start = sql.length > SHOWN ? `${sql.slice(0, SHOWN)}…` : sql;
    const alone = this.#transactions.isManual(connection)
      ? "\n\nAuto-commit is off, but this run is apart from your transaction: it does not see its changes, and what it writes is saved at once."
      : "";
    const detail = `To measure its plan, ${connection.name} really runs the statement. What it writes, its functions included, stays: Rowdeo does not undo it.${alone}\n\n${start}`;
    const run = "Run and Measure";
    const question = "Run this statement to measure it?";
    const options = { modal: true, detail };
    return (await vscode.window.showWarningMessage(question, options, run)) === run;
  }

  #open(job: Job, measured: boolean): void {
    const { extensionUri, sidecar } = this.#services;
    const { connection, product, sql } = job;
    const root = webviewRoot(extensionUri);
    const title = (measure: boolean): string =>
      `${measure ? "Measured" : "Estimated"} Plan: ${connection.name}`;
    const panel = vscode.window.createWebviewPanel(
      "rowdeo.plan",
      title(measured),
      vscode.ViewColumn.Beside,
      { enableScripts: true, localResourceRoots: [root], retainContextWhenHidden: true },
    );
    panel.iconPath = new vscode.ThemeIcon("list-tree");
    let closed = false;
    let current: string | undefined;
    const post = (message: ToPlan): void => {
      if (!closed) {
        void panel.webview.postMessage(message);
      }
    };
    const stop = (): void => {
      const queryId = current;
      current = undefined;
      if (queryId !== undefined) {
        sidecar.request("cancel", { queryId }).catch(() => undefined);
      }
    };
    const explain = async (measure: boolean): Promise<void> => {
      stop();
      const queryId = randomUUID();
      current = queryId;
      panel.title = title(measure);
      post({
        type: "explaining",
        product: product.name,
        connection: connection.name,
        sql,
        measure,
      });
      try {
        const plan = await this.#ask(job, measure, () => (current === queryId ? queryId : null));
        if (current === queryId) {
          const canMeasure = product.capabilities.measure && !measure;
          post(plan ? { type: "plan", plan, canMeasure } : { type: "cancelled" });
        }
      } catch (error) {
        if (current === queryId) {
          const line = error instanceof SidecarError ? error.line : undefined;
          const at = line === undefined ? "" : `Line ${String(line + job.linesBefore)}: `;
          const cancelled = error instanceof SidecarError && error.kind === "cancelled";
          post(
            cancelled
              ? { type: "cancelled" }
              : { type: "failed", message: at + errorMessage(error) },
          );
        }
      } finally {
        if (current === queryId) {
          current = undefined;
        }
      }
    };
    panel.webview.onDidReceiveMessage(async (message: FromPlan) => {
      if (message.type === "ready") {
        await explain(measured);
      } else if (message.type === "cancel") {
        stop();
        post({ type: "cancelled" });
      } else if (await this.#mayRun(connection, sql)) {
        await explain(true);
      }
    });
    panel.onDidDispose(() => {
      closed = true;
      stop();
    });
    panel.webview.html = webviewHtml(panel.webview, root, "plan");
  }

  /** `queryId` gives null once nobody waits for the plan. Null when the user gives up. */
  async #ask(
    { connection, product, sql, parameters }: Job,
    measure: boolean,
    queryId: () => string | null,
  ): Promise<Plan | null> {
    const { sidecar, connections } = this.#services;
    const ask = async (sessionId: string): Promise<Plan | null> => {
      const id = queryId();
      return id === null
        ? null
        : sidecar.request<Plan>("explain", { sessionId, queryId: id, sql, parameters, measure });
    };
    const { planningRuns } = product.capabilities;
    if (!measure && planningRuns && !connection.readOnly) {
      // The server refuses what would write.
      const sessionId = await connections.openReadOnly(connection.id);
      try {
        return await ask(sessionId);
      } catch (error) {
        if (!(error instanceof SidecarError && error.kind === "readOnly")) {
          throw error;
        }
      } finally {
        sidecar.request("disconnect", { sessionId }).catch(() => undefined);
      }
      if (queryId() === null) {
        return null;
      }
      const go = "Plan With Write Access";
      const answer = await vscode.window.showWarningMessage(
        `${product.name} only plans this statement with write access.`,
        {
          modal: true,
          detail: `The statement itself does not run. But to plan it, ${product.name} may run its functions and its subqueries, and what they write on ${connection.name} stays.`,
        },
        go,
      );
      if (answer !== go) {
        return null;
      }
    }
    return ask(await connections.session(connection.id));
  }
}
