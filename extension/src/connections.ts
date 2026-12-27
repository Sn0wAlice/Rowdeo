import { randomUUID } from "node:crypto";
import * as vscode from "vscode";
import { keysOf } from "./byTable.ts";
import type { Connection, Product } from "./messages.ts";
import type { Sidecar } from "./sidecar.ts";

const KEY = "connections";

interface Connected {
  sessionId: string;
  serverVersion: string;
  /** Path of the node where queries look for a table named alone. */
  location: string[];
}

/** Saved connections, and the sessions opened on them. */
export class Connections {
  readonly #sidecar: Sidecar;
  readonly #state: vscode.Memento;
  readonly #secrets: vscode.SecretStorage;
  readonly #sessions = new Map<string, Promise<Connected>>();
  readonly #closed = new Map<string, number>();
  readonly #changed = new vscode.EventEmitter<void>();
  readonly onDidChange = this.#changed.event;
  /** Asked before a connection closes: it may have something to lose. */
  mayClose: (id: string) => Promise<boolean> = () => Promise.resolve(true);

  constructor(sidecar: Sidecar, state: vscode.Memento, secrets: vscode.SecretStorage) {
    this.#sidecar = sidecar;
    this.#state = state;
    this.#secrets = secrets;
  }

  /** The types of databases a connection can be for. */
  products(): Promise<Product[]> {
    return this.#sidecar.products();
  }

  list(): Connection[] {
    return this.#state.get<Connection[]>(KEY, []);
  }

  get(id: string): Connection | undefined {
    return this.list().find((connection) => connection.id === id);
  }

  /** An empty password keeps the saved one. */
  async save(connection: Omit<Connection, "id">, password: string, id?: string): Promise<void> {
    if (id !== undefined && !(await this.mayClose(id))) {
      throw new Error("Not saved: a transaction is still open on this connection.");
    }
    const saved: Connection = { ...connection, id: id ?? randomUUID() };
    if (password !== "") {
      await this.#secrets.store(secretKey(saved.id), password);
    }
    const others = this.list();
    const index = others.findIndex((other) => other.id === saved.id);
    await this.#state.update(KEY, index < 0 ? [...others, saved] : others.with(index, saved));
    await this.#close(saved.id);
  }

  async remove(id: string): Promise<void> {
    if (!(await this.mayClose(id))) {
      return;
    }
    await this.#state.update(
      KEY,
      this.list().filter((connection) => connection.id !== id),
    );
    await this.#secrets.delete(secretKey(id));
    for (const key of keysOf(id)) {
      await this.#state.update(key, undefined);
    }
    await this.#close(id);
  }

  isConnected(id: string): boolean {
    return this.#sessions.has(id);
  }

  /** How many times it was disconnected. */
  timesClosed(id: string): number {
    return this.#closed.get(id) ?? 0;
  }

  /** Session of a connection, opened if needed. */
  async session(id: string): Promise<string> {
    return (await this.open(id)).sessionId;
  }

  open(id: string): Promise<Connected> {
    let session = this.#sessions.get(id);
    if (!session) {
      const connection = this.get(id);
      if (!connection) {
        return Promise.reject(new Error("This connection no longer exists"));
      }
      session = this.#connect(connection, "", id);
      this.#sessions.set(id, session);
      session.then(
        () => {
          this.#changed.fire();
        },
        () => {
          if (this.#sessions.get(id) === session) {
            this.#sessions.delete(id);
          }
        },
      );
    }
    return session;
  }

  /** A session that the server keeps from writing, on any connection. The caller closes it. */
  async openReadOnly(id: string): Promise<string> {
    const connection = this.get(id);
    if (!connection) {
      throw new Error("This connection no longer exists");
    }
    return (await this.#connect({ ...connection, readOnly: true }, "", id)).sessionId;
  }

  /** Running queries are cancelled. */
  async disconnect(id: string): Promise<void> {
    if (await this.mayClose(id)) {
      await this.#close(id);
    }
  }

  async #close(id: string): Promise<void> {
    const session = this.#sessions.get(id);
    if (this.#sessions.delete(id)) {
      this.#closed.set(id, this.timesClosed(id) + 1);
    }
    this.#changed.fire();
    const connected = await session?.catch(() => undefined);
    if (connected) {
      await this.#sidecar.request("disconnect", { sessionId: connected.sessionId });
    }
  }

  /** The sidecar died: its sessions are gone. */
  forgetSessions(): void {
    for (const id of this.#sessions.keys()) {
      this.#closed.set(id, this.timesClosed(id) + 1);
    }
    this.#sessions.clear();
    this.#changed.fire();
  }

  /** Connects and disconnects. Returns the version of the server. */
  async test(
    connection: Omit<Connection, "id">,
    password: string,
    savedId?: string,
  ): Promise<string> {
    const { sessionId, serverVersion } = await this.#connect(connection, password, savedId);
    await this.#sidecar.request("disconnect", { sessionId });
    return serverVersion;
  }

  async #connect(
    connection: Omit<Connection, "id">,
    password: string,
    savedId?: string,
  ): Promise<Connected> {
    const saved =
      password === "" && savedId !== undefined
        ? await this.#secrets.get(secretKey(savedId))
        : undefined;
    const { driver, file, host, port, user, database, tls, readOnly } = connection;
    return this.#sidecar.request<Connected>("connect", {
      product: driver,
      config: { file, host, port, user, password: saved ?? password, database, tls, readOnly },
    });
  }
}

/** Where a connection goes, to show it. */
export function addressOf({ file, user, host, port }: Connection): string {
  return file ?? `${user === "" ? "" : `${user}@`}${host}:${String(port)}`;
}

function secretKey(id: string): string {
  return `password:${id}`;
}
