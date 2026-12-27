// Blocks of a document that take values from others: in which order they run, what one gives to the
// next, and what the user agreed to send from one connection to another. Tested alone.

import { createHash } from "node:crypto";
import type { Block, Connection, Link } from "./messages.ts";
import type { Kept } from "./rdeo.ts";

/** As in rowdeo-core (`list::MAX_VALUES`), which refuses more. */
const MAX_VALUES = 1000;
const NAME = String.raw`[\p{L}_][\p{L}\p{N}_-]*`;
const EXAMPLE = 'Write "values: ids = failed.customer_id", then IN (:ids) in the query.';

export const hash = (...parts: unknown[]): string =>
  createHash("sha256").update(JSON.stringify(parts)).digest("hex");

export function isName(text: string): boolean {
  return new RegExp(`^${NAME}$`, "u").test(text);
}

/** `ids = failed.customer_id, days = late.day` */
export function parseLinks(text: string): { links: Link[]; error: string | null } {
  const links: Link[] = [];
  for (const part of text.split(",")) {
    const [, parameter = "", from = "", column = ""] =
      new RegExp(String.raw`^\s*:?([A-Za-z_]\w*)\s*=\s*(${NAME})\s*\.(.+)$`, "u").exec(part) ?? [];
    if (parameter === "" || column.trim() === "") {
      return { links, error: `These values cannot be read: ${part.trim()}\n${EXAMPLE}` };
    }
    if (links.some((link) => link.parameter === parameter)) {
      return { links, error: `The values "${parameter}" are there twice\nGive each a name.` };
    }
    links.push({ parameter, from, column: column.trim() });
  }
  return { links, error: null };
}

/** Finds the blocks that each one needs, and says which ones never can run. */
export function linkBlocks(blocks: Block[]): Block[] {
  const linked = blocks.map((block) => ({ ...block }));
  const fail = (block: Block, error: string): void => {
    block.error ??= error;
  };
  const named = new Map<string, number>();
  linked.forEach((block, index) => {
    if (block.name === null) {
      return;
    }
    const other = linked[named.get(block.name) ?? -1];
    if (other) {
      for (const one of [other, block]) {
        fail(one, `Several blocks are called "${one.name ?? ""}"\nGive each a name of its own.`);
      }
    } else {
      named.set(block.name, index);
    }
  });

  const done = new Set<number>();
  const visit = (index: number, path: number[]): void => {
    const block = linked[index];
    const loop = path.includes(index) ? path.slice(path.indexOf(index)) : undefined;
    if (loop) {
      const names = [...loop, index].map((one) => linked[one]?.name ?? "").join(" → ");
      for (const one of loop.flatMap((at) => linked[at] ?? [])) {
        fail(one, `These blocks wait for each other: ${names}\nOne of them must run first.`);
      }
    }
    if (!block || loop || done.has(index)) {
      return;
    }
    const first = new Set<number>();
    const keys: string[] = [];
    for (const { from } of block.links) {
      const at = named.get(from);
      const source = at === undefined ? undefined : linked[at];
      if (at === undefined || !source) {
        fail(block, `No block is called "${from}"\nAdd "name: ${from}" to the one to use.`);
        continue;
      }
      visit(at, [...path, index]);
      if (source.error !== null) {
        fail(block, `"${from}" cannot run, and this block needs its values`);
      }
      source.first.forEach((one) => first.add(one));
      first.add(at);
      keys.push(source.key);
    }
    if (block.links.length > 0) {
      // Another query before this one gives another answer.
      block.key = hash(block.connection, block.sql, block.links, keys);
      block.first = [...first];
    }
    done.add(index);
  };
  linked.forEach((_, index) => {
    visit(index, []);
  });
  return linked;
}

/** Each value once: a list says which values to look for, not how many times. */
export function listOf(
  { columns, rows, complete }: Pick<Kept, "columns" | "rows" | "complete">,
  { from, column }: Link,
): { values: string[]; note: string } {
  const at = columns.indexOf(column);
  if (at < 0) {
    const names = columns.slice(0, 20).join(", ") + (columns.length > 20 ? "…" : "");
    throw new Error(`"${from}" has no column called "${column}"\nIt has ${names}.`);
  }
  if (columns.includes(column, at + 1)) {
    throw new Error(
      `"${from}" has several columns called "${column}"\nGive the one to use a name of its own.`,
    );
  }
  if (!complete) {
    throw new Error(
      `"${from}" has more rows than a document reads, so values would be missing\nMake it return fewer rows.`,
    );
  }
  const found = rows.flatMap((row) => row[at] ?? []);
  const values = [...new Set(found)];
  if (values.length > MAX_VALUES) {
    throw new Error(
      `"${from}" gives ${values.length.toLocaleString("en-US")} different values of ${column}, and a list has ${MAX_VALUES.toLocaleString("en-US")} at most\nNothing was sent. Make it return fewer values.`,
    );
  }
  const count = (number: number, what: string): string[] =>
    number > 0 ? [`${number.toLocaleString("en-US")} ${what}`] : [];
  const left = [
    ...count(found.length - values.length, "repeated"),
    ...count(rows.length - found.length, "NULL"),
  ];
  const note = `Looked for ${String(values.length)} ${values.length === 1 ? "value" : "values"} of ${column} from "${from}"`;
  return { values, note: left.length > 0 ? `${note}, without ${left.join(" and ")}` : note };
}

/** Whether a block before it ran again since: its answer comes from values that are gone. */
export function isOld(blocks: Block[], answers: (Kept | undefined)[], index: number): boolean {
  const answer = answers[index];
  const from = answer?.from;
  if (!from) {
    return false;
  }
  return (blocks[index]?.first ?? []).some((at) => {
    const source = answers[at];
    return source !== undefined && source.key === blocks[at]?.key && !from.includes(source.id);
  });
}

/** All that decides where a connection leads, and what it is called. */
export const identityOf = (connection: Connection): string =>
  hash(Object.entries(connection).sort(([a], [b]) => (a < b ? -1 : 1)));

/** What the user agrees to: these queries, this column, and these two connections. */
export function markOf(
  document: string,
  link: Link,
  [source, target]: [Block, Block],
  [from, to]: [string, string],
): string {
  return hash(document, link, source.key, target.key, from, to);
}

interface Memory {
  get(key: string): string[] | undefined;
  update(key: string, value: string[]): PromiseLike<void>;
}

/** What the user agreed to, on this computer only. Hashes: they say nothing of what it was. */
export class Agreements {
  static readonly #key = "documentLinks";
  readonly #memory: Memory;

  constructor(memory: Memory) {
    this.#memory = memory;
  }

  has(mark: string): boolean {
    return this.#memory.get(Agreements.#key)?.includes(mark) === true;
  }

  /** The oldest ones go: Rowdeo then asks again. */
  async add(marks: string[]): Promise<void> {
    const known = this.#memory.get(Agreements.#key) ?? [];
    const all = [...new Set([...known, ...marks])];
    await this.#memory.update(Agreements.#key, all.slice(-1000));
  }

  async clear(): Promise<void> {
    await this.#memory.update(Agreements.#key, []);
  }
}
