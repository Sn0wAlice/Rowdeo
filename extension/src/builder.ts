import * as vscode from "vscode";
import { at } from "./account.ts";
import { errorMessage } from "./form.ts";
import type {
  BuilderJoin,
  BuilderTable,
  Composed,
  Connection,
  Draft,
  FilterColumn,
  FromBuilder,
  Node,
  Relation,
  ToBuilder,
} from "./messages.ts";
import { pickTable } from "./pick.ts";
import { nameOf } from "./relations.ts";
import type { Services } from "./sources.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";

/** What the user can do with the statement: it is a query like any other. */
interface Uses {
  run: (connection: Connection, sql: string) => Promise<void>;
  edit: (connection: Connection, sql: string) => Promise<unknown>;
}

interface Added {
  path: string[];
  join: BuilderJoin | null;
}

/** Opens the page that writes a SELECT from tables. It never reads one back. */
export class Builder {
  readonly #services: Services;
  readonly #uses: Uses;

  constructor(services: Services, uses: Uses) {
    this.#services = services;
    this.#uses = uses;
  }

  /** Asks for what is missing, then opens the page. */
  async start(connection?: Connection, path?: string[]): Promise<void> {
    const { extensionUri, sidecar, connections } = this.#services;
    const products = await connections.products();
    const can = ({ driver }: Connection): boolean =>
      products.find(({ id }) => id === driver)?.capabilities.builder === true;
    const among = (connection ? [connection] : connections.list()).filter(can);
    if (among.length === 0) {
      throw new Error("Rowdeo cannot build queries for the databases of your connections yet.");
    }
    const chosen =
      connection && path
        ? { connection, path }
        : await pickTable(extensionUri, sidecar, connections, "Build a Query", among);
    if (!chosen) {
      return;
    }
    const on = at(chosen.connection, chosen.path);
    const table = await vscode.window.withProgress(
      { location: vscode.ProgressLocation.Window, title: "Reading the columns…" },
      () => this.#describe(on, chosen.path),
    );
    this.#open(on, table);
  }

