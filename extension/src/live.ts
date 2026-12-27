import { randomUUID } from "node:crypto";
import * as vscode from "vscode";
import type { Connections } from "./connections.ts";
import { copyAs, setFocus } from "./copy.ts";
import { exportHeld } from "./export.ts";
import { errorMessage, showError } from "./form.ts";
import type { Batch, Connection, FromLive, GridCommand, ToLive } from "./messages.ts";
import { openLink } from "./openLink.ts";
import { SidecarError, type Sidecar } from "./sidecar.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";

const BATCH_ROWS = 1000;

interface Services {
  extensionUri: vscode.Uri;
  sidecar: Sidecar;
  connections: Connections;
}

/** Opens a tab that shows the messages of some channels as they come. It listens while it is open. */
export function openLive(
  { extensionUri, sidecar, connections }: Services,
  connection: Connection,
  path: string[],
): void {
  const root = webviewRoot(extensionUri);
  const where = path.join(".");
  const panel = vscode.window.createWebviewPanel(
    "rowdeo.live",
    `Live: ${where}`,
    vscode.ViewColumn.Active,
    { enableScripts: true, localResourceRoots: [root], retainContextWhenHidden: true },
  );
  panel.iconPath = new vscode.ThemeIcon("broadcast");
  let closed = false;
  const post = (message: ToLive): void => {
    if (!closed) {
      void panel.webview.postMessage(message);
    }
  };
  const askGrid = (type: GridCommand): void => {
    post({ type });
  };

  /** Of the listening in progress. */
  let current: string | undefined;
  const stop = (): void => {
    const queryId = current;
    current = undefined;
    if (queryId !== undefined) {
      sidecar.request("cancel", { queryId }).catch(() => undefined);
    }
  };
  const listen = async (channels: string[]): Promise<void> => {
    stop();
    const queryId = randomUUID();
    current = queryId;
    try {
      const sessionId = await connections.session(connection.id);
      if (current !== queryId) {
        return;
      }
      await sidecar.request("listen", { sessionId, queryId, path, channels });
      if (current === queryId) {
        post({ type: "listening" });
      }
      while (current === queryId) {
        // Answers when there is a message.
        const batch = await sidecar.request<Batch>("fetch", { queryId, maxRows: BATCH_ROWS });
        if (current === queryId) {
          post({ type: "heard", columns: batch.columns, rows: batch.rows });
        }
      }
    } catch (error) {
      if (current !== queryId) {
        return;
      }
      current = undefined;
      const cancelled = error instanceof SidecarError && error.kind === "cancelled";
      post({
        type: "ended",
        message: cancelled ? "The connection was closed." : errorMessage(error),
      });
    }
  };

  panel.webview.onDidReceiveMessage(async (message: FromLive) => {
    switch (message.type) {
      case "ready":
        post({ type: "open", connection: connection.name, database: where });
        break;
      case "listen":
        await listen(message.channels);
        break;
      case "stop":
        stop();
        break;
      case "focus":
        setFocus(askGrid, message.focused);
        break;
      case "openLink":
        await openLink(message.url).catch(showError);
        break;
      case "export": {
        const { columns, rows } = message;
        let sent = 0;
        const next = (): Promise<string | null> => {
          const batch = rows.slice(sent, sent + BATCH_ROWS);
          sent += batch.length;
          return Promise.resolve(batch.length > 0 ? JSON.stringify(batch) : null);
        };
        const { driver } = connection;
        await exportHeld(sidecar, driver, columns, rows.length, next, "messages").catch(showError);
        break;
      }
      default:
        await copyAs(sidecar, connection.driver, message, () => {
          panel.reveal();
        }).catch(showError);
    }
  });
  panel.onDidDispose(() => {
    closed = true;
    setFocus(askGrid, false);
    stop();
  });
  panel.webview.html = webviewHtml(panel.webview, root, "live");
}
