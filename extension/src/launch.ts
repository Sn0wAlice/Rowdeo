import * as vscode from "vscode";
import type { Connections } from "./connections.ts";
import type { Connection, Statement } from "./messages.ts";
import type { Sidecar } from "./sidecar.ts";
import { warningOf } from "./warning.ts";

/** What the user runs. */
export interface Script {
  sql: string;
  /** Where it stands. A query that Rowdeo wrote has no file. */
  uri?: vscode.Uri;
  /** Of the file, before the first one of `sql`. */
  linesBefore: number;
}

export type Source = Script & { uri: vscode.Uri };

export interface Launch {
  statements: Statement[];
  /** By name. */
  parameters: Record<string, string | null>;
}

/** The last answers, by connection and name. In memory only: they may be personal. */
const answers = new Map<string, string | null>();

/** Asks all that must be known before anything runs. Undefined when the user gives up. */
export async function prepare(
  sidecar: Sidecar,
  connections: Connections,
  connection: Connection,
  source: Script,
  signal?: AbortSignal,
): Promise<Launch | undefined> {
  const outline = await sidecar.request<{ statements: Statement[]; parameters: string[] }>(
    "outline",
    { sessionId: await connections.session(connection.id), sql: source.sql },
  );
  const statements = outline.statements.map((statement) => ({
    ...statement,
    line: statement.line + source.linesBefore,
  }));
  // A help only: on a read-only connection, the server refuses them all.
  const warning = connection.readOnly ? undefined : warningOf(statements, connection.name);
  if (warning) {
    const { message, detail } = warning;
    const run = "Run Anyway";
    const options = { modal: true, detail };
    if ((await vscode.window.showWarningMessage(message, options, run)) !== run) {
      return undefined;
    }
  }
  const parameters = await askAll(connection, outline.parameters, signal);
  return parameters && { statements, parameters };
}

/** Asks for the values of a query that only reads. Undefined when the user gives up. */
export async function askParameters(
  sidecar: Sidecar,
  connections: Connections,
  connection: Connection,
  sql: string,
): Promise<Launch["parameters"] | undefined> {
  const sessionId = await connections.session(connection.id);
  const params = { sessionId, sql };
  const outline = await sidecar.request<{ parameters: string[] }>("outline", params);
  return askAll(connection, outline.parameters);
}

async function askAll(
  connection: Connection,
  names: string[],
  signal?: AbortSignal,
): Promise<Launch["parameters"] | undefined> {
  const parameters: Launch["parameters"] = {};
  for (const [index, name] of names.entries()) {
    if (signal?.aborted) {
      return undefined;
    }
    const key = JSON.stringify([connection.id, name]);
    const step = [index + 1, names.length] as const;
    const value = await ask(name, step, answers.get(key), signal);
    if (value === undefined) {
      return undefined;
    }
    answers.set(key, value);
    parameters[name] = value;
  }
  return parameters;
}

/** A value for a parameter; null for NULL, undefined when the user gives up. */
function ask(
  name: string,
  [step, totalSteps]: readonly [number, number],
  last: string | null | undefined,
  signal: AbortSignal | undefined,
): Promise<string | null | undefined> {
  const input = vscode.window.createInputBox();
  const useNull = { iconPath: new vscode.ThemeIcon("circle-slash"), tooltip: "Use NULL" };
  input.title = `Value of ${name}`;
  if (totalSteps > 1) {
    [input.step, input.totalSteps] = [step, totalSteps];
  }
  input.value = last ?? "";
  input.placeholder = last === null ? "NULL last time" : "Without quotes";
  input.prompt = "Sent apart from the SQL. The button above stands for NULL.";
  input.buttons = [useNull];
  input.ignoreFocusOut = true;
  const { promise, resolve } = Promise.withResolvers<string | null | undefined>();
  input.onDidAccept(() => {
    resolve(input.value);
  });
  input.onDidTriggerButton(() => {
    resolve(null);
  });
  input.onDidHide(() => {
    resolve(undefined);
  });
  const hide = (): void => {
    input.hide();
  };
  signal?.addEventListener("abort", hide);
  input.show();
  return promise.finally(() => {
    signal?.removeEventListener("abort", hide);
    input.dispose();
  });
}
