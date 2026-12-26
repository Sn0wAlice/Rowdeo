import * as vscode from "vscode";
import type { FromWelcome } from "./messages.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";

/** Takes the place of the tree while there is no connection. */
export function welcomeView(extensionUri: vscode.Uri): vscode.WebviewViewProvider {
  return {
    resolveWebviewView({ webview }) {
      const root = webviewRoot(extensionUri);
      webview.options = { enableScripts: true, localResourceRoots: [root] };
      webview.onDidReceiveMessage((message: FromWelcome) =>
        vscode.commands.executeCommand(`rowdeo.${message.type}`),
      );
      webview.html = webviewHtml(webview, root, "welcome");
    },
  };
}
