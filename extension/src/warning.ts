import type { Statement } from "./messages.ts";

const SHOWN = 5;
const TEXT = 80;

/** What to ask before a script changes every row of a table. */
export function warningOf(
  statements: Statement[],
  connection: string,
): { message: string; detail: string } | undefined {
  const risky = statements.filter(({ warning }) => warning !== null);
  const [first] = risky;
  if (!first?.warning) {
    return undefined;
  }
  const does = first.warning === "DELETE" ? "deletes" : "changes";
  const message =
    risky.length === 1
      ? `This ${first.warning} has no WHERE: it ${does} every row of the table.`
      : `${String(risky.length)} statements have no WHERE: they change or delete every row of a table.`;
  const lines = risky.slice(0, SHOWN).map(({ line, text }) => {
    const start = text.length > TEXT ? `${text.slice(0, TEXT)}…` : text;
    return `Line ${String(line)}: ${start}`;
  });
  if (risky.length > SHOWN) {
    lines.push(`And ${String(risky.length - SHOWN)} more.`);
  }
  return { message, detail: [...lines, "", `Connection: ${connection}`].join("\n") };
}
