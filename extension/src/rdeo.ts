// Reads `.rdeo` documents: Markdown where the code blocks of type `rowdeo` are queries to draw.
// Nothing of VS Code here: this is tested alone.

import { lexer, walkTokens, type Token } from "marked";
import { hash, isName, linkBlocks, parseLinks } from "./linked.ts";
import type { Answer, Block, Picture } from "./messages.ts";

/** Beyond this, reading the text again at each change would slow the editor down. */
const MAX_LENGTH = 1_000_000;

/** What each picture can be told. */
const PICTURES: Record<Picture, readonly string[]> = {
  bars: ["x", "y", "order"],
  lines: ["x", "y"],
  areas: ["x", "y"],
  pie: ["x", "y", "order"],
  donut: ["x", "y", "order"],
  points: ["x", "y"],
  calendar: ["x", "y"],
  number: ["y"],
  table: [],
};
const SETTINGS = ["connection", "chart", "title", "x", "y", "order", "name", "values"];
const EXAMPLE = "Leave an empty line between the settings and the query.";

export interface Rdeo {
  /** As marked reads it, with a `rowdeo` token in place of each block. */
  content: Token[];
  blocks: Block[];
}

export function parseDocument(text: string): Rdeo {
  if (text.length > MAX_LENGTH) {
    throw new Error("This document is too long to show: over a million characters.");
  }
  const content: Token[] = [...lexer(text)];
  const blocks: Block[] = [];
  void walkTokens(content, (token) => {
    if (token.type === "code" && /^rowdeo(\s|$)/.test(String(token["lang"] ?? ""))) {
      const block = parseBlock(String(token["text"]));
      Object.assign(token, { type: "rowdeo", index: blocks.length });
      blocks.push(block);
    }
  });
  return { content, blocks: linkBlocks(blocks) };
}

/** Settings, one `name: value` per line, then an empty line, then the query. */
export function parseBlock(text: string): Block {
  const lines = text.split(/\r?\n/);
  const start = lines.findIndex((line) => line.trim() !== "");
  const gap = lines.findIndex((line, i) => i > start && line.trim() === "");
  const head = lines.slice(Math.max(start, 0), gap < 0 ? lines.length : gap);
  const sql = gap < 0 ? "" : lines.slice(gap).join("\n").trim();
  const errors: string[] = [];
  const settings = new Map<string, string>();
  for (const line of head) {
    const [, name = "", value = ""] = /^\s*(\w+)\s*:(.*)$/.exec(line) ?? [];
    const key = name.toLowerCase();
    if (key === "") {
      errors.push(`This line is not a setting: ${line.trim()}\n${EXAMPLE}`);
      break;
    }
    if (!SETTINGS.includes(key)) {
      errors.push(`There is no setting called "${name}"\nThe settings are ${list(SETTINGS)}.`);
    } else if (settings.has(key)) {
      errors.push(`The setting "${key}" is there twice`);
    }
    settings.set(key, value.trim());
  }
  const setting = (name: string): string | null => settings.get(name) || null;
  const connection = setting("connection") ?? "";
  const named = setting("chart")?.toLowerCase() ?? null;
  const chart = named !== null && Object.hasOwn(PICTURES, named) ? (named as Picture) : null;
  if (connection === "") {
    errors.push(
      'This block does not say which connection to use\nAdd a line such as "connection: Name of the connection".',
    );
  }
  if (named !== null && chart === null) {
    errors.push(
      `There is no chart called "${named}"\nChoose ${list(Object.keys(PICTURES), "or")}.`,
    );
  }
  const useless =
    chart &&
    ["x", "y", "order"].find((name) => settings.has(name) && !PICTURES[chart].includes(name));
  if (useless) {
    errors.push(`The setting "${useless}" does nothing with "chart: ${chart}"\nRemove it.`);
  }
  const order = setting("order")?.toLowerCase() ?? null;
  if (order !== null && order !== "largest" && order !== "rows") {
    errors.push(`There is no order called "${order}"\nChoose largest or rows.`);
  }
  const name = setting("name");
  if (name !== null && !isName(name)) {
    errors.push(`"${name}" cannot be the name of a block\nUse letters, digits, "_" and "-".`);
  }
  const values = setting("values");
  const { links, error } = values === null ? { links: [], error: null } : parseLinks(values);
  if (error !== null) {
    errors.push(error);
  }
  if (sql === "") {
    errors.push(`This block has no query\n${EXAMPLE}`);
  }
  return {
    key: hash(connection, sql),
    connection,
    sql,
    title: setting("title") ?? "",
    chart,
    x: setting("x"),
    y: setting("y"),
    order: order === "largest" || order === "rows" ? order : null,
    name,
    links,
    first: [],
    error: errors[0] ?? null,
  };
}

function list(names: string[], word = "and"): string {
  return `${names.slice(0, -1).join(", ")} ${word} ${names.at(-1) ?? ""}`;
}

/** An answer as it is kept, with what finds its block again. */
export interface Kept extends Answer {
  /** Of the block, when it ran. */
  key: string;
  title: string;
  index: number;
  /** Ids of the answers that gave it values, and of those before them. */
  from?: string[];
  columns: string[];
  rows: (string | null)[][];
}

/**
 * The answer to show in each block: the one of its query, or the one it had before its query was
 * changed. That one is found by its title, then by its place in the document.
 */
export function matchAnswers(blocks: Block[], kept: Kept[]): (Kept | undefined)[] {
  const found = blocks.map(({ key }) => kept.find((answer) => answer.key === key));
  const free = new Set(kept.filter((answer) => !found.includes(answer)));
  const claim = (same: (answer: Kept, block: Block, index: number) => boolean): void => {
    blocks.forEach((block, index) => {
      const answer = found[index] ? undefined : [...free].find((one) => same(one, block, index));
      if (answer) {
        found[index] = answer;
        free.delete(answer);
      }
    });
  };
  claim(({ title }, block) => title !== "" && title === block.title);
  claim((answer, block, index) => answer.index === index && answer.title === block.title);
  return found;
}
