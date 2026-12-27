// Client of the Rust process that talks to the databases: JSON-RPC 2.0, one message per line.

import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import type { Language, Product } from "./messages.ts";

const PROTOCOL_VERSION = 2;
const STOP_TIMEOUT_MS = 3000;

export class SidecarError extends Error {
  /** `cancelled`, `connection`, `server`, `unknownQuery`... */
  readonly kind: string;
  /** Of the SQL that was sent, from 1, when the server says where the mistake is. */
  readonly line: number | undefined;

  constructor(kind: string, message: string, line?: number) {
    super(message);
    this.kind = kind;
    this.line = line;
  }
}

interface Options {
  path: string;
  /** Receives the stderr of the process. */
  log: (text: string) => void;
  /** The process died by itself: its sessions are lost. The next request starts a new one. */
  onCrash: () => void;
}

export class Sidecar {
  readonly #options: Options;
  #running: Promise<Process> | undefined;
  #products: Product[] = [];
  #stopped = false;

  constructor(options: Options) {
    this.#options = options;
  }

  async request<T>(method: string, params: object): Promise<T> {
    const process = await this.#ready();
    return (await process.request(method, params)) as T;
  }

  /** The databases it can connect to. */
  async products(): Promise<Product[]> {
    await this.#ready();
    return this.#products;
  }

  /** What the queries of a product are written in. */
  async language(product: string): Promise<Language> {
    const products = await this.products();
    return products.find(({ id }) => id === product)?.syntax.language ?? "sql";
  }

  async #ready(): Promise<Process> {
    if (this.#stopped) {
      throw new SidecarError("connection", "Rowdeo is shutting down");
    }
    this.#running ??= this.#start();
    return this.#running;
  }

  #start(): Promise<Process> {
    let ready = false;
    const process = new Process(this.#options, () => {
      this.#running = undefined;
      if (ready && !this.#stopped) {
        this.#options.onCrash();
      }
    });
    return process.request("initialize", { protocolVersion: PROTOCOL_VERSION }).then(
      (result) => {
        ready = true;
        this.#products = (result as { products: Product[] }).products;
        return process;
      },
      async (error: unknown) => {
        await process.stop();
        throw error;
      },
    );
  }

  /** Cancels the running queries on their servers, then ends the process. */
  async stop(): Promise<void> {
    this.#stopped = true;
    const process = await this.#running?.catch(() => undefined);
    await process?.stop();
  }
}

interface Pending {
  resolve: (result: unknown) => void;
  reject: (error: Error) => void;
}

interface Reply {
  id: number | null;
  result?: unknown;
  error?: { message: string; data?: { kind?: string; line?: number } };
}

class Process {
  readonly #child: ChildProcessWithoutNullStreams;
  readonly #pending = new Map<number, Pending>();
  readonly #closed: Promise<void>;
  #ended = false;
  #nextId = 1;
  #partial = "";

  constructor(options: Options, onEnd: () => void) {
    this.#child = spawn(options.path, [], { stdio: "pipe" });
    this.#child.stdout.setEncoding("utf8").on("data", (text: string) => {
      this.#read(text);
    });
    this.#child.stderr.setEncoding("utf8").on("data", options.log);
    // A write to a dead process: `close` follows and reports it.
    this.#child.stdin.on("error", () => undefined);
    this.#closed = new Promise((resolve) => {
      const end = (reason: string): void => {
        if (this.#ended) {
          return;
        }
        this.#ended = true;
        for (const { reject } of this.#pending.values()) {
          reject(new SidecarError("connection", reason));
        }
        this.#pending.clear();
        onEnd();
        resolve();
      };
      this.#child.on("error", (error) => {
        end(`The Rowdeo database process could not start: ${error.message}`);
      });
      this.#child.on("close", () => {
        end("The Rowdeo database process stopped");
      });
    });
  }

  request(method: string, params: object): Promise<unknown> {
    if (this.#ended) {
      return Promise.reject(
        new SidecarError("connection", "The Rowdeo database process is not running"),
      );
    }
    const id = this.#nextId++;
    return new Promise((resolve, reject) => {
      this.#pending.set(id, { resolve, reject });
      this.#child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id, method, params })}\n`);
    });
  }

  async stop(): Promise<void> {
    const timer = setTimeout(() => this.#child.kill("SIGKILL"), STOP_TIMEOUT_MS);
    this.request("shutdown", {}).catch(() => undefined);
    this.#child.stdin.end();
    await this.#closed;
    clearTimeout(timer);
  }

  /** `node:readline` would also cut at U+2028, which JSON allows inside texts. */
  #read(text: string): void {
    const lines = (this.#partial + text).split("\n");
    this.#partial = lines.pop() ?? "";
    for (const line of lines) {
      const reply = JSON.parse(line) as Reply;
      const pending = reply.id === null ? undefined : this.#pending.get(reply.id);
      if (reply.id === null || pending === undefined) {
        continue;
      }
      this.#pending.delete(reply.id);
      if (reply.error) {
        const { message, data } = reply.error;
        pending.reject(new SidecarError(data?.kind ?? "internal", message, data?.line));
      } else {
        pending.resolve(reply.result);
      }
    }
  }
}
