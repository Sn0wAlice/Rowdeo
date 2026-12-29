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

  /** Deletions first: a new row may take the key of a deleted one. */
  changes(columns: readonly Column[]): Change[] {
    const { added, updated, deleted } = this.#state;
    const values = (row: readonly Value[], keep: (column: number) => boolean): Values =>
      columns.flatMap(({ name }, column) => {
        const value = row[column];
        return value !== undefined && keep(column) ? [[name, value]] : [];
      });
    const whole = (id: number): Values => values(this.#loaded(id), () => true);
    return [
      ...[...deleted].map((id) => ({ type: "delete" as const, row: whole(id) })),
      ...[...updated]
        .filter(([id]) => !deleted.has(id))
        .map(([id, row]) => ({
          type: "update" as const,
          row: whole(id),
          values: values(row, (column) => this.isUpdated(id, column)),
        })),
      ...added.map((row) => ({ type: "insert" as const, values: values(row, () => true) })),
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
