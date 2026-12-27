// The filters that the user keeps for each table. They may hold personal values, so they stay in
// the storage of the extension on this machine: never in settings, which can be synced and shared,
// nor in the project. Nothing here needs an editor.

export interface SavedFilter {
  name: string;
  /** What goes after WHERE. */
  filter: string;
}

interface Storage {
  get<T>(key: string, otherwise: T): T;
  update(key: string, value: unknown): PromiseLike<void>;
}

/** All those of a connection, by table. */
type Tables = Record<string, SavedFilter[]>;

/** Goes away with the connection. */
export const filtersKey = (connection: string): string => `filters:${connection}`;

export class SavedFilters {
  readonly #storage: Storage;

  constructor(storage: Storage) {
    this.#storage = storage;
  }

  #tables(connection: string): Tables {
    return this.#storage.get<Tables>(filtersKey(connection), {});
  }

  list(connection: string, path: readonly string[]): SavedFilter[] {
    return this.#tables(connection)[JSON.stringify(path)] ?? [];
  }

  /** The same name replaces the filter that had it. */
  async save(connection: string, path: readonly string[], saved: SavedFilter): Promise<void> {
    const others = this.list(connection, path).filter(({ name }) => name !== saved.name);
    const all = [...others, saved].sort((a, b) => a.name.localeCompare(b.name));
    await this.#write(connection, path, all);
  }

  async remove(connection: string, path: readonly string[], name: string): Promise<void> {
    const others = this.list(connection, path).filter((saved) => saved.name !== name);
    await this.#write(connection, path, others);
  }

  async #write(connection: string, path: readonly string[], all: SavedFilter[]): Promise<void> {
    const table = JSON.stringify(path);
    const others = Object.entries(this.#tables(connection)).filter(([key]) => key !== table);
    const next = Object.fromEntries(all.length > 0 ? [...others, [table, all]] : others);
    await this.#storage.update(
      filtersKey(connection),
      Object.keys(next).length > 0 ? next : undefined,
    );
  }
}
