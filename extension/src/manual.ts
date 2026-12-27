// What Rowdeo says of open transactions. Nothing here needs an editor.

export interface Open {
  connection: string;
  name: string;
  /** `failed`: the server only accepts a rollback. */
  state: "open" | "failed";
}

/** The one that the buttons act on: that of the file on screen, or else the oldest. */
export function shownOf(open: readonly Open[], current: string | undefined): Open | undefined {
  return open.find(({ connection }) => connection === current) ?? open[0];
}

/** Its text and its tooltip in the status bar. */
export function describe(
  shown: Open,
  count: number,
  current: string | undefined,
): { text: string; tooltip: string } {
  const others = count > 1 ? ` (+${String(count - 1)})` : "";
  const failed = shown.state === "failed";
  // The connection of the file is just next to it.
  const name = shown.connection === current ? "" : `: ${shown.name}`;
  const lines = [
    failed
      ? `The transaction on ${shown.name} failed: it can only be rolled back.`
      : `A transaction is open on ${shown.name}. Nothing is saved before you commit, and what it changed stays locked for the others.`,
  ];
  if (count > 1) {
    lines.push(
      `${String(count)} transactions are open. Open a file of another connection to see its own.`,
    );
  }
  return {
    text: `${failed ? "$(error) Transaction failed" : "$(git-commit) Transaction open"}${name}${others}`,
    tooltip: lines.join("\n\n"),
  };
}

/** What was going on in a window, by name of connection, in case it closes. */
export type Marks = Record<string, "open" | "committing">;

/** What became of transactions whose window, or whose process, is gone. */
export function epilogue(marks: Marks, why: string): string[] {
  return Object.entries(marks).map(([name, mark]) =>
    mark === "open"
      ? `A transaction was open on ${name} when ${why}. What was not committed was rolled back.`
      : `A transaction was being committed on ${name} when ${why}. Look at the data to know whether it was saved.`,
  );
}
