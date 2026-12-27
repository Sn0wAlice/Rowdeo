import { randomUUID } from "node:crypto";
import { basename, dirname, extname, join } from "node:path";
import * as vscode from "vscode";
import { errorMessage } from "./form.ts";
import { driverIcon } from "./icons.ts";
import type { Connection, Copied, Contents, FromBackup, ToBackup } from "./messages.ts";
import { SidecarError } from "./sidecar.ts";
import type { Services } from "./sources.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";

const PROGRESS_MS = 500;

/** A backup is a database like the others: restoring it is to copy it again, the other way. */
interface Job {
  mode: "backup" | "restore";
  /** Id of a `Product`. */
  driver: string;
  name: string;
  file: string;
  /** Opens a session on the file. */
  open: () => Promise<string>;
  close?: () => void;
}

export function backUp(services: Services, connection: Connection): void {
  const { driver, name, file = "" } = connection;
  const open = (): Promise<string> => services.connections.session(connection.id);
  show(services, { mode: "backup", driver, name, file, open });
}

/** Asks for the backup. `driver` when the user started from a connection. */
export async function restore(services: Services, driver?: string): Promise<void> {
  const { connections, sidecar, extensionUri } = services;
  const products = (await connections.products()).filter(({ capabilities }) => capabilities.backup);
  const product =
    products.find(({ id }) => id === driver) ??
    (
      await vscode.window.showQuickPick(
        products.map((product) => ({
          label: product.name,
          iconPath: driverIcon(extensionUri, product.id),
          product,
        })),
        { title: "Restore a backup of", placeHolder: "Choose a type of database" },
      )
    )?.product;
  if (!product) {
    return;
  }
  const [picked] =
    (await vscode.window.showOpenDialog({ title: "Choose the backup", openLabel: "Choose" })) ?? [];
  if (!picked) {
    return;
  }
  const file = localPath(picked);
  let session: Promise<string> | undefined;
  show(services, {
    mode: "restore",
    driver: product.id,
    name: basename(file),
    file,
    open: () => {
      session ??= connections.openFile(product.id, file).catch((error: unknown) => {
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

function localPath(uri: vscode.Uri): string {
  if (uri.scheme !== "file") {
    throw new Error("Choose a file of this computer: Rowdeo cannot reach that one.");
  }
  return uri.fsPath;
}

function show({ extensionUri, sidecar, connections }: Services, job: Job): void {
  const root = webviewRoot(extensionUri);
  const { mode, driver, name, file } = job;
  const panel = vscode.window.createWebviewPanel(
    "rowdeo.backup",
    mode === "backup" ? `Back Up ${name}` : "Restore a Backup",
    vscode.ViewColumn.Active,
    { enableScripts: true, localResourceRoots: [root], retainContextWhenHidden: true },
  );
  panel.iconPath = driverIcon(extensionUri, driver);
  let closed = false;
  let stop: (() => void) | undefined;
  /** The last file that was written. */
  let written: string | undefined;
  const post = (message: ToBackup): void => {
    if (!closed) {
      void panel.webview.postMessage(message);
    }
  };

  const review = async (): Promise<void> => {
    post({ type: "job", mode, name, file });
    try {
      const sessionId = await job.open();
      const contents = await sidecar.request<Contents>("contents", { sessionId });
      post({ type: "review", contents });
    } catch (error) {
      const why =
        mode === "restore"
          ? "This file could not be read as a database of the type you chose\n"
          : "";
      post({ type: "refused", message: why + errorMessage(error) });
    }
  };

  const copy = async (): Promise<void> => {
    const extension = extname(file);
    const stem = basename(file, extension);
    // The day where the user is.
    const day = new Date().toLocaleDateString("sv-SE");
    const given = mode === "backup" ? `${stem} ${day}` : `${stem} restored`;
    const target = await vscode.window.showSaveDialog({
      title: mode === "backup" ? `Back up ${name} to a new file` : `Restore ${name} to a new file`,
      saveLabel: mode === "backup" ? "Back Up" : "Restore",
      defaultUri: vscode.Uri.file(join(dirname(file), given + extension)),
    });
    if (!target || closed) {
      post({ type: "ready" });
      return;
    }
    const to = localPath(target);
    const queryId = randomUUID();
    const sessionId = await job.open();
    post({ type: "progress", percent: 0 });
    const timer = setInterval(() => {
      sidecar.request<{ percent: number }>("progress", { queryId }).then(
        ({ percent }) => {
          // The answer may come after the end.
          if (stop) {
            post({ type: "progress", percent });
          }
        },
        () => undefined,
      );
    }, PROGRESS_MS);
    stop = () => {
      sidecar.request("cancel", { queryId }).catch(() => undefined);
    };
    try {
      const copied = await sidecar.request<Copied>("backup", { queryId, sessionId, file: to });
      written = to;
      post({ type: "done", file: to, copied });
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
