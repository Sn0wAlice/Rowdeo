import * as vscode from "vscode";
import type { Connections } from "./connections.ts";
import { driverIcon } from "./icons.ts";
import type { Connection, FromForm, ToForm } from "./messages.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";

/** Opens the page that adds a connection, or edits `connection`. */
export function openConnectionForm(
  extensionUri: vscode.Uri,
  connections: Connections,
  connection?: Connection,
): void {
  const root = webviewRoot(extensionUri);
  const panel = vscode.window.createWebviewPanel(
    "rowdeo.connection",
    connection ? `Edit ${connection.name}` : "New Connection",
    vscode.ViewColumn.Active,
    // Kept when hidden: a half-filled form must survive a look at another tab.
    { enableScripts: true, localResourceRoots: [root], retainContextWhenHidden: true },
  );
  panel.iconPath = connection
    ? driverIcon(extensionUri, connection.driver)
    : new vscode.ThemeIcon("database");
  const post = (message: ToForm): void => void panel.webview.postMessage(message);

  panel.webview.onDidReceiveMessage(async (message: FromForm) => {
    if (message.type === "ready") {
      try {
        post({ type: "edit", products: await connections.products(), connection });
      } catch (error) {
        post({ type: "result", ok: false, message: errorMessage(error) });
      }
      return;
    }
    if (message.type === "browse") {
      const { field } = message;
      const title = field === "file" ? "Choose the database" : "Choose the certificate";
      const [file] = (await vscode.window.showOpenDialog({ title })) ?? [];
      if (file) {
        post({ type: "file", field, path: file.fsPath });
      }
      return;
    }
    try {
      if (message.type === "address") {
        const { driver, text } = message;
        post({ type: "address", address: await connections.address(driver, text) });
        return;
      }
      if (message.type === "test") {
        const { serverVersion, gap } = await connections.test(
          message.connection,
          message.password,
          connection?.id,
        );
        const connected = `Connected to ${serverVersion}`;
        const gapped = gap ? `${connected}\n${gap.label}: ${gap.reason}` : connected;
        post({ type: "result", ok: true, message: gapped });
        return;
      }
      await connections.save(message.connection, message.password, connection?.id);
      panel.dispose();
    } catch (error) {
      post({ type: "result", ok: false, message: errorMessage(error) });
    }
  });
  panel.webview.html = webviewHtml(panel.webview, root, "form");
}

export function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function showError(error: unknown): void {
  void vscode.window.showErrorMessage(`Rowdeo: ${errorMessage(error)}`);
}
