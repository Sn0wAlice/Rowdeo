import { randomUUID } from "node:crypto";
import * as vscode from "vscode";
import type { AnswerCache } from "./cache.ts";
import { addressOf, type Connections, type Gap } from "./connections.ts";
import { errorMessage, showError } from "./form.ts";
import { identityOf, isOld, listOf, markOf, type Agreements } from "./linked.ts";
import type {
  Batch,
  Block,
  BlockState,
  Column,
  Connection,
  FromDocument,
  Link,
  Product,
  ToDocument,
} from "./messages.ts";
import { openLink } from "./openLink.ts";
import { matchAnswers, parseDocument, type Kept, type Rdeo } from "./rdeo.ts";
import type { Sidecar } from "./sidecar.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";

/** What a block reads at most: a chart has no use for more, and it all goes to the cache. */
const MAX_ROWS = 10_000;
const MAX_CHARACTERS = 2_000_000;
/** While the user types. */
const PAUSE_MS = 150;

interface Services {
  extensionUri: vscode.Uri;
  sidecar: Sidecar;
  connections: Connections;
  cache: AnswerCache;
  agreements: Agreements;
}

/** Shows `.rdeo` files with their charts. The text stays in the editor of VS Code. */
export class Documents implements vscode.CustomTextEditorProvider {
  static readonly id = "rowdeo.document";

  readonly #services: Services;
  readonly #pages = new Set<Page>();

  constructor(services: Services) {
    this.#services = services;
  }

  async resolveCustomTextEditor(
    document: vscode.TextDocument,
    panel: vscode.WebviewPanel,
  ): Promise<void> {
    const kept = await this.#services.cache.load(document.uri.toString());
    const page = new Page(this.#services, document, panel, kept);
    this.#pages.add(page);
    panel.onDidDispose(() => {
      this.#pages.delete(page);
      page.dispose();
    });
  }

  /** Every answer of every document, and what the user agreed to send between connections. */
  async clear(): Promise<void> {
    await this.#services.agreements.clear();
    await this.#services.cache.clearAll();
    for (const page of this.#pages) {
      page.forget();
    }
  }
}

/** A query that was cancelled, or that has no reason to run: nothing went wrong in it. */
class Quiet extends Error {}

/** Where the answer of this window comes from: what its values mean to the next query. */
interface Origin {
  identity: string;
  product: string;
  columns: Column[];
}

/** Values that go from one block to another. */
interface Sending {
  link: Link;
  source: Block;
  target: Block;
  from: Connection;
  to: Connection;
}

interface Run {
  block: Block;
  /** The blocks that it takes values from, as they were when it was asked for. */
  sources: { link: Link; source: Block }[];
  index: number;
  connectionId: string;
  /** The user agreed to run it on a connection that can write. */
  writes: boolean;
  /** The user agreed to run it where read-only has a gap. */
  agreed: boolean;
  cancelled: boolean;
  /** Rejects when the user cancels, whatever is still going on. */
  stop: PromiseWithResolvers<never>;
  queryId: string;
  /** The sidecar knows the query: there is something to cancel. */
  sent: boolean;
}

/** By name, as the sidecar takes them. */
type Lists = Record<string, { product: string; typeName: string; values: string[] }>;

type Target = { connection: Connection; writes: boolean } | { refusal: string };

class Page {
  readonly #services: Services;
  readonly #document: vscode.TextDocument;
  readonly #panel: vscode.WebviewPanel;
  readonly #listeners: vscode.Disposable[];
  #rdeo: Rdeo = { content: [], blocks: [] };
  #error: string | null = null;
  #products: Product[] = [];
  #kept: Kept[];
  /** By answer, for those of this window. */
  readonly #origins = new Map<string, Origin>();
  /** Answers whose rows the webview has. */
  readonly #sent = new Set<string>();
  readonly #failures = new Map<string, NonNullable<BlockState["failure"]>>();
  /** The first one is running: one query at a time is enough for a production server. */
  readonly #runs: Run[] = [];
  #ready = false;
  #disposed = false;
  #timer: NodeJS.Timeout | undefined;

