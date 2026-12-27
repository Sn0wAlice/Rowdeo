import * as vscode from "vscode";
import { linkTo } from "./links.ts";

/**
 * Asks first, with the whole address, unless the user trusts the site. VS Code does not ask for the
 * links of a webview when the workspace is trusted, so they come here.
 *
 * The address stays a text: a `Uri` would lose some of its escapes, and lead elsewhere.
 */
export async function openLink(text: string): Promise<void> {
  const url = linkTo(text);
  if (url === undefined) {
    return;
  }
  if (!url.startsWith("mailto:")) {
    await vscode.commands.executeCommand("vscode.open", url);
    return;
  }
  // VS Code only asks for pages.
  const open = "Open";
  const question = "Do you want to open your mail program?";
  const options = { modal: true, detail: url };
  if ((await vscode.window.showInformationMessage(question, options, open)) === open) {
    // It takes a text too, which its type does not say; `vscode.open` refuses mails.
    await vscode.env.openExternal(url as unknown as vscode.Uri);
  }
}
