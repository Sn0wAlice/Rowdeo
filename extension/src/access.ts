import * as vscode from "vscode";
import { called, done, joinable, keyOf, KINDS, nameOf, question } from "../webview/admitting.ts";
import { errorMessage } from "./form.ts";
import type {
  Access,
  AccessChange,
  AccessReview,
  Accounts,
  Connection,
  FromAccess,
  Right,
  Rights,
  ToAccess,
  Who,
} from "./messages.ts";
import { pickPlace, pickTable } from "./pick.ts";
import type { Services } from "./sources.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";

const open = new Map<string, vscode.WebviewPanel>();

const filled = (text: string): string | undefined =>
  text.trim() === "" ? "It cannot be empty." : undefined;

/** Never through the page: a webview would keep what was typed. Asked twice, since nobody sees it. */
async function askPassword(title: string, optional: boolean): Promise<string | null | undefined> {
  const input = { title, password: true, ignoreFocusOut: true };
  const first = await vscode.window.showInputBox({
    ...input,
    prompt: optional ? "Its password. Leave it empty for none." : "Its password",
    ...(optional
      ? {}
      : { validateInput: (text: string) => (text === "" ? "Type one." : undefined) }),
  });
  if (first === undefined) {
    return undefined;
  }
  if (first === "") {
    return null;
  }
  const again = await vscode.window.showInputBox({
    ...input,
    prompt: "The same password again",
    validateInput: (text) => (text === first ? undefined : "This is not the same password."),
  });
  return again === undefined ? undefined : first;
}

async function choosePrivileges(title: string, among: string[]): Promise<string[] | undefined> {
  if (among.length === 1) {
    return among;
  }
  const placeHolder = "Choose one or more";
  const chosen = await vscode.window.showQuickPick(among, {
    title,
    placeHolder,
    canPickMany: true,
  });
  return chosen && chosen.length > 0 ? chosen : undefined;
}

/** The accounts of the server of a connection, and what each may do. */
export async function openAccess(services: Services, connection: Connection): Promise<void> {
  const { extensionUri, sidecar, connections } = services;
  const shown = open.get(connection.id);
  if (shown) {
    shown.reveal();
    return;
  }
  const products = await sidecar.products();
  const access = products.find(({ id }) => id === connection.driver)?.capabilities.access;
  if (!access) {
    return;
  }
  const root = webviewRoot(extensionUri);
  const panel = vscode.window.createWebviewPanel(
    "rowdeo.access",
    `Users and Roles: ${connection.name}`,
    vscode.ViewColumn.Active,
    { enableScripts: true, localResourceRoots: [root] },
  );
  open.set(connection.id, panel);
  panel.iconPath = new vscode.ThemeIcon("organization");
  let closed = false;
  let accounts: Accounts = { accounts: [], notes: [] };
  const post = (message: ToAccess): void => {
    if (!closed) {
      void panel.webview.postMessage(message);
    }
  };
  const ask = async <T>(method: string, params: object = {}): Promise<T> =>
    sidecar.request<T>(method, { sessionId: await connections.session(connection.id), ...params });
  /** It may have been edited since. */
  const current = (): Connection => connections.get(connection.id) ?? connection;

  const read = async (): Promise<void> => {
    post({ type: "reading" });
    try {
      accounts = await ask<Accounts>("accounts");
      const { name, readOnly } = current();
      post({ type: "read", connection: name, writable: !readOnly, access, accounts });
    } catch (error) {
      post({ type: "failed", message: errorMessage(error) });
    }
  };

  const change = async (wanted: AccessChange): Promise<void> => {
    const review = await ask<AccessReview>("reviewAccess", { change: wanted });
    const { name } = current();
    const { message, detail, button } = question(wanted, review, name);
    const options = { modal: true, detail };
    if ((await vscode.window.showWarningMessage(message, options, button)) !== button) {
      return;
    }
    try {
      const { sql, state } = review;
      await ask("changeAccess", { change: wanted, sql, state });
      void vscode.window.showInformationMessage(done(wanted, name));
    } finally {
      await read();
    }
  };

  const prepare = async (message: FromAccess): Promise<AccessChange | undefined> => {
    switch (message.type) {
      case "create":
        return create(access, accounts);
      case "drop":
        return { type: "drop", who: message.who };
      case "password": {
        const { who } = message;
        const password = await askPassword(`Change the password of the ${called(who)}`, false);
        return typeof password === "string" ? { type: "password", who, password } : undefined;
      }
      case "join": {
        const { who } = message;
        const role = await chooseRole(who, accounts);
        return role && { type: "join", who, role };
      }
      case "leave":
      case "wake":
        return message;
      case "grant":
        return grant(services, current(), access, message.who);
      case "revoke":
        return revoke(message.who, message.right);
      default:
        return undefined;
    }
  };

  panel.webview.onDidReceiveMessage(async (message: FromAccess) => {
    if (message.type === "ready" || message.type === "again") {
      await read();
      return;
    }
    if (message.type === "rights") {
      const { who } = message;
      try {
        post({ type: "rights", who, rights: await ask<Rights>("rights", { who }) });
      } catch (error) {
        post({ type: "noRights", who, message: errorMessage(error) });
      }
      return;
    }
    try {
      const wanted = await prepare(message);
      if (wanted) {
        await change(wanted);
      }
    } catch (error) {
      void vscode.window.showErrorMessage(errorMessage(error));
    }
  });
  panel.onDidDispose(() => {
    closed = true;
    open.delete(connection.id);
  });
  panel.webview.html = webviewHtml(panel.webview, root, "access");
}

