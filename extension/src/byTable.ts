// What the user keeps for each table, in the storage of the extension on this machine: never in
// settings, which can be synced and shared, nor in the project. Nothing here needs an editor.

export interface Storage {
  get<T>(key: string, otherwise: T): T;
  update(key: string, value: unknown): PromiseLike<void>;
}

const KINDS = ["filters", "formats"] as const;
type Kind = (typeof KINDS)[number];

/** Whether auto-commit is off. */
export const manualKey = (connection: string): string => `manualCommit:${connection}`;

/** How the tree shows it: see `shaping.ts`. */
export const shapeKey = (connection: string): string => `tree:${connection}`;

/** They go away with the connection. */
export const keysOf = (connection: string): string[] => [
  ...KINDS.map((kind) => `${kind}:${connection}`),
  manualKey(connection),
  shapeKey(connection),
];

export class ByTable<T> {
  readonly #storage: Storage;
  readonly #kind: Kind;

  constructor(storage: Storage, kind: Kind) {
    this.#storage = storage;
    this.#kind = kind;
  }

  /** All those of a connection. */
  #tables(connection: string): Record<string, T> {
    return this.#storage.get<Record<string, T>>(`${this.#kind}:${connection}`, {});
  }

  get(connection: string, path: readonly string[]): T | undefined {
    return this.#tables(connection)[JSON.stringify(path)];
  }

  /** Undefined when there is nothing left to keep. */
  async set(connection: string, path: readonly string[], value: T | undefined): Promise<void> {
    const table = JSON.stringify(path);
    const others = Object.entries(this.#tables(connection)).filter(([key]) => key !== table);
    const next = Object.fromEntries(value === undefined ? others : [...others, [table, value]]);
    await this.#storage.update(
      `${this.#kind}:${connection}`,
      Object.keys(next).length > 0 ? next : undefined,
    );
  }
}
