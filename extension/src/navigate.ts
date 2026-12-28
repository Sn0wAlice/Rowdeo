// What asks how to find one's way in the tree: a table by its name, a layout, a filter.

import * as vscode from "vscode";
import type { Connections } from "./connections.ts";
import { errorMessage } from "./form.ts";
import type { Connection, Node } from "./messages.ts";
import { pickConnection } from "./pick.ts";
import { tablesBelow } from "./search.ts";
import { LAYOUTS, type Layout, type Shapes } from "./shaping.ts";
import type { Sidecar } from "./sidecar.ts";
import { ICONS } from "./tree.ts";

interface Services {
  extensionUri: vscode.Uri;
  sidecar: Sidecar;
  connections: Connections;
}

interface Choice extends vscode.QuickPickItem {
  open?: () => Thenable<unknown>;
}

/** The list grows while the server answers. */
const REFRESH_MS = 200;

/**
 * Offers every table, view, procedure and function of a connection by name, and opens the one that
 * the user picks. Without a place, looks in all the connections that are open.
 */
// ponytail: reads the names again each time. Keep them if big servers make this slow.
export async function goToObject(
  { extensionUri, sidecar, connections }: Services,
  place?: { connection: Connection; path?: string[]; node?: Node },
): Promise<void> {
  const title = "Go to Table or Routine";
  let among = place
    ? [place.connection]
    : connections.list().filter(({ id }) => connections.isConnected(id));
  if (among.length === 0) {
    const [only, ...others] = connections.list();
    const chosen =
      only && others.length === 0
        ? only
        : await pickConnection(extensionUri, title, connections.list());
    among = chosen ? [chosen] : [];
  }
  if (among.length === 0) {
    return;
  }

  const products = await sidecar.products();
  const items: Choice[] = [];
  const failed: Choice[] = [];
  const stop = new AbortController();
  const input = vscode.window.createQuickPick<Choice>();
  input.title = place
    ? `${title} in ${[place.connection.name, ...(place.path ?? [])].join(" › ")}`
    : title;
  input.placeholder = "Type a part of its name";
  input.matchOnDescription = true;
  input.keepScrollPosition = true;
  input.busy = true;
  const show = (): void => {
    if (!stop.signal.aborted) {
      const [active] = input.activeItems;
      input.items = [...items, ...failed];
      // New names must not move what the user is about to open.
      if (active && input.items.includes(active)) {
        input.activeItems = [active];
      }
    }
  };
  const timer = setInterval(() => {
    if (input.items.length !== items.length + failed.length) {
      show();
    }
  }, REFRESH_MS);

  const read = async (connection: Connection): Promise<void> => {
    const sessionId = await connections.session(connection.id);
    const within = products.find(({ id }) => id === connection.driver)?.capabilities.routines
      ?.within;
    const ask = <T>(method: string, params: object): Promise<T> =>
      sidecar.request<T>(method, { sessionId, ...params });
    const add = (path: string[], node: Node, open: () => Thenable<unknown>): void => {
      const parents = [...(among.length > 1 ? [connection.name] : []), ...path.slice(0, -1)];
      items.push({
        label: node.name,
        description: parents.join(" › "),
        iconPath: new vscode.ThemeIcon(ICONS[node.kind]),
        open,
      });
    };
    const missed = (path: string[], reason: string): void => {
      const label = `Not listed: ${[connection.name, ...path].join(" › ")}`;
      const iconPath = new vscode.ThemeIcon("warning");
      failed.push({ label, detail: reason, iconPath, alwaysShow: true });
    };
    const routines = async (path: string[]): Promise<void> => {
      if (stop.signal.aborted) {
        return;
      }
      try {
        const { nodes } = await ask<{ nodes: Node[] }>("routines", { path });
        for (const node of nodes) {
          const element = { type: "node", connection, path: [...path, node.name], node };
          add(element.path, node, () =>
            vscode.commands.executeCommand("rowdeo.openRoutine", element),
          );
        }
      } catch (error) {
        missed([...path, "procedures and functions"], errorMessage(error));
      }
    };
    const top = place?.path ?? [];
    await tablesBelow(ask, top, stop.signal, {
      table: ({ path, node }) => {
        add(path, node, () =>
          vscode.commands.executeCommand("rowdeo.openTable", connection, path, ICONS[node.kind]),
        );
      },
      left: ({ path }, reason) => {
        missed(path, reason);
      },
      listed: ({ path, kind }) => (kind === within ? routines(path) : undefined),
    });
    if (within === (place?.node?.kind ?? "connection")) {
      await routines(top);
    }
  };

  const reading = Promise.all(
    among.map((connection) =>
      read(connection).catch((error: unknown) => {
        const label = `Not listed: ${connection.name}`;
        const iconPath = new vscode.ThemeIcon("warning");
        failed.push({ label, detail: errorMessage(error), iconPath, alwaysShow: true });
      }),
    ),
  ).then(() => {
    if (!stop.signal.aborted) {
      clearInterval(timer);
      input.busy = false;
      show();
      if (items.length === 0 && failed.length === 0) {
        input.placeholder = "No tables, views or routines here yet";
      }
    }
  });
  const picked = await new Promise<Choice | undefined>((resolve) => {
    input.onDidAccept(() => {
      const [item] = input.activeItems;
      if (item?.open) {
        resolve(item);
      }
    });
    input.onDidHide(() => {
      resolve(undefined);
    });
    input.show();
  });
  stop.abort();
  clearInterval(timer);
  input.dispose();
  void reading;
  await picked?.open?.();
}

/** False when nothing changes. */
export async function askLayout(shapes: Shapes, connection: Connection): Promise<boolean> {
  const { layout } = shapes.get(connection.id);
  const items = Object.entries(LAYOUTS).map(([name, { label, detail }]) => ({
    label,
    detail,
    description: name === layout ? "Now" : "",
    name: name as Layout,
  }));
  const picked = await vscode.window.showQuickPick(items, {
    title: `Layout of ${connection.name}`,
    placeHolder: "How to show its tables and views",
  });
  if (!picked || picked.name === layout) {
    return false;
  }
  await shapes.set(connection.id, { layout: picked.name });
  return true;
}

/** False when nothing changes. */
export async function askFilter(shapes: Shapes, connection: Connection): Promise<boolean> {
  const { filter } = shapes.get(connection.id);
  const text = await vscode.window.showInputBox({
    title: `Filter the tables of ${connection.name}`,
    prompt:
      "Parts of names, with commas between them. * stands for anything, ! hides, and a dot adds the schema. Empty shows everything.",
    placeHolder: "order, sales.*, !*_log",
    value: filter,
  });
  if (text === undefined || text.trim() === filter) {
    return false;
  }
  await shapes.set(connection.id, { filter: text.trim() });
  return true;
}
