import * as vscode from "vscode";
import type { FromTable, Relation } from "./messages.ts";
import { leading, nameOf, wantedBy } from "./relations.ts";
import type { Sidecar } from "./sidecar.ts";

type Follow = Extract<FromTable, { type: "follow" }>;

interface Choice extends vscode.QuickPickItem {
  relation?: Relation;
}

const LONGEST = 40;

/** A foreign key of the clicked cell leads to its only table at once. A guess is always a choice. */
async function choose(
  links: Relation[],
  path: string[],
  { column, columns, row }: Follow,
  refocus: () => void,
): Promise<Relation | undefined> {
  const [only, ...others] = links;
  if (column !== null && only && !only.guessed && others.length === 0) {
    return only;
  }
  const group = (label: string, wanted: (relation: Relation) => boolean): Choice[] => {
    const items = links.filter(wanted).map((relation) => {
      const there = wantedBy(relation, columns, row);
      const equal = there.columns.map(({ name }, i) => {
        const value = there.row[i] ?? "";
        const cut = value.length > LONGEST ? `${value.slice(0, LONGEST)}…` : value;
        return `${name} = ${cut.replaceAll(/\s+/g, " ")}`;
      });
      const icon = relation.guessed ? "question" : relation.incoming ? "arrow-left" : "arrow-right";
      return {
        label: nameOf(relation, path),
        iconPath: new vscode.ThemeIcon(icon),
        description: equal.join(", "),
        relation,
      };
    });
    const separator = { label, kind: vscode.QuickPickItemKind.Separator };
    return items.length > 0 ? [separator, ...items] : [];
  };
  const picked = await vscode.window.showQuickPick(
    [
      ...group("This row refers to", ({ guessed, incoming }) => !guessed && !incoming),
      ...group("Refer to this row", ({ guessed, incoming }) => !guessed && incoming),
      ...group("Not declared: guessed from the names", ({ guessed }) => guessed),
    ],
    { title: "Related Rows", placeHolder: "Choose a table", matchOnDescription: true },
  );
  if (!picked) {
    refocus();
  }
  return picked?.relation;
}

/** Asks for a link if there are several. Returns the other table, and the filter of its rows. */
export async function follow(
  sidecar: Sidecar,
  sessionId: string,
  path: string[],
  relations: Relation[],
  request: Follow,
  refocus: () => void,
): Promise<{ path: string[]; filter: string } | undefined> {
  const { columns, row, column } = request;
  const links = leading(relations, columns, row, column);
  const relation = links.length > 0 ? await choose(links, path, request, refocus) : undefined;
  if (!relation) {
    return undefined;
  }
  const params = { sessionId, ...wantedBy(relation, columns, row) };
  const { filter } = await sidecar.request<{ filter: string }>("related", params);
  return { path: relation.path, filter };
}