  constructor(
    services: Services,
    document: vscode.TextDocument,
    panel: vscode.WebviewPanel,
    kept: Kept[],
  ) {
    this.#services = services;
    this.#document = document;
    this.#panel = panel;
    this.#kept = kept;
    const root = webviewRoot(services.extensionUri);
    const { webview } = panel;
    webview.options = { enableScripts: true, localResourceRoots: [root] };
    this.#listeners = [
      webview.onDidReceiveMessage((message: FromDocument) => {
        this.#receive(message).catch(showError);
      }),
      vscode.workspace.onDidChangeTextDocument((event) => {
        if (event.document === document && event.contentChanges.length > 0) {
          clearTimeout(this.#timer);
          this.#timer = setTimeout(() => {
            this.#read();
            this.#show();
          }, PAUSE_MS);
        }
      }),
      services.connections.onDidChange(() => {
        this.#show();
      }),
    ];
    this.#read();
    webview.html = webviewHtml(webview, root, "document");
  }

  dispose(): void {
    this.#disposed = true;
    clearTimeout(this.#timer);
    this.#listeners.forEach((listener) => {
      listener.dispose();
    });
    this.#cancel(this.#runs.map(({ block }) => block.key));
  }

  forget(): void {
    this.#kept = [];
    this.#origins.clear();
    this.#sent.clear();
    this.#failures.clear();
    this.#show();
  }

  async #receive(message: FromDocument): Promise<void> {
    if (message.type === "ready") {
      // Also when the page comes back after being hidden: it starts from nothing.
      this.#sent.clear();
      this.#ready = true;
      try {
        this.#products = await this.#services.connections.products();
      } finally {
        this.#show();
      }
    } else if (message.type === "run") {
      await this.#run(message.keys);
    } else if (message.type === "cancel") {
      this.#cancel(message.keys);
    } else if (message.type === "openLink") {
      await openLink(message.url);
    } else {
      await this.#services.cache.clear(this.#document.uri.toString());
      this.forget();
    }
  }

  #read(): void {
    try {
      this.#rdeo = parseDocument(this.#document.getText());
      this.#error = null;
    } catch (error) {
      this.#rdeo = { content: [], blocks: [] };
      this.#error = errorMessage(error);
    }
  }

  /** Where a block runs. The name must leave no doubt. */
  #target(block: Block): Target {
    const { connection: name } = block;
    const found = this.#services.connections.list().filter((one) => one.name === name);
    const [connection] = found;
    if (!connection) {
      return {
        refusal: `There is no connection called "${name}"\nAdd it in the Rowdeo view, or change the name in this block.`,
      };
    }
    if (found.length > 1) {
      return {
        refusal: `${String(found.length)} connections are called "${name}"\nGive the one to use a name of its own.`,
      };
    }
    const product = this.#products.find(({ id }) => id === connection.driver);
    if (block.links.length > 0 && product?.capabilities.lists !== true) {
      return {
        refusal: `Rowdeo cannot give the values of another block to ${product?.name ?? "this database"} yet`,
      };
    }
    return { connection, writes: !connection.readOnly && product?.readOnly !== true };
  }

  /** Where each block runs, or why it cannot: one that it needs may be what cannot. */
  #targets(): (Target | undefined)[] {
    const { blocks } = this.#rdeo;
    const alone = blocks.map((block) => (block.error === null ? this.#target(block) : undefined));
    return alone.map((target, index) => {
      const block = blocks[index];
      const missing = block?.first.find((at) => {
        const needed = alone[at];
        return !needed || "refusal" in needed;
      });
      return target && !("refusal" in target) && missing !== undefined
        ? {
            refusal: `"${blocks[missing]?.name ?? ""}" cannot run, and this block needs its values`,
          }
        : target;
    });
  }

  #show(): void {
    if (!this.#ready || this.#disposed) {
      return;
    }
    const { content, blocks } = this.#rdeo;
    const answers = matchAnswers(blocks, this.#kept);
    for (const answer of answers) {
      if (answer && !this.#sent.has(answer.id)) {
        this.#sent.add(answer.id);
        const { id, columns, rows } = answer;
        this.#post({ type: "rows", id, columns, rows });
      }
    }
    const targets = this.#targets();
    const states = blocks.map((block, index): BlockState => {
      const target = targets[index];
      const place = this.#runs.findIndex((run) => run.block.key === block.key);
      const answer = answers[index];
      return {
        ...block,
        writes: target !== undefined && "writes" in target && target.writes,
        refusal: target && "refusal" in target ? target.refusal : null,
        running: place < 0 ? null : place === 0 ? "now" : "waiting",
        failure: this.#failures.get(block.key) ?? null,
        answer: answer
          ? {
              id: answer.id,
              connection: answer.connection,
              at: answer.at,
              complete: answer.complete,
              ...(answer.note !== undefined && { note: answer.note }),
              changed: answer.key !== block.key,
              old: isOld(blocks, answers, index),
            }
          : null,
      };
    });
    this.#post({ type: "document", content, blocks: states, error: this.#error });
  }

  async #run(keys: string[]): Promise<void> {
    if (this.#products.length === 0) {
      this.#products = await this.#services.connections.products();
    }
    const runs = new Map<string, Run>();
    const writing: { name: string; sql: string }[] = [];
    const sending: Sending[] = [];
    const { blocks } = this.#rdeo;
    const targets = this.#targets();
    const runnable = (index: number): boolean => {
      const target = targets[index];
      return target !== undefined && !("refusal" in target);
    };
    const wanted = blocks.flatMap(({ key, first }, index) =>
      keys.includes(key) && runnable(index) && !this.#isRunning(key) ? [...first, index] : [],
    );
    for (const index of wanted) {
      const block = blocks[index];
      const target = targets[index];
      if (!block || !target || "refusal" in target) {
        continue;
      }
      const { key } = block;
      if (runs.has(key) || this.#isRunning(key)) {
        continue;
      }
      const sources = block.links.flatMap((link) => {
        const at = blocks.findIndex(({ name }) => name === link.from);
        const source = blocks[at];
        const from = targets[at];
        if (!source || !from || "refusal" in from) {
          return [];
        }
        sending.push({
          ...{ link, source, target: block },
          ...{ from: from.connection, to: target.connection },
        });
        return [{ link, source }];
      });
      if (target.writes) {
        writing.push({ name: block.connection, sql: block.sql });
      }
      runs.set(key, {
        block,
        sources,
        index,
        connectionId: target.connection.id,
        writes: target.writes,
        agreed: false,
        cancelled: false,
        stop: Promise.withResolvers<never>(),
        queryId: randomUUID(),
        sent: false,
      });
    }
    if (!(await this.#agreeToSend(sending))) {
      return;
    }
    if (writing.length > 0 && !(await confirmWrites(writing))) {
      return;
    }
    // The user may have taken a while to answer.
    const added = [...runs.values()].filter(({ block }) => !this.#isRunning(block.key));
    if (added.length === 0 || this.#disposed) {
      return;
    }
    const idle = this.#runs.length === 0;
    for (const run of added) {
      // It can be cancelled before anyone waits for it.
      run.stop.promise.catch(() => undefined);
      this.#failures.delete(run.block.key);
      this.#runs.push(run);
    }
    this.#show();
    if (idle) {
      await this.#work();
    }
  }

  #isRunning(key: string): boolean {
    return this.#runs.some(({ block }) => block.key === key);
  }

  /** Runs the blocks one after the other, until none is left. */
  async #work(): Promise<void> {
    for (let run = this.#runs[0]; run; run = this.#runs[0]) {
      const { key } = run.block;
      try {
        await this.#keep(await Promise.race([this.#query(run), run.stop.promise]));
      } catch (error) {
        const quiet = run.cancelled || error instanceof Quiet;
        this.#failures.set(key, {
          quiet,
          message: run.cancelled ? "Cancelled" : errorMessage(error),
        });
      }
      this.#runs.splice(this.#runs.indexOf(run), 1);
      this.#show();
    }
  }

  #cancel(keys: string[]): void {
    for (const run of this.#runs.filter(({ block }) => keys.includes(block.key))) {
      if (run.cancelled) {
        continue;
      }
      run.cancelled = true;
      if (run === this.#runs[0]) {
        run.stop.reject(new Error("Cancelled"));
        if (run.sent) {
          this.#stop(run);
        }
      } else {
        this.#runs.splice(this.#runs.indexOf(run), 1);
        this.#failures.set(run.block.key, { quiet: true, message: "Cancelled" });
      }
    }
    this.#show();
  }

  /** Stops the query on its server. */
  #stop({ queryId }: Run): void {
    this.#services.sidecar.request("cancel", { queryId }).catch((error: unknown) => {
      void vscode.window.showErrorMessage(
        `Rowdeo could not cancel the query: ${errorMessage(error)}`,
      );
    });
  }

  /** Asks once for all the blocks that wait for the same connection. No cancels them. */
  async #agree(run: Run): Promise<void> {
    const { connectionId, block } = run;
    const gap = await this.#services.connections.gap(connectionId);
    if (!gap || run.agreed) {
      return;
    }
    const same = this.#runs.filter((other) => other.connectionId === connectionId);
    const writing = same.map(({ block: { sql } }) => ({ name: block.connection, sql }));
    if (await confirmWrites(writing, gap)) {
      for (const other of same) {
        other.agreed = true;
      }
    } else {
      this.#cancel(same.map(({ block: { key } }) => key));
    }
  }

  /** What it takes for these values to go from one connection to the other. */
  #mark(
    { link, source, target }: Pick<Sending, "link" | "source" | "target">,
    from: string,
    to: string,
  ): string {
    return markOf(this.#document.uri.toString(), link, [source, target], [from, to]);
  }

  /** Asks once for each link between two connections, until its queries or connections change. */
  async #agreeToSend(sending: Sending[]): Promise<boolean> {
    const { agreements } = this.#services;
    const asked = sending.flatMap((one) => {
      const [from, to] = [identityOf(one.from), identityOf(one.to)];
      const mark = this.#mark(one, from, to);
      return from === to || agreements.has(mark) ? [] : [{ ...one, mark }];
    });
    if (asked.length === 0) {
      return true;
    }
    if (!(await confirmSending(asked))) {
      return false;
    }
    await agreements.add(asked.map(({ mark }) => mark));
    return true;
  }

  /** The values that this block takes from those before it, which have just run. */
  #gather(run: Run): { lists: Lists; answers: Kept[]; note: string } {
    const lists: Lists = {};
    const answers: Kept[] = [];
    const notes: string[] = [];
    for (const { link, source } of run.sources) {
      if (this.#failures.has(source.key)) {
        throw new Quiet(`This query did not run: it needs the values of "${link.from}".`);
      }
      const answer = this.#kept.find(({ key }) => key === source.key);
      const origin = answer && this.#origins.get(answer.id);
      if (!origin) {
        throw new Error(`The values of "${link.from}" are gone\nRun this block again.`);
      }
      const { values, note } = listOf(answer, link);
      if (values.length === 0) {
        throw new Quiet(
          `Nothing to look for: "${link.from}" gives no value of ${link.column}. This query did not run.`,
        );
      }
      const typeName = origin.columns[answer.columns.indexOf(link.column)]?.typeName ?? "";
      lists[link.parameter] = { product: origin.product, typeName, values };
      answers.push(answer);
      notes.push(note);
    }
    return { lists, answers, note: notes.join("\n") };
  }

  /** The last check before values leave: a connection may have been edited since the user agreed. */
  #checkSending(run: Run, answers: Kept[], to: string): void {
    run.sources.forEach(({ link, source }, i) => {
      const from = this.#origins.get(answers[i]?.id ?? "")?.identity ?? "";
      const mark = this.#mark({ link, source, target: run.block }, from, to);
      if (from !== to && !this.#services.agreements.has(mark)) {
        throw new Error(
          `A connection changed while this document was running\nNothing was sent. Run this block again.`,
        );
      }
    });
  }

  async #query(run: Run): Promise<Kept> {
    const { block, index, connectionId, writes, queryId } = run;
    const { sidecar, connections } = this.#services;
    const { lists, answers, note } = this.#gather(run);
    const connected = connections.get(connectionId);
    // The server refuses writes, unless the user agreed because it cannot.
    const own = !writes && connected?.readOnly !== true;
    const sessionId = await (own
      ? connections.openReadOnly(connectionId)
      : connections.session(connectionId));
    try {
      if (!writes) {
        await this.#agree(run);
      }
      if (run.cancelled) {
        throw new Error("Cancelled");
      }
      const current = connections.get(connectionId);
      // The session may be of the connection as it was before: then it is like no other.
      const identity =
        connected && current && identityOf(connected) === identityOf(current)
          ? identityOf(current)
          : randomUUID();
      this.#checkSending(run, answers, identity);
      run.sent = true;
      await sidecar.request("query", { sessionId, queryId, sql: block.sql, lists });
      let columns: Column[] | undefined;
      let statement = -1;
      const rows: (string | null)[][] = [];
      let characters = 0;
      let complete = true;
      for (let done = false; !done;) {
        // One more than it keeps, to know whether there are others.
        const maxRows = MAX_ROWS + 1 - rows.length;
        const batch = await sidecar.request<Batch>("fetch", { queryId, maxRows });
        done = batch.done;
        if (batch.columns) {
          if (columns && batch.statement !== statement) {
            if (!done) {
              this.#stop(run);
            }
            throw new Error(
              "This query returns several results\nA block draws one: split it into several blocks.",
            );
          }
          statement = batch.statement;
          columns = batch.columns;
        }
        for (const row of batch.rows) {
          characters += row.reduce((sum, value) => sum + (value?.length ?? 4), 0);
          if (rows.length === MAX_ROWS || characters > MAX_CHARACTERS) {
            complete = false;
            break;
          }
          rows.push(row);
        }
        if (!complete) {
          if (!done) {
            this.#stop(run);
          }
          done = true;
        }
      }
      if (!columns) {
        throw new Error(
          "This query returns nothing to draw\nA block needs a query that gives rows.",
        );
      }
      const { key, title, connection } = block;
      const at = Date.now();
      const id = randomUUID();
      this.#origins.set(id, { identity, product: connected?.driver ?? "", columns });
      const names = columns.map(({ name }) => name);
      return {
        ...{ id, key, title, index, connection, at, complete, columns: names, rows },
        ...(answers.length > 0 && {
          note,
          from: answers.flatMap(({ id: used, from = [] }) => [used, ...from]),
        }),
      };
    } finally {
      if (own) {
        sidecar.request("disconnect", { sessionId }).catch(() => undefined);
      }
    }
  }

  /** The answer replaces the last one of its block, on screen and on disk. */
  async #keep(answer: Kept): Promise<void> {
    const all = [answer, ...this.#kept.filter(({ key }) => key !== answer.key)];
    const shown = matchAnswers(this.#rdeo.blocks, all);
    this.#kept = all.filter((one) => one === answer || shown.includes(one));
    for (const id of this.#origins.keys()) {
      if (!this.#kept.some((one) => one.id === id)) {
        this.#origins.delete(id);
      }
    }
    const { uri } = this.#document;
    // The next new file would have the same name, and find the answers of this one.
    if (uri.scheme !== "untitled") {
      await this.#services.cache.save(uri.toString(), this.#kept).catch((error: unknown) => {
        void vscode.window.showWarningMessage(
          `Rowdeo could not keep the results of this document: ${errorMessage(error)}`,
        );
      });
    }
  }

  #post(message: ToDocument): void {
    void this.#panel.webview.postMessage(message);
  }
}

