import type { Change, Column, Values } from "../src/messages.ts";
import type { Row } from "./rows.ts";

/** `undefined`: left to the server, which has a default. */
export type Value = string | null | undefined;

interface State {
  readonly added: readonly (readonly Value[])[];
  /** Whole rows, by position in the loaded ones. */
  readonly updated: ReadonlyMap<number, readonly Value[]>;
  readonly deleted: ReadonlySet<number>;
}

const NOTHING: State = { added: [], updated: new Map(), deleted: new Set() };

/**
 * Changes waiting for their review. A row is known by its position in the loaded rows, or by
 * -1, -2… when it is a new one.
 */
export class Edits {
  readonly #loaded: (index: number) => Row;
  #state = NOTHING;
  #past: State[] = [];
  #future: State[] = [];

  constructor(loaded: (index: number) => Row) {
    this.#loaded = loaded;
  }

  get added(): number {
    return this.#state.added.length;
  }

  get count(): number {
    const { added, updated, deleted } = this.#state;
    const both = [...deleted].filter((id) => updated.has(id)).length;
    return added.length + updated.size + deleted.size - both;
  }

  get canUndo(): boolean {
    return this.#past.length > 0;
  }

  get canRedo(): boolean {
    return this.#future.length > 0;
  }

  row(id: number): readonly Value[] {
    return id < 0
      ? (this.#state.added[-1 - id] ?? [])
      : (this.#state.updated.get(id) ?? this.#loaded(id));
  }

  mark(id: number): "added" | "deleted" | undefined {
    return id < 0 ? "added" : this.#state.deleted.has(id) ? "deleted" : undefined;
  }

  isUpdated(id: number, column: number): boolean {
    const row = this.#state.updated.get(id);
    return row !== undefined && row[column] !== this.#loaded(id)[column];
  }

  /** In one step, whatever the number of rows. */
  set(ids: readonly number[], column: number, value: Value): void {
    this.write(new Map(ids.map((id) => [id, this.row(id).with(column, value)])));
  }

  /** Whole rows, in one step. New ones may follow those that are there. */
  write(rows: ReadonlyMap<number, readonly Value[]>): void {
    const added = [...this.#state.added];
    const updated = new Map(this.#state.updated);
    for (const [id, row] of rows) {
      const before = id < 0 ? undefined : this.#loaded(id);
      if (!before) {
        added[-1 - id] = row;
      } else if (row.every((cell, index) => cell === before[index])) {
        updated.delete(id);
      } else {
        updated.set(id, row);
      }
    }
    this.#change({ added, updated });
  }

  /** Returns the new row. */
  add(row: readonly Value[]): number {
    this.#change({ added: [...this.#state.added, row] });
    return -this.added;
  }

  /** Or restores it, when it was deleted. A new row just goes away. */
  delete(id: number): void {
    if (id < 0) {
      this.#change({ added: this.#state.added.toSpliced(-1 - id, 1) });
      return;
    }
    const deleted = new Set(this.#state.deleted);
    if (!deleted.delete(id)) {
      deleted.add(id);
    }
    this.#change({ deleted });
  }

  discard(): void {
    this.#change(NOTHING);
  }

  undo(): void {
    this.#move(this.#past, this.#future);
  }

  redo(): void {
    this.#move(this.#future, this.#past);
  }

  /**
   * The first changes are written, or they all are. New rows that are not stay here; the page reads
   * the others again, so their changes are lost: returns how many. Nothing can be undone any more.
   */
  saved(written = this.count): number {
    const others = this.count - this.added;
    const added = this.#state.added.slice(Math.max(0, written - others));
    this.#state = { ...NOTHING, added };
    this.#past = [];
    this.#future = [];
    return Math.max(0, others - written);
  }

  /**
   * Puts back changes that `changes` gave, in one step, on the first `count` loaded rows. Those
   * whose row is not exactly as it was are left out: returns how many.
   */
  restore(changes: readonly Change[], columns: readonly Column[], count: number): number {
    const rows = new Map<string, number>();
    for (let id = 0; id < count; id++) {
      rows.set(JSON.stringify(this.#values(columns, this.#loaded(id))), id);
    }
    const added: (readonly Value[])[] = [];
    const updated = new Map<number, readonly Value[]>();
    const deleted = new Set<number>();
    let lost = 0;
    for (const change of changes) {
      if (change.type === "insert") {
        const values = new Map(change.values);
        added.push(columns.map(({ name }) => values.get(name)));
        continue;
      }
      const id = rows.get(JSON.stringify(change.row));
      if (id === undefined) {
        lost++;
      } else if (change.type === "delete") {
        deleted.add(id);
      } else {
        const values = new Map(change.values);
        const before = this.#loaded(id);
        updated.set(
          id,
          columns.map(({ name }, at) => (values.has(name) ? values.get(name) : before[at])),
        );
      }
    }
    if (lost < changes.length) {
      this.#change({ added, updated, deleted });
    }
    return lost;
  }

  /** By name, without the fields that are not there. */
  #values(
    columns: readonly Column[],
    row: readonly Value[],
    keep: (column: number) => boolean = () => true,
  ): Values {
    return columns.flatMap(({ name }, column) => {
      const value = row[column];
      return value !== undefined && keep(column) ? [[name, value]] : [];
    });
  }

  /** Deletions first: a new row may take the key of a deleted one. */
  changes(columns: readonly Column[]): Change[] {
    const { added, updated, deleted } = this.#state;
    const whole = (id: number): Values => this.#values(columns, this.#loaded(id));
    return [
      ...[...deleted].map((id) => ({ type: "delete" as const, row: whole(id) })),
      ...[...updated]
        .filter(([id]) => !deleted.has(id))
        .map(([id, row]) => ({
          type: "update" as const,
          row: whole(id),
          values: this.#values(columns, row, (column) => this.isUpdated(id, column)),
        })),
      ...added.map((row) => ({ type: "insert" as const, values: this.#values(columns, row) })),
    ];
  }

  // ponytail: a whole state per step, fine for edits made by hand.
  #change(change: Partial<State>): void {
    this.#past.push(this.#state);
    this.#future = [];
    this.#state = { ...this.#state, ...change };
  }

  #move(from: State[], to: State[]): void {
    const state = from.pop();
    if (state) {
      to.push(this.#state);
      this.#state = state;
    }
  }
}
