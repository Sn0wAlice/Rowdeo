import * as vscode from "vscode";
import type { Connection } from "./messages.ts";

/** Logo of the database, grey when `connected` is false. */
export function driverIcon(extensionUri: vscode.Uri, driver: string, connected = true): vscode.Uri {
  const file = `${driver}${connected ? "" : "-off"}.svg`;
  return vscode.Uri.joinPath(extensionUri, "media", "drivers", file);
}

const SCHEME = "rowdeo-connection";

/** Lets `connectionBadge` recognize the tree item of a connection. */
export function connectionUri({ id, readOnly, colour }: Connection): vscode.Uri {
  const query = new URLSearchParams({ mode: readOnly ? "" : "writable", colour: colour ?? "" });
  return vscode.Uri.from({ scheme: SCHEME, path: `/${id}`, query: query.toString() });
}

/** Marks the connections that can change data, however narrow the side bar is, and colours them. */
export const connectionBadge: vscode.FileDecorationProvider = {
  provideFileDecoration: (uri) => {
    if (uri.scheme !== SCHEME) {
      return undefined;
    }
    const query = new URLSearchParams(uri.query);
    const writable = query.get("mode") === "writable";
    const colour = query.get("colour") ?? "";
    if (!writable && colour === "") {
      return undefined;
    }
    return new vscode.FileDecoration(
      writable ? "RW" : undefined,
      writable ? "Read-write: queries can change data" : undefined,
      new vscode.ThemeColor(colour === "" ? "list.warningForeground" : `charts.${colour}`),
    );
  },
};
