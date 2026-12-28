import { randomUUID } from "node:crypto";
import * as vscode from "vscode";
import { at, isAccount } from "./account.ts";
import type { Connections } from "./connections.ts";
import { driverIcon } from "./icons.ts";
import type { Batch, Column, Connection, Node, Product } from "./messages.ts";
import type { Sidecar } from "./sidecar.ts";
import { ICONS } from "./tree.ts";

export interface Sample {
  columns: Column[];
  rows: (string | null)[][];
  /** As in `Batch`. */
  missing: Batch["missing"];
}

export interface PickedTable {
  connection: Connection;
  path: string[];
  kind: Node["kind"];
}

type Level = NonNullable<Product["capabilities"]["newTable"]>;

/** Walks down the tree of a connection, one list at a time. Nothing to ask when `among` has one. */
export async function pickTable(
  extensionUri: vscode.Uri,
  sidecar: Sidecar,
  connections: Connections,
  title: string,
  among?: Connection[],
): Promise<PickedTable | undefined> {
  const [only] = among?.length === 1 ? among : [];
  const connection =
    only ?? (await pickConnection(extensionUri, title, among ?? connections.list()));
  const picked = connection && (await walk(sidecar, connections, title, connection));
  return connection && picked?.kind && { connection, path: picked.path, kind: picked.kind };
}

/** The same, up to what holds tables. */
export async function pickPlace(
  extensionUri: vscode.Uri,
  sidecar: Sidecar,
  connections: Connections,
  title: string,
  among: Connection[],
  level: Level,
): Promise<{ connection: Connection; path: string[] } | undefined> {
  const connection =
    among.length === 1 ? among[0] : await pickConnection(extensionUri, title, among);
  const picked = connection && (await walk(sidecar, connections, title, connection, level));
  return picked && { connection, path: picked.path };
}

export async function pickConnection(
  extensionUri: vscode.Uri,
  title: string,
  among: Connection[],
): Promise<Connection | undefined> {
  const items = among.map((connection) => ({
    label: connection.name,
    iconPath: driverIcon(extensionUri, connection.driver),
    connection,
  }));
  const options = { title, placeHolder: "Choose a connection" };
  return (await vscode.window.showQuickPick(items, options))?.connection;
}

/** Down to a table, or to `level`. */
async function walk(
  sidecar: Sidecar,
  connections: Connections,
  title: string,
  connection: Connection,
  level?: Level,
): Promise<{ path: string[]; kind?: Node["kind"] } | undefined> {
  const path: string[] = [];
  if (level === "connection") {
    return { path };
  }
  const sessionId = await connections.session(connection.id);
  for (;;) {
    const nodes = sidecar
      .request<{ nodes: Node[] }>("introspect", { sessionId, path })
      .then((answer) => answer.nodes);
    const items = nodes.then((nodes) =>
      nodes.map((node) => ({
        label: node.name,
        description: node.detail ?? "",
        iconPath: new vscode.ThemeIcon(ICONS[node.kind]),
        node,
      })),
    );
    const placeHolder = path.length === 0 ? connection.name : path.join(" › ");
    const next = await vscode.window.showQuickPick(items, { title, placeHolder });
    if (!next) {
      return undefined;
    }
    const { kind, name } = next.node;
    path.push(name);
    if (kind === level || (kind !== "database" && kind !== "schema")) {
      return { path, kind };
    }
  }
}

/** Where SQL runs: for an account, in the database that the user chooses. */
export async function chooseDatabase(
  sidecar: Sidecar,
  connections: Connections,
  connection: Connection,
): Promise<Connection | undefined> {
  if (!isAccount(connection) || connection.database !== undefined) {
    return connection;
  }
  const sessionId = await connections.session(connection.id);
  const { nodes } = await sidecar.request<{ nodes: Node[] }>("introspect", { sessionId, path: [] });
  const names = nodes.map(({ name }) => name);
  if (names.length === 0) {
    throw new Error(`${connection.name} has no database yet.`);
  }
  const title = `Run on ${connection.name}`;
  const placeHolder = "Choose a database";
  const name =
    names.length === 1
      ? names[0]
      : await vscode.window.showQuickPick(names, { title, placeHolder });
  return name === undefined ? undefined : at(connection, [name]);
}

/** The first rows of a table. */
export async function sampleTable(
  sidecar: Sidecar,
  sessionId: string,
  path: string[],
  limit: number,
): Promise<Sample> {
  const queryId = randomUUID();
  const table = { path, filter: "", sort: null, limit, offset: 0 };
  await sidecar.request("table", { sessionId, queryId, table });
  const sample: Sample = { columns: [], rows: [], missing: [] };
  for (let done = false; !done;) {
    const batch = await sidecar.request<Batch>("fetch", { queryId, maxRows: limit });
    sample.columns = batch.columns ?? sample.columns;
    const before = sample.rows.length;
    sample.missing.push(
      ...batch.missing.map(([row, column]): [number, number] => [before + row, column]),
    );
    sample.rows.push(...batch.rows);
    ({ done } = batch);
  }
  return sample;
}