  async #describe(connection: Connection, path: string[]): Promise<BuilderTable> {
    const { sidecar, connections } = this.#services;
    const sessionId = await connections.session(connection.id);
    const table = { sessionId, path };
    // Refuses a table that the queries of the connection cannot read.
    const tables = [{ path, join: null }];
    const alone: Draft = { tables, columns: [], conditions: [], sorts: [], limit: null };
    await sidecar.request("compose", { sessionId, draft: alone });
    const [{ nodes }, filters] = await Promise.all([
      sidecar.request<{ nodes: Node[] }>("introspect", table),
      sidecar.request<{ columns: FilterColumn[]; days: boolean }>("filters", table),
    ]);
    const columns = nodes.map(({ name, detail }) => ({
      name,
      typeName: detail ?? "",
      filter: filters.columns.find((column) => column.name === name) ?? null,
    }));
    return { path, columns, days: filters.days };
  }

  async #relations(connection: Connection, path: string[]): Promise<Relation[]> {
    const { sidecar, connections } = this.#services;
    const sessionId = await connections.session(connection.id);
    const answer = await sidecar.request<{ relations: Relation[] }>("relations", {
      sessionId,
      path,
    });
    return answer.relations;
  }

  /** The tables that have a link with those of the query, or any other one. */
  async #pick(connection: Connection, paths: string[][]): Promise<Added | undefined> {
    const { extensionUri, sidecar, connections } = this.#services;
    const title = "Add a Table";
    interface Item extends vscode.QuickPickItem {
      relation?: Relation;
      choose: () => Promise<Added | undefined>;
    }
    const linked = async (): Promise<Item[]> => {
      const all = await Promise.all(paths.map((path) => this.#relations(connection, path)));
      const items: Item[] = all.flatMap((relations, to) =>
        relations.map((relation) => {
          const from = paths[to] ?? [];
          const name = nameOf(relation, from);
          const on = relation.others.map((here, at) => ({
            here,
            to,
            there: relation.columns[at] ?? "",
          }));
          const pairs = on.map(
            ({ here, there }) => `${from.at(-1) ?? ""}.${there} = ${name}.${here}`,
          );
          const { guessed, incoming, path } = relation;
          const icon = guessed ? "question" : incoming ? "arrow-left" : "arrow-right";
          return {
            label: name,
            description: pairs.join(", "),
            iconPath: new vscode.ThemeIcon(icon),
            relation,
            choose: () => Promise.resolve({ path, join: { on, keepAll: false, guessed } }),
          };
        }),
      );
      const group = (label: string, guessed: boolean): Item[] => {
        const own = items.filter(({ relation }) => relation?.guessed === guessed);
        const separator: Item = {
          label,
          kind: vscode.QuickPickItemKind.Separator,
          choose: () => Promise.resolve(undefined),
        };
        return own.length > 0 ? [separator, ...own] : [];
      };
      return [
        {
          label: "Another Table…",
          iconPath: new vscode.ThemeIcon("table"),
          choose: async () => {
            const picked = await pickTable(extensionUri, sidecar, connections, title, [connection]);
            return (
              picked && { path: picked.path, join: await this.#join(connection, picked, paths) }
            );
          },
        },
        ...group("Declared by the database", false),
        ...group("Not declared: guessed from the names", true),
      ];
    };
    const placeHolder = "Choose a table to join";
    const options = { title, placeHolder, matchOnDescription: true };
    const picked = await vscode.window.showQuickPick(linked(), options);
    return picked?.choose();
  }

  /** The first link of a table with those of the query: a declared one if there is any. */
  async #join(
    connection: Connection,
    { path }: { path: string[] },
    paths: string[][],
  ): Promise<BuilderJoin | null> {
    const same = JSON.stringify;
    for (const { path: other, columns, others, guessed } of await this.#relations(
      connection,
      path,
    )) {
      const to = paths.findIndex((path) => same(path) === same(other));
      if (to >= 0) {
        const on = columns.map((here, at) => ({ here, to, there: others[at] ?? "" }));
        return { on, keepAll: false, guessed };
      }
    }
    return null;
  }

  #open(first: Connection, table: BuilderTable): void {
    const { extensionUri, sidecar, connections } = this.#services;
    /** As it is now: it may have been edited. */
    const connection = (): Connection => connections.get(first.id) ?? first;
    const root = webviewRoot(extensionUri);
    const panel = vscode.window.createWebviewPanel(
      "rowdeo.builder",
      `Query Builder: ${first.name}`,
      vscode.ViewColumn.Active,
      { enableScripts: true, localResourceRoots: [root], retainContextWhenHidden: true },
    );
    panel.iconPath = new vscode.ThemeIcon("type-hierarchy-sub");
    let closed = false;
    const post = (message: ToBuilder): void => {
      if (!closed) {
        void panel.webview.postMessage(message);
      }
    };
    const compose = async (draft: Draft): Promise<Composed> => {
      const sessionId = await connections.session(first.id);
      return sidecar.request<Composed>("compose", { sessionId, draft });
    };
    const answer = async (message: FromBuilder): Promise<void> => {
      switch (message.type) {
        case "ready": {
          const { name, readOnly } = connection();
          post({ type: "open", connection: name, readOnly });
          post({ type: "table", table, join: null });
          break;
        }
        case "add": {
          const added = await this.#pick(connection(), message.paths);
          if (added) {
            const table = await this.#describe(connection(), added.path);
            post({ type: "table", table, join: added.join });
          } else {
            post({ type: "kept" });
          }
          break;
        }
        case "compose": {
          const { id, draft } = message;
          try {
            post({ type: "composed", id, ...(await compose(draft)) });
          } catch (error) {
            post({ type: "refused", id, message: errorMessage(error) });
          }
          break;
        }
        case "filter": {
          // The page only wants to know whether the values can be written.
          const { id, path, column, test } = message;
          try {
            const sessionId = await connections.session(first.id);
            const params = { sessionId, path, column, test };
            const { filter } = await sidecar.request<{ filter: string }>("filter", params);
            post({ type: "filter", id, filter, error: "" });
          } catch (error) {
            post({ type: "filter", id, filter: null, error: errorMessage(error) });
          }
          break;
        }
        case "run":
          await this.#uses.run(connection(), (await compose(message.draft)).sql);
          break;
        case "edit":
          await this.#uses.edit(connection(), `${(await compose(message.draft)).sql};\n`);
          break;
      }
    };
    panel.webview.onDidReceiveMessage(async (message: FromBuilder) => {
      try {
        await answer(message);
      } catch (error) {
        post({ type: "failed", message: errorMessage(error) });
      }
    });
    panel.onDidDispose(() => {
      closed = true;
    });
    panel.webview.html = webviewHtml(panel.webview, root, "builder");
  }
}
