// A connection to an account of a service, which has databases that a query cannot leave. What runs
// SQL then has a connection of its own: the same one, for one database.

import type { Connection } from "./messages.ts";

const SEPARATOR = " / ";

/** The driver knows the address of the service: the connection has no host. */
export const isAccount = ({ file, host }: Connection): boolean => file === undefined && host === "";

/** The saved connection that an id is about. */
export const savedPart = (id: string): string => id.split("/", 1)[0] ?? id;

/** `connection` itself, or one of its databases. */
export const isPartOf = (id: string, connection: string): boolean =>
  id === connection || savedPart(id) === connection;

/** The connection for what runs in the database where `path` leads. */
export function at(connection: Connection, path: readonly string[]): Connection {
  const [database] = path;
  if (!isAccount(connection) || connection.database !== undefined || database === undefined) {
    return connection;
  }
  const { id, name } = connection;
  return {
    ...connection,
    id: `${id}/${database}`,
    name: `${name}${SEPARATOR}${database}`,
    database,
  };
}

export function byId(connections: readonly Connection[], id: string): Connection | undefined {
  const saved = savedPart(id);
  const connection = connections.find((one) => one.id === saved);
  return connection && id !== saved ? at(connection, [id.slice(saved.length + 1)]) : connection;
}

/** All those with this name, which may end with that of a database. */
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
