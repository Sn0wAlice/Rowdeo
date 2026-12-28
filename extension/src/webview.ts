import { randomBytes } from "node:crypto";
import * as vscode from "vscode";

export function webviewRoot(extensionUri: vscode.Uri): vscode.Uri {
  return vscode.Uri.joinPath(extensionUri, "dist", "webview");
}

/**
 * Page running only `dist/webview/<name>.js`. Everything else, remote content first, is blocked.
 * `drawsImages`: it may also show the images that it makes itself, and no others.
 */
export function webviewHtml(
  webview: vscode.Webview,
  root: vscode.Uri,
  name: string,
  drawsImages = false,
): string {
  const nonce = randomBytes(16).toString("base64");
  const uri = (file: string): string =>
    webview.asWebviewUri(vscode.Uri.joinPath(root, file)).toString();
  return `<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src ${webview.cspSource}; script-src 'nonce-${nonce}'${drawsImages ? "; img-src data:" : ""}">
<meta name="viewport" content="width=device-width">
<link rel="stylesheet" href="${uri(`${name}.css`)}">
<title>Rowdeo</title>
</head>
<body>
<script nonce="${nonce}" src="${uri(`${name}.js`)}"></script>
</body>
</html>`;
}