/** The modal shows about this much of a query without hiding its buttons, and says what it hides. */
const excerpt = (sql: string): string =>
  sql.length > 1000
    ? `${sql.slice(0, 1000)}…\n(CUT: ${(sql.length - 1000).toLocaleString("en-US")} more characters are not shown here. Read the whole query first.)`
    : sql;

/** Values of one database are about to reach another: its server and its logs will have them. */
async function confirmSending(sending: Sending[]): Promise<boolean> {
  const quote = ({ name }: Connection): string => `"${name}"`;
  const pairs = new Set(sending.map(({ from, to }) => `${quote(from)} to ${quote(to)}`));
  const place = (connection: Connection): string =>
    `${quote(connection)} (${addressOf(connection)})`;
  const queries = new Map<string, string>();
  for (const { source, target, from, to } of sending) {
    queries.set(source.key, `${source.name ?? ""}, on ${quote(from)}:\n${excerpt(source.sql)}`);
    queries.set(
      target.key,
      `${target.name ?? (target.title || "The query that gets them")}, on ${quote(to)}:\n${excerpt(target.sql)}`,
    );
  }
  const links = sending.map(
    ({ link, from, to }) =>
      `The values of ${link.column} in "${link.from}" go from ${place(from)} to ${place(to)}, as :${link.parameter}.`,
  );
  const answer = await vscode.window.showWarningMessage(
    `Send values from ${[...pairs].join(", and from ")}?`,
    {
      modal: true,
      detail: `${links.join("\n")}\n\nThe other server gets them, and may keep them in its logs. Rowdeo asks again if these queries or connections change.\n\n${[...queries.values()].join("\n\n")}`,
    },
    "Send",
  );
  return answer === "Send";
}

/** Nothing would stop these queries from writing, or only in part: only the user can tell. */
export async function confirmWrites(
  writing: { name: string; sql: string }[],
  gap?: Gap,
): Promise<boolean> {
  const names = [...new Set(writing.map(({ name }) => `"${name}"`))].join(", ");
  const [only] = writing;
  const queries =
    writing.length === 1 && only ? only.sql : `${String(writing.length)} queries use it.`;
  const answer = await vscode.window.showWarningMessage(
    `Run on ${names}, which is ${gap?.label ?? "read-write"}?`,
    {
      modal: true,
      detail: `${gap?.reason ?? "The database cannot enforce read-only here: if a query changes data, the change is made."} Check the query before you run it.\n\n${excerpt(
        queries,
      )}`,
    },
    "Run",
  );
  return answer === "Run";
}
