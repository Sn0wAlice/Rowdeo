import { randomUUID } from "node:crypto";
import { homedir } from "node:os";
import { basename, dirname, extname, join } from "node:path";
import * as vscode from "vscode";
import { addressOf } from "./connections.ts";
import { errorMessage } from "./form.ts";
import { driverIcon } from "./icons.ts";
import type { Connection, Copied, Contents, FromBackup, ToBackup } from "./messages.ts";
import { SidecarError } from "./sidecar.ts";
import type { Services } from "./sources.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";

const PROGRESS_MS = 500;
/** The server cuts longer names. */
const NAME_BYTES = 63;

/** The backup of a file is a database like the others: restoring it is to copy it again, the other
 * way. That of a server is an archive, that its own tools write and read. */
interface Job {
  mode: "backup" | "restore";
  /** Id of a `Product`. */
  driver: string;
  /** Of the database, or of the backup to restore. */
  name: string;
  /** The database or the backup. None for a database on a server. */
  file?: string;
  server?: Connection;
  /** Opens a session on the file or the server. */
  open: () => Promise<string>;
  close?: () => void;
}

/** `database` when it is on a server, that can have several. */
export function backUp(services: Services, connection: Connection, database?: string): void {
  const { driver, name, file } = connection;
  const open = (): Promise<string> => services.connections.session(connection.id);
  const what = file
    ? { name, file }
    : { name: database ?? connection.database ?? name, server: connection };
  show(services, { mode: "backup", driver, open, ...what });
}

/** Asks for the backup, and first for what it is the backup of. */
export async function restore(services: Services, on?: Connection): Promise<void> {
  const target = on ?? (await askTarget(services));
  if (!target) {
    return;
  }
  const [picked] =
    (await vscode.window.showOpenDialog({ title: "Choose the backup", openLabel: "Choose" })) ?? [];
  if (!picked) {
    return;
  }
  const { connections, sidecar } = services;
  const { driver } = target;
  const file = localPath(picked);
  const job = { mode: "restore" as const, driver, name: basename(file), file };
  if (target.id !== undefined && !target.file) {
    show(services, { ...job, server: target, open: () => connections.session(target.id) });
    return;
  }
  let session: Promise<string> | undefined;
  show(services, {
    ...job,
    open: () => {
      session ??= connections.openFile(driver, file).catch((error: unknown) => {
        session = undefined;
        throw error;
      });
      return session;
    },
    close: () => {
      session?.then((sessionId) => sidecar.request("disconnect", { sessionId })).catch(() => null);
    },
  });
}

/** A type of file, or a server that can be written to. */
async function askTarget({
  connections,
  extensionUri,
}: Services): Promise<Connection | { driver: string; id?: undefined } | undefined> {
  const products = (await connections.products()).filter(
    ({ capabilities }) => capabilities.restore,
  );
  const files = products.filter(({ address }) => address.type === "file");
  const ids = new Set(products.map(({ id }) => id));
  const servers = connections
    .list()
    .filter(({ driver, file, readOnly }) => ids.has(driver) && !file && !readOnly);
  const picked = await vscode.window.showQuickPick(
    [
      ...files.map(({ id, name }) => ({
        label: name,
        description: "into a new file",
        iconPath: driverIcon(extensionUri, id),
        target: { driver: id },
      })),
      ...servers.map((connection) => ({
        label: connection.name,
        description: "into a new database",
        iconPath: driverIcon(extensionUri, connection.driver),
        target: connection,
      })),
    ],
    { title: "Restore a backup", placeHolder: "Choose a type of file, or a server" },
  );
  return picked?.target;
}

function localPath(uri: vscode.Uri): string {
  if (uri.scheme !== "file") {
    throw new Error("Choose a file of this computer: Rowdeo cannot reach that one.");
  }
  return uri.fsPath;
}

function nameProblem(name: string): string | undefined {
  if (name.trim() === "") {
    return "Give the new database a name.";
  }
  return Buffer.byteLength(name) > NAME_BYTES ? "This name is too long." : undefined;
}

