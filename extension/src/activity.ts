import * as vscode from "vscode";
import { done, nounOf, question } from "../webview/watching.ts";
import { errorMessage } from "./form.ts";
import type {
  Activity,
  Connection,
  EndReview,
  FromActivity,
  Heaviest,
  ToActivity,
} from "./messages.ts";
import type { Services } from "./sources.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";

const open = new Map<string, vscode.WebviewPanel>();

/**
 * Opens the page about what the server of a connection does now. It shows the statements of other
 * people: the page forgets them once it is hidden, and then nothing is asked to the server.
 */
export async function openActivity(
  { extensionUri, sidecar, connections }: Services,
  connection: Connection,
): Promise<void> {
  const shown = open.get(connection.id);
  if (shown) {
    shown.reveal();
    return;
  }
  const language = await sidecar.language(connection.driver);
  const root = webviewRoot(extensionUri);
  const panel = vscode.window.createWebviewPanel(
    "rowdeo.activity",
    `Activity: ${connection.name}`,
    vscode.ViewColumn.Active,
    { enableScripts: true, localResourceRoots: [root] },
  );
  open.set(connection.id, panel);
  panel.iconPath = new vscode.ThemeIcon("pulse");
  let closed = false;
  /** In seconds, 0 when the user asks each time. */
  let every = 0;
  let timer: NodeJS.Timeout | undefined;
  let reading = false;
  const post = (message: ToActivity): void => {
    if (!closed) {
      void panel.webview.postMessage(message);
    }
  };
  const ask = async <T>(method: string, params: object = {}): Promise<T> =>
    sidecar.request<T>(method, { sessionId: await connections.session(connection.id), ...params });

  /** It may have been edited since. */
  const current = (): Connection => connections.get(connection.id) ?? connection;

  /** The next one is counted from the answer, so a slow server is never asked twice at once. */
  const read = async (): Promise<void> => {
    clearTimeout(timer);
    if (reading || closed || !panel.visible) {
      return;
    }
    reading = true;
    post({ type: "reading" });
    try {
      const activity = await ask<Activity>("activity");
      post({
        type: "read",
        connection: current().name,
        language,
        writable: !current().readOnly,
        every,
        activity,
      });
    } catch (error) {
      // It would fail again and again.
      every = 0;
      post({ type: "failed", message: errorMessage(error) });
    } finally {
      reading = false;
    }
    plan();
  };
  const later = (seconds: number): void => {
    clearTimeout(timer);
    timer = setTimeout(() => {
      if (connections.isConnected(connection.id)) {
        void read();
        return;
      }
      // Reading would connect again what the user disconnected.
      every = 0;
      post({ type: "failed", message: "Disconnected. Refresh to connect again." });
    }, seconds * 1000);
  };
  const plan = (): void => {
    clearTimeout(timer);
    if (every > 0 && !closed && panel.visible) {
      later(every);
    }
  };

  const finish = async ({ id, end }: Extract<FromActivity, { type: "end" }>): Promise<void> => {
    const review = await ask<EndReview>("reviewEnd", { id, end });
    const noun = nounOf(language, review.session.ends);
    const { name } = current();
    const { message, detail, button } = question(review, end, { connection: name, noun });
    const options = { modal: true, detail };
    if ((await vscode.window.showWarningMessage(message, options, button)) !== button) {
      return;
    }
    try {
      await ask("end", { id, end, sql: review.sql, seen: review.seen });
      void vscode.window.showInformationMessage(done(end, id, noun, name));
    } finally {
      // The server answers before what it stops is gone.
      later(1);
    }
  };

  panel.webview.onDidReceiveMessage(async (message: FromActivity) => {
    switch (message.type) {
      case "ready":
      case "again":
        await read();
        return;
      case "every":
        every = message.seconds;
        plan();
        return;
      // Only when the user asks: it can cost the server more than the rest of the page.
      case "heaviest":
        try {
          post({ type: "heaviest", heaviest: await ask<Heaviest>("heaviest") });
        } catch (error) {
          post({ type: "heaviestFailed", message: errorMessage(error) });
        }
        return;
      case "end":
        try {
          await finish(message);
        } catch (error) {
          void vscode.window.showErrorMessage(errorMessage(error));
        }
    }
  });
  // Shown again, the page starts afresh and says that it is ready.
  panel.onDidChangeViewState(() => {
    if (!panel.visible) {
      clearTimeout(timer);
    }
  });
  panel.onDidDispose(() => {
    closed = true;
    clearTimeout(timer);
    open.delete(connection.id);
  });
  panel.webview.html = webviewHtml(panel.webview, root, "activity");
}