async function create(
  { makers }: Access,
  { accounts }: Accounts,
): Promise<AccessChange | undefined> {
  const items = makers.map((maker) => ({ label: KINDS[maker.kind], maker }));
  const [only] = items;
  const picked =
    items.length === 1
      ? only
      : await vscode.window.showQuickPick(items, { title: "New Account", placeHolder: "Make a…" });
  if (!picked) {
    return undefined;
  }
  const { kind, password: needs, place: asks } = picked.maker;
  const title = `New ${KINDS[kind]}`;
  const input = { title, ignoreFocusOut: true, validateInput: filled };
  let place: string | null = null;
  const logins = accounts.filter(({ who }) => who.kind === "login").map(({ who }) => who.name);
  if (asks) {
    const [prompt, value] = asks;
    const answer =
      logins.length > 0
        ? await vscode.window.showQuickPick(logins, { title, placeHolder: prompt })
        : await vscode.window.showInputBox({ ...input, prompt, value });
    if (answer === undefined) {
      return undefined;
    }
    place = answer;
  }
  const value = logins.length > 0 && place !== null ? place : "";
  const name = await vscode.window.showInputBox({ ...input, prompt: "Its name", value });
  if (name === undefined) {
    return undefined;
  }
  const password = needs === "none" ? null : await askPassword(title, needs === "optional");
  return password === undefined
    ? undefined
    : { type: "create", who: { kind, name, place }, password };
}

async function chooseRole(who: Who, { accounts }: Accounts): Promise<Who | undefined> {
  const account = accounts.find((one) => keyOf(one.who) === keyOf(who));
  const items = (account ? joinable(account, accounts) : []).map((role) => ({
    label: nameOf(role.who),
    description: role.fixed === null ? "" : "Built-in",
    role: role.who,
  }));
  if (items.length === 0) {
    throw new Error("There is no other role here.");
  }
  const title = `Add the ${called(who)} to a role`;
  return (await vscode.window.showQuickPick(items, { title, placeHolder: "Choose a role" }))?.role;
}

async function grant(
  { extensionUri, sidecar, connections }: Services,
  connection: Connection,
  { scopes }: Access,
  who: Who,
): Promise<AccessChange | undefined> {
  const title = `Give a right to the ${called(who)}`;
  const items = scopes
    .filter(({ to }) => to.includes(who.kind))
    .map((scope) => ({ label: scope.label, scope }));
  const picked = await vscode.window.showQuickPick(items, { title, placeHolder: "On what?" });
  if (!picked) {
    return undefined;
  }
  const { name: scope, at, privileges: known } = picked.scope;
  const [level] = at;
  let path: string[] | undefined = [];
  if (level === "database" || level === "schema") {
    const among = [connection];
    path = (await pickPlace(extensionUri, sidecar, connections, title, among, level))?.path;
  } else if (level !== undefined) {
    path = (await pickTable(extensionUri, sidecar, connections, title, [connection]))?.path;
  }
  const privileges = path && (await choosePrivileges(title, known));
  return path && privileges && { type: "grant", who, scope, path, privileges };
}

async function revoke(
  who: Who,
  { scope, path, privileges: known, on }: Right,
): Promise<AccessChange | undefined> {
  const privileges = await choosePrivileges(`Take back from the ${called(who)}, on ${on}`, known);
  return scope === null || !privileges
    ? undefined
    : { type: "revoke", who, scope, path, privileges };
}