function show({ extensionUri, sidecar, connections }: Services, job: Job): void {
  const root = webviewRoot(extensionUri);
  const { mode, driver, name, file, server } = job;
  const panel = vscode.window.createWebviewPanel(
    "rowdeo.backup",
    mode === "backup" ? `Back Up ${name}` : "Restore a Backup",
    vscode.ViewColumn.Active,
    { enableScripts: true, localResourceRoots: [root], retainContextWhenHidden: true },
  );
  panel.iconPath = driverIcon(extensionUri, driver);
  let closed = false;
  /** For after an `await`: the compiler thinks that nothing changed meanwhile. */
  const isClosed = (): boolean => closed;
  let stop: (() => void) | undefined;
  /** The last file that was written. */
  let written: string | undefined;
  /** What the user must accept before restoring. */
  let warning = "";
  /** Of the new file, with its dot. */
  let extension = file === undefined ? "" : extname(file);
  const post = (message: ToBackup): void => {
    if (!closed) {
      void panel.webview.postMessage(message);
    }
  };
  /** Only the settings of the user count: a project could name any program. */
  const tools = (): string | undefined =>
    vscode.workspace.getConfiguration("rowdeo").get(`${driver}.toolsFolder`, "").trim() ||
    undefined;

  const review = async (): Promise<void> => {
    const place = [
      ...(file === undefined ? [] : [file]),
      ...(server ? [`${server.name}, ${addressOf(server)}`] : []),
    ].join(" · ");
    post({ type: "job", mode, onServer: server !== undefined, name, place });
    try {
      const contents = await sidecar.request<Contents>("contents", {
        sessionId: await job.open(),
        ...(server && { tools: tools(), ...(mode === "backup" ? { database: name } : { file }) }),
      });
      warning = contents.warning ?? "";
      extension = contents.extension === null ? extension : `.${contents.extension}`;
      post({ type: "review", contents });
    } catch (error) {
      const why =
        mode === "restore" && !server
          ? "This file could not be read as a database of the type you chose\n"
          : "";
      post({ type: "refused", message: why + errorMessage(error) });
    }
  };

  /** Where the user wants the new file. */
  const askFile = async (): Promise<string | undefined> => {
    const stem = file === undefined ? name.replaceAll(/[/\\:]/g, "_") : basename(file, extension);
    // The day where the user is.
    const day = new Date().toLocaleDateString("sv-SE");
    const given = (mode === "backup" ? `${stem} ${day}` : `${stem} restored`) + extension;
    const folder = file === undefined ? homedir() : dirname(file);
    const target = await vscode.window.showSaveDialog({
      title: mode === "backup" ? `Back up ${name} to a new file` : `Restore ${name} to a new file`,
      saveLabel: mode === "backup" ? "Back Up" : "Restore",
      defaultUri: vscode.Uri.file(join(folder, given)),
    });
    return target && localPath(target);
  };

  /** The name of the new database, once the user has accepted what this can do. */
  const askDatabase = async (on: Connection): Promise<string | undefined> => {
    const stem = basename(name, extname(name)).replace(/ \d{4}-\d\d-\d\d$/, "");
    const database = await vscode.window.showInputBox({
      title: `Restore ${name} into a new database`,
      prompt: `Rowdeo creates it on ${on.name}. It must not exist yet.`,
      value: `${stem.replaceAll(/\W+/g, "_")}_restored`,
      validateInput: nameProblem,
      ignoreFocusOut: true,
    });
    if (database === undefined) {
      return undefined;
    }
    const go = "Restore";
    const answer = await vscode.window.showWarningMessage(
      `Restore ${name} into “${database}”, a new database on ${on.name}?`,
      { modal: true, detail: warning },
      go,
    );
    return answer === go ? database : undefined;
  };

  const copy = async (): Promise<void> => {
    const into = mode === "restore" ? server : undefined;
    const to = into ? await askDatabase(into) : await askFile();
    if (to === undefined || closed) {
      post({ type: "ready" });
      return;
    }
    const queryId = randomUUID();
    const sessionId = await job.open();
    if (isClosed()) {
      return;
    }
    post({ type: "progress", percent: 0, bytes: 0 });
    const timer = setInterval(() => {
      sidecar.request<{ percent: number; bytes: number }>("progress", { queryId }).then(
        ({ percent, bytes }) => {
          // The answer may come after the end.
          if (stop) {
            post({ type: "progress", percent, bytes });
          }
        },
        () => undefined,
      );
    }, PROGRESS_MS);
    stop = () => {
      sidecar.request("cancel", { queryId }).catch(() => undefined);
    };
    try {
      const copied = await sidecar.request<Copied>(into ? "restore" : "backup", {
        queryId,
        sessionId,
        ...(server && { tools: tools(), database: into ? to : name }),
        file: into ? file : to,
      });
      if (into) {
        post({ type: "done", to: `the new database ${to}`, copied });
        await vscode.commands.executeCommand("rowdeo.refresh");
      } else {
        written = to;
        post({ type: "done", to, copied });
      }
    } catch (error) {
      if (!(error instanceof SidecarError && error.kind === "cancelled")) {
        throw error;
      }
      post({ type: "cancelled" });
    } finally {
      stop = undefined;
      clearInterval(timer);
    }
  };

  const add = async (restored: string): Promise<void> => {
    // An older connection to a file that had this name.
    let added = connections.list().find((other) => other.file === restored);
    if (!added) {
      const nowhere = { host: "", port: 0, user: "", tls: "disable" as const, readOnly: true };
      const name = basename(restored, extname(restored));
      await connections.save({ name, driver, file: restored, ...nowhere }, "");
      added = connections.list().find((other) => other.file === restored);
    }
    if (added) {
      post({ type: "added", name: added.name, readOnly: added.readOnly });
    }
  };

  panel.webview.onDidReceiveMessage(async (message: FromBackup) => {
    try {
      switch (message.type) {
        case "ready":
          await review();
          break;
        case "copy":
          await copy();
          break;
        case "cancel":
          stop?.();
          break;
        case "reveal":
          if (written !== undefined) {
            const uri = vscode.Uri.file(written);
            await vscode.commands.executeCommand("revealFileInOS", uri);
          }
          break;
        case "add":
          if (written !== undefined) {
            await add(written);
          }
          break;
      }
    } catch (error) {
      post({ type: "refused", message: errorMessage(error) });
    }
  });
  panel.onDidDispose(() => {
    closed = true;
    stop?.();
    job.close?.();
  });
  panel.webview.html = webviewHtml(panel.webview, root, "backup");
}
