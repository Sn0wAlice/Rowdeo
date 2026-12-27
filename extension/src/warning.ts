import type { Statement } from "./messages.ts";

const SHOWN = 5;
const TEXT = 80;

type Warning = NonNullable<Statement["warning"]>;

const ALONE: Record<Warning, string> = {
  UPDATE: "This UPDATE has no WHERE: it changes every row of the table.",
  DELETE: "This DELETE has no WHERE: it deletes every row of the table.",
  updateMany: "This updateMany has an empty filter: it changes every document of the collection.",
  deleteMany: "This deleteMany has an empty filter: it deletes every document of the collection.",
  $out: "This aggregate ends with $out: it replaces a whole collection.",
  $merge: "This aggregate ends with $merge: it writes in a collection.",
};

/** What to ask before a script changes every row of a table, or a whole collection. */
export function warningOf(
  statements: Statement[],
  connection: string,
): { message: string; detail: string } | undefined {
  const risky = statements.filter(({ warning }) => warning !== null);
  const [first] = risky;
  if (!first?.warning) {
    return undefined;
  }
  const isSql = risky.every(({ warning }) => warning === "UPDATE" || warning === "DELETE");
  const many = isSql
    ? "statements have no WHERE: they change or delete every row of a table."
    : "statements write in a whole collection, without a filter.";
  const message = risky.length === 1 ? ALONE[first.warning] : `${String(risky.length)} ${many}`;
  const lines = risky.slice(0, SHOWN).map(({ line, text }) => {
    const start = text.length > TEXT ? `${text.slice(0, TEXT)}…` : text;
    return `Line ${String(line)}: ${start}`;
  });
  if (risky.length > SHOWN) {
    lines.push(`And ${String(risky.length - SHOWN)} more.`);
  }
  return { message, detail: [...lines, "", `Connection: ${connection}`].join("\n") };
}
