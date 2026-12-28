// A connection may be to a server or an account that has several databases. What runs in one of them
// then has a connection of its own: the same one, for one database.

import type { Connection } from "./messages.ts";

const SEPARATOR = " / ";

/** The driver knows the address of the service: the connection has no host. */
export const isAccount = ({ file, host }: Connection): boolean => file === undefined && host === "";

/** The saved connection that an id is about. */
export const savedPart = (id: string): string => id.split("/", 1)[0] ?? id;

/** `connection` itself, or one of its databases. */
export const isPartOf = (id: string, connection: string): boolean =>
  id === connection || savedPart(id) === connection;

/** One database was chosen, other than the one that the connection starts in. */
export const isPlaced = ({ id }: Connection): boolean => id !== savedPart(id);

const idAt = (id: string, database: string): string => `${id}/${database}`;

/** The connection for what runs in the database where `path` leads. */
export function at(connection: Connection, path: readonly string[]): Connection {
  const [database] = path;
  const { id, name, file } = connection;
  if (
    database === undefined ||
    file !== undefined ||
    isPlaced(connection) ||
    // It is already there: one session is enough.
    connection.database === database ||
    // An account with a database of its own only shows that one.
    (isAccount(connection) && connection.database !== undefined)
  ) {
    return connection;
  }
  return {
    ...connection,
    id: idAt(id, database),
    name: `${name}${SEPARATOR}${database}`,
    database,
  };
}

/** What to keep for later: with its database, so that it stays there if the connection is edited. */
export function keptId(connection: Connection): string {
  const { id, database } = connection;
  return isAccount(connection) || database === undefined ? id : idAt(savedPart(id), database);
}

export function byId(connections: readonly Connection[], id: string): Connection | undefined {
  const saved = savedPart(id);
  const connection = connections.find((one) => one.id === saved);
  return connection && id !== saved ? at(connection, [id.slice(saved.length + 1)]) : connection;
}

/**
 * All those with this name, for the documents. It may end with a database of an account. Not with
 * one of a server: a document that exists could then mean two connections.
 */
export function byName(connections: readonly Connection[], name: string): Connection[] {
  return connections.flatMap((connection) => {
    const start = `${connection.name}${SEPARATOR}`;
    if (connection.name === name) {
      return [connection];
    }
    const database = name.startsWith(start) ? name.slice(start.length) : "";
    return isAccount(connection) && database !== "" ? [at(connection, [database])] : [];
  });
}
