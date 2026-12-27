// The filters that the user keeps for each table. They may hold personal values: `byTable.ts` says
// where they are. Nothing here needs an editor.

import { ByTable } from "./byTable.ts";

export interface SavedFilter {
  name: string;
  /** What goes after WHERE. */
  filter: string;
}

export class SavedFilters {
  readonly #kept: ByTable<SavedFilter[]>;

  constructor(storage: ConstructorParameters<typeof ByTable>[0]) {
    this.#kept = new ByTable(storage, "filters");
  }

  list(connection: string, path: readonly string[]): SavedFilter[] {
    return this.#kept.get(connection, path) ?? [];
  }

  /** The same name replaces the filter that had it. */
  async save(connection: string, path: readonly string[], saved: SavedFilter): Promise<void> {
    const others = this.list(connection, path).filter(({ name }) => name !== saved.name);
    const all = [...others, saved].sort((a, b) => a.name.localeCompare(b.name));
    await this.#kept.set(connection, path, all);
  }

  async remove(connection: string, path: readonly string[], name: string): Promise<void> {
    const others = this.list(connection, path).filter((saved) => saved.name !== name);
    await this.#kept.set(connection, path, others.length > 0 ? others : undefined);
  }
}
