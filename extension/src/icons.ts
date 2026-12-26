import * as vscode from "vscode";
import type { Connection } from "./messages.ts";

/** Logo of the database, grey when `connected` is false. */
export function driverIcon(extensionUri: vscode.Uri, driver: string, connected = true): vscode.Uri {
  const file = `${driver}${connected ? "" : "-off"}.svg`;
  return vscode.Uri.joinPath(extensionUri, "media", "drivers", file);
}

const SCHEME = "rowdeo-connection";

/** Lets `writableBadge` recognize the tree item of a connection. */
export function connectionUri({ id, readOnly }: Connection): vscode.Uri {
  return vscode.Uri.from({ scheme: SCHEME, path: `/${id}`, query: readOnly ? "" : "writable" });
}

/** Marks the connections that can change data, however narrow the side bar is. */
export const writableBadge: vscode.FileDecorationProvider = {
  provideFileDecoration: (uri) =>
    uri.scheme === SCHEME && uri.query === "writable"
      ? new vscode.FileDecoration(
          "RW",
          "Read-write: queries can change data",
          new vscode.ThemeColor("list.warningForeground"),
        )
      : undefined,
};
