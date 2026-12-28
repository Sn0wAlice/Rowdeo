import { randomUUID } from "node:crypto";
import * as vscode from "vscode";
import { at, byId, byName, isAccount, isPartOf, savedPart } from "./account.ts";
import { keysOf } from "./byTable.ts";
import { lookUp } from "./lookup.ts";
import type { Cluster, Connection, Pasted, Product } from "./messages.ts";
import type { Sidecar } from "./sidecar.ts";

const KEY = "connections";

/** Writes that the server accepts in a read-only session. */
export interface Gap {
  /** Instead of "read-only", next to the name of the connection. */
  label: string;
  reason: string;
}

interface Connected {
  sessionId: string;
  serverVersion: string;
  /** Path of the node where queries look for a table named alone. */
  location: string[];
  gap: Gap | null;
}

/** Saved connections, and the sessions opened on them. */
export class Connections {
  readonly #sidecar: Sidecar;
  readonly #state: vscode.Memento;
  readonly #secrets: vscode.SecretStorage;
  readonly #sessions = new Map<string, Promise<Connected>>();
  readonly #closed = new Map<string, number>();
  /** By connection, once a read-only session was opened on it. */
  readonly #gaps = new Map<string, Gap | null>();
  /** The database where the server puts a connection that names none, once it opened. */
  readonly #defaults = new Map<string, string | undefined>();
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

  /** Cuts an address into the fields of a connection. Keeps nothing. */
  address(product: string, text: string): Promise<Pasted> {
    return this.#sidecar.request<Pasted>("address", { product, text });
  }

  list(): Connection[] {
    return this.#state.get<Connection[]>(KEY, []);
  }

  get(id: string): Connection | undefined {
    return byId(this.list(), id);
  }

  /** For what runs in the database where `path` leads, when there are several. */
  async at(connection: Connection, path: readonly string[]): Promise<Connection> {
    return (await this.databases(connection)) ? at(connection, path) : connection;
  }

  async databases({ driver }: Connection): Promise<Product["capabilities"]["databases"]> {
    const products = await this.products();
    return products.find(({ id }) => id === driver)?.capabilities.databases ?? null;
  }

  /** Null when queries start in none, undefined when that is not known yet. */
  databaseOf({ id, database }: Connection): string | null | undefined {
    return database ?? (this.#defaults.has(id) ? (this.#defaults.get(id) ?? null) : undefined);
  }

  /** Several may have the same name. */
  named(name: string): Connection[] {
    return byName(this.list(), name);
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

  /** Or to one of its databases. */
  isConnected(id: string): boolean {
    return [...this.#sessions.keys()].some((open) => isPartOf(open, id));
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
        async ({ gap, location }) => {
          // It may have been edited meanwhile, for another user.
          if (connection.readOnly && this.#sessions.get(id) === session) {
            this.#gaps.set(id, gap);
          }
          const several = await this.databases(connection).catch(() => null);
          if (several && this.#sessions.get(id) === session) {
            this.#defaults.set(id, location[0]);
          }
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
    const { sessionId, gap } = await this.#connect({ ...connection, readOnly: true }, "", id);
    this.#gaps.set(id, gap);
    return sessionId;
  }

  /** A read-only session on a file that is not a saved connection. The caller closes it. */
  async openFile(driver: string, file: string): Promise<string> {
    const nowhere = { host: "", port: 0, user: "", tls: "disable" as const };
    const connection = { name: "", driver, file, ...nowhere, readOnly: true };
    return (await this.#connect(connection, "")).sessionId;
  }

  /** What a read-only session cannot refuse there. Connects if nothing did yet. */
  async gap(id: string): Promise<Gap | null> {
    if (!this.#gaps.has(id)) {
      if (this.get(id)?.readOnly) {
        await this.open(id);
      } else {
        const sessionId = await this.openReadOnly(id);
        await this.#sidecar.request("disconnect", { sessionId });
      }
    }
    return this.#gaps.get(id) ?? null;
  }

  /** How to say whether a connection can write, with what is known now. */
  mode({ id, readOnly }: Connection): { label: string; reason?: string } {
    // A database that is not open yet is like the rest of its connection.
    const gap = this.#gaps.has(id) ? this.#gaps.get(id) : this.#gaps.get(savedPart(id));
    return readOnly ? (gap ?? { label: "read-only" }) : { label: "read-write" };
  }

  /** Running queries are cancelled. */
  async disconnect(id: string): Promise<void> {
    if (await this.mayClose(id)) {
      await this.#close(id);
    }
  }

  async #close(id: string): Promise<void> {
    this.#gaps.delete(id);
    this.#defaults.delete(id);
    const open = [...this.#sessions].filter(([other]) => isPartOf(other, id));
    if (open.length > 0) {
      this.#closed.set(id, this.timesClosed(id) + 1);
    }
    for (const [other] of open) {
      this.#sessions.delete(other);
      this.#gaps.delete(other);
    }
    this.#changed.fire();
    for (const [, session] of open) {
      const connected = await session.catch(() => undefined);
      if (connected) {
        await this.#sidecar.request("disconnect", { sessionId: connected.sessionId });
      }
    }
  }

  /** The sidecar died: its sessions are gone. */
  forgetSessions(): void {
    for (const id of this.#sessions.keys()) {
      this.#closed.set(id, this.timesClosed(id) + 1);
    }
    this.#sessions.clear();
    this.#gaps.clear();
    this.#changed.fire();
  }

  /** Connects and disconnects. Returns what the server said. */
  async test(
    connection: Omit<Connection, "id">,
    password: string,
    savedId?: string,
  ): Promise<Connected> {
    const connected = await this.#connect(connection, password, savedId);
    await this.#sidecar.request("disconnect", { sessionId: connected.sessionId });
    return connected;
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
    const cluster = connection.cluster && (await this.#cluster(connection, connection.cluster));
    return this.#sidecar.request<Connected>("connect", {
      product: driver,
      config: {
        file,
        host,
        port,
        user,
        password: saved ?? password,
        database,
        tls,
        readOnly,
        cluster,
      },
    });
  }

  /** The DNS is asked each time a session opens. */
  async #cluster({ driver, host }: Omit<Connection, "id">, cluster: Cluster): Promise<object> {
    const { srv, ...named } = cluster;
    if (!srv) {
      return named;
    }
    const product = (await this.products()).find(({ id }) => id === driver);
    return { ...named, records: await lookUp(product?.service ?? "", host) };
  }
}

/** Where a connection goes, to show it. */
export function addressOf(connection: Connection): string {
  const { file, user, host, port, cluster } = connection;
  if (isAccount(connection)) {
    return user === "" ? "the account of the token" : `account ${user}`;
  }
  // Several servers have their own ports, and the DNS gives those of a name.
  const isWhole = cluster?.srv === true || host.includes(",");
  const server = isWhole ? host : `${host}:${String(port)}`;
  return file ?? `${user === "" ? "" : `${user}@`}${server}`;
}

function secretKey(id: string): string {
  return `password:${savedPart(id)}`;
}
