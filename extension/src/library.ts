// What the user chose to keep: queries in folders, drafts and favorite tables. Nothing gets here
// by itself. Nothing here needs an editor.

import { firstLine } from "./history.ts";
import type { Node } from "./messages.ts";
import { Shelf, type Kept } from "./shelf.ts";

export interface SavedQuery {
  type: "query";
  name: string;
  /** Empty outside of any folder. */
  folder: string;
  sql: string;
  /** Id of the one it was written for. */
  connection: string;
}

/** A query that has no name yet. */
export interface Draft {
  type: "draft";
  sql: string;
  connection: string;
  at: number;
}

export interface FavoriteTable {
  type: "table";
  connection: string;
  path: string[];
  kind: Node["kind"];
}

export type Item = SavedQuery | Draft | FavoriteTable;

export interface Group {
  label: string;
  kind: "folder" | "drafts" | "tables";
  items: Kept<Item>[];
}

const sorted = <T>(items: T[], text: (item: T) => string): T[] =>
  items.sort((a, b) => text(a).localeCompare(text(b), "en", { numeric: true }));

export class Library {
  readonly #shelf: Shelf<Item>;

  constructor(folder: string) {
    this.#shelf = new Shelf(folder);
  }

  get folder(): string {
    return this.#shelf.folder;
  }

  list(): Promise<Kept<Item>[]> {
    return this.#shelf.list();
  }

  /** The one that has this name in this folder, if any. */
  async find(folder: string, name: string): Promise<Kept<SavedQuery> | undefined> {
    const same = (item: Kept<Item>): item is Kept<SavedQuery> =>
      item.type === "query" && item.folder === folder && item.name === name;
    return (await this.list()).find(same);
  }

  async save(item: Item, id?: string): Promise<void> {
    await this.#shelf.save(item, id);
  }

  /** Once only. */
  async addTable(table: Omit<FavoriteTable, "type">): Promise<void> {
    const path = JSON.stringify(table.path);
    const known = (item: Item): boolean =>
      item.type === "table" &&
      item.connection === table.connection &&
      JSON.stringify(item.path) === path;
    if (!(await this.list()).some(known)) {
      await this.save({ type: "table", ...table });
    }
  }

  async remove(id: string): Promise<void> {
    await this.#shelf.remove(id);
  }

  /** Tables go with their connection. Queries stay: the user wrote them. */
  async forget(connection: string): Promise<void> {
    for (const item of await this.list()) {
      if (item.type === "table" && item.connection === connection) {
        await this.remove(item.id);
      }
    }
  }
}

export const labelOf = (item: Item): string => {
  switch (item.type) {
    case "query":
      return item.name;
    case "draft":
      return firstLine(item.sql);
    case "table":
      return item.path.at(-1) ?? "";
  }
};

/** The folders and the other groups, then the queries that are in no folder. */
export function arrange(items: readonly Kept<Item>[]): { groups: Group[]; loose: Kept<Item>[] } {
  const queries = items.filter((item) => item.type === "query");
  const folders = Map.groupBy(queries, ({ folder }) => folder);
  const group = (kind: Group["kind"], label: string, those: Kept<Item>[]): Group[] =>
    those.length > 0 ? [{ kind, label, items: those }] : [];
  const drafts = items.filter((item) => item.type === "draft").sort((a, b) => b.at - a.at);
  return {
    groups: [
      ...sorted(
        [...folders.keys()].filter((name) => name !== ""),
        (name) => name,
      ).flatMap((name) => group("folder", name, sorted(folders.get(name) ?? [], labelOf))),
      ...group("drafts", "Drafts", drafts),
      ...group(
        "tables",
        "Favorite Tables",
        sorted(
          items.filter((item) => item.type === "table"),
          labelOf,
        ),
      ),
    ],
    loose: sorted(folders.get("") ?? [], labelOf),
  };
}
