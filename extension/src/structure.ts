import * as vscode from "vscode";
import { among, inOrder, notesOf, scriptOf, type Piece } from "../webview/aligning.ts";
import type { Place } from "./design.ts";
import { errorMessage } from "./form.ts";
import type {
  Aligned,
  Connection,
  FromStructure,
  Node,
  StructureGap,
  ToStructure,
  UnlikeTable,
  Wanted,
} from "./messages.ts";
import { pickPlace } from "./pick.ts";
import { SidecarError } from "./sidecar.ts";
import type { Services } from "./sources.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";

/** What holds tables. */
interface Side {
  connection: Connection;
  path: string[];
}

interface Uses {
  /** Opens the form of a table, which alone changes it, and calls `changed` once it ran. */
  review: (
    connection: Connection,
    place: Omit<Place, "connection">,
    changed: () => void,
  ) => Promise<void>;
  openSql: (connection: Connection, sql: string) => Promise<void>;
}

/** What the page shows, with how the tables were. */
interface Found extends UnlikeTable {
  path: string[];
  gap: StructureGap | undefined;
}

/** How many tables are read at once. */
const AT_ONCE = 4;

const wordsOf = ({ connection, path }: Side): string[] => [connection.name, ...path];

/** Asks for the other side, then opens the page. It only reads: `review` changes. */
export async function openStructure(
  { extensionUri, sidecar, connections }: Services,
  first: Side,
  { review, openSql }: Uses,
): Promise<void> {
  const { driver } = first.connection;
  const product = (await sidecar.products()).find(({ id }) => id === driver);
  const level = product?.capabilities.newTable;
  if (!product || !level) {
    throw new Error("Rowdeo cannot compare the tables of this database.");
  }
  const same = connections
    .list()
    .filter((own) => own.driver === driver)
    // A connection that holds the tables itself has nothing else to compare with.
    .filter(({ id }) => level !== "connection" || id !== first.connection.id);
  if (same.length === 0) {
    throw new Error(`There is no other ${product.name} connection to compare with.`);
  }
  const title = `Compare the structure of ${wordsOf(first).join(" › ")} with`;
  const second = await pickPlace(extensionUri, sidecar, connections, title, same, level);
  if (!second) {
    return;
  }
  if (
    second.connection.id === first.connection.id &&
    second.path.join("\0") === first.path.join("\0")
  ) {
    throw new Error("This is the same one: choose another to compare with.");
  }

  let [source, target]: [Side, Side] = [first, second];
  const root = webviewRoot(extensionUri);
  const panel = vscode.window.createWebviewPanel(
    "rowdeo.structure",
    `Structure: ${first.path.at(-1) ?? first.connection.name}`,
    vscode.ViewColumn.Active,
    { enableScripts: true, localResourceRoots: [root], retainContextWhenHidden: true },
  );
  panel.iconPath = new vscode.ThemeIcon("git-compare");
  let closed = false;
  const post = (message: ToStructure): void => {
    if (!closed) {
      void panel.webview.postMessage(message);
    }
  };
  const { language } = product.syntax;
  let tables: Found[] = [];
  /** Only the last comparison counts. */
  let turn = 0;

  const at = async ({ connection, path }: Side, table: string): Promise<object> => ({
    sessionId: await connections.session(connection.id),
    path: [...path, table],
  });
  const both = async (name: string, create: boolean): Promise<object> => ({
    source: await at(source, name),
    target: await at(target, name),
    create,
  });

  const namesIn = async ({ connection, path }: Side): Promise<string[]> => {
    const sessionId = await connections.session(connection.id);
    const { nodes } = await sidecar.request<{ nodes: Node[] }>("introspect", { sessionId, path });
    return nodes.filter(({ kind }) => kind === "table").map(({ name }) => name);
  };

  const read = async (name: string, missing: boolean): Promise<Found> => {
    const path = [...target.path, name];
    try {
      const pair = await both(name, missing);
      const gap = await sidecar.request<StructureGap>("compareTable", pair);
      const { differences, reason } = gap;
      return { name, missing, path, gap, differences, reason };
    } catch (error) {
      if (error instanceof SidecarError && error.kind === "connection") {
        throw error;
      }
      const reason = errorMessage(error);
      return { name, missing, path, gap: undefined, differences: [], reason };
    }
  };

  const compare = async (): Promise<void> => {
    turn += 1;
    const own = turn;
    const isOld = (): boolean => closed || own !== turn;
    post({ type: "comparing", done: 0, total: 0 });
    try {
      const [wanted, there] = await Promise.all([namesIn(source), namesIn(target)]);
      const known = new Set(there);
      const all: Found[] = [];
      const waiting = [...wanted];
      const work = async (): Promise<void> => {
        for (let name = waiting.shift(); name !== undefined; name = waiting.shift()) {
          const found = await read(name, !known.has(name));
          if (isOld()) {
            waiting.length = 0;
            return;
          }
          all.push(found);
          post({ type: "comparing", done: all.length, total: wanted.length });
        }
      };
      try {
        await Promise.all(Array.from({ length: AT_ONCE }, work));
      } finally {
        waiting.length = 0;
      }
      if (isOld()) {
        return;
      }
      const unlike = all.filter(
        ({ missing, differences, reason }) => missing || differences.length > 0 || reason !== null,
      );
      unlike.sort((a, b) => (a.name < b.name ? -1 : 1));
      tables = unlike;
      const names = new Set(wanted);
      post({
        type: "compared",
        source: wordsOf(source),
        target: wordsOf(target),
        language,
        writable: !target.connection.readOnly,
        tables: tables.map(({ name, missing, differences, reason }) => ({
          name,
          missing,
          differences,
          reason,
        })),
        same: wanted.length - unlike.length,
        extra: there.filter((name) => !names.has(name)),
      });
    } catch (error) {
      if (!isOld()) {
        post({ type: "failed", message: errorMessage(error) });
      }
    }
  };

  const align = async (
    { name, missing, gap }: Found,
    chosen: number[],
    without: string[][] = [],
  ): Promise<Aligned> => {
    const pair = await both(name, missing);
    const wish = { chosen, without, state: gap?.state ?? ["", ""] };
    return sidecar.request<Aligned>("alignTable", { ...pair, ...wish });
  };

  const absent = (): string[][] => tables.filter(({ missing }) => missing).map(({ path }) => path);

  const writeScript = async (wanted: Wanted[]): Promise<void> => {
    const asked = wanted.flatMap(({ table, chosen }) => {
      const found = tables[table];
      return found ? [{ ...found, refers: found.gap?.refers ?? [], chosen }] : [];
    });
    const { connection, path } = target;
    const names = [source, target].map((side) => wordsOf(side).join(" › "));
    const [model = "", changed = ""] = names;
    let left = absent();
    const pieces: Piece[] = [];
    // New tables first: the others may refer to them.
    const created = inOrder(asked.filter(({ missing }) => missing));
    for (const found of [...created, ...asked.filter(({ missing }) => !missing)]) {
      const { name, path, chosen, missing } = found;
      try {
        const made = await align(found, chosen, missing ? left : []);
        pieces.push({ name, made });
        if (missing) {
          left = left.filter((other) => among([path], [other]).length === 0);
        }
      } catch (error) {
        pieces.push({ name, made: errorMessage(error) });
      }
    }
    const intro = `Brings ${changed} to the structure of ${model}.\nWritten by Rowdeo. Nothing ran: read it first.`;
    await openSql(await connections.at(connection, path), scriptOf(intro, pieces, language));
    const failed = pieces.filter(({ made }) => typeof made === "string").length;
    const message =
      failed === 0
        ? "The script is open in an editor. Nothing ran."
        : `The script is open in an editor, without ${String(failed)} of the tables: it says why. Nothing ran.`;
    post({ type: "script", message, failed: failed > 0 });
  };

  panel.webview.onDidReceiveMessage(async (message: FromStructure) => {
    switch (message.type) {
      case "swap":
        [source, target] = [target, source];
        await compare();
        return;
      case "ready":
      case "again":
        await compare();
        return;
      case "script":
        try {
          await writeScript(message.wanted);
        } catch (error) {
          post({ type: "script", message: errorMessage(error), failed: true });
        }
        return;
      case "sql":
      case "review":
        break;
    }
    const { table, chosen, turn: asked } = message;
    const found = tables[table];
    if (!found) {
      return;
    }
    const { connection } = target;
    const own = turn;
    try {
      const made = await align(found, chosen);
      if (own !== turn) {
        return;
      }
      if (message.type === "review") {
        const { name, missing: create, gap } = found;
        const { draft } = made;
        const start = { type: "draft" as const, name, draft, state: gap?.state[1] ?? "" };
        const path = create ? found.path.slice(0, -1) : found.path;
        await review(connection, { path, create, start }, () => {
          if (!closed) {
            void compare();
          }
        });
        return;
      }
      const { statements, lost } = made;
      const others = absent().filter((path) => among([path], [found.path]).length === 0);
      const notes = notesOf(made, others);
      post({ type: "sql", table, turn: asked, statements, notes, lost });
    } catch (error) {
      if (own === turn) {
        post({ type: "noSql", table, turn: asked, message: errorMessage(error) });
      }
    }
  });
  panel.onDidDispose(() => {
    closed = true;
  });
  panel.webview.html = webviewHtml(panel.webview, root, "structure");
}
