import * as vscode from "vscode";
import { errorMessage } from "./form.ts";
import type { Connection, FromMigrations, MigrationHistory, ToMigrations } from "./messages.ts";
import { foldersOf, NOT_THERE, PATTERNS } from "./migrationFiles.ts";
import type { Services } from "./sources.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";

/** Opens the page about the migrations of the tables in `path`. It only reads. */
export function openMigrations(
  { extensionUri, sidecar, connections }: Services,
  storage: vscode.Memento,
  { connection, path }: { connection: Connection; path: string[] },
): void {
  const root = webviewRoot(extensionUri);
  const panel = vscode.window.createWebviewPanel(
    "rowdeo.migrations",
    `Migrations: ${path.at(-1) ?? connection.name}`,
    vscode.ViewColumn.Active,
    { enableScripts: true, localResourceRoots: [root], retainContextWhenHidden: true },
  );
  panel.iconPath = new vscode.ThemeIcon("versions");
  let closed = false;
  let histories: MigrationHistory[] = [];
  /** Only the last one counts. */
  let turn = 0;
  const post = (message: ToMigrations): void => {
    if (!closed) {
      void panel.webview.postMessage(message);
    }
  };

  const keyOf = (table: string): string =>
    `migrations:${JSON.stringify([connection.id, ...path, table])}`;

  /** The folders of the project that look right. */
  const candidates = async (tool: MigrationHistory["tool"]): Promise<string[]> => {
    const files = await vscode.workspace.findFiles(PATTERNS[tool], NOT_THERE);
    const folders = foldersOf(
      tool,
      files.map((file) => file.path),
    );
    return folders.map((folder) => vscode.Uri.file(folder).fsPath);
  };

  const read = async (folders: Record<string, string[]>): Promise<MigrationHistory[]> =>
    sidecar.request("migrations", {
      sessionId: await connections.session(connection.id),
      path,
      folders,
    });

  const load = async (): Promise<void> => {
    turn += 1;
    const own = turn;
    post({ type: "reading" });
    try {
      let found = await read({});
      const folders: Record<string, string[]> = {};
      const several: Record<string, number> = {};
      for (const { tool, table } of found) {
        const kept = storage.get<string[]>(keyOf(table));
        const guesses = kept ?? (await candidates(tool));
        // With several, only the user knows which one goes with this database.
        if (kept || guesses.length === 1) {
          folders[table] = guesses;
        } else {
          several[table] = guesses.length;
        }
      }
      if (Object.keys(folders).length > 0) {
        const alone = found;
        found = (await read(folders)).map((history) => {
          // What the table says stays true when the files cannot be read.
          const before = alone.find(({ table }) => table === history.table);
          return history.error !== null && before
            ? { ...before, error: before.error ?? history.error }
            : history;
        });
      }
      if (own !== turn) {
        return;
      }
      histories = found;
      const named = Object.entries(folders).map(([table, paths]) => [
        table,
        paths.map((folder) => vscode.workspace.asRelativePath(folder)),
      ]);
      post({
        type: "read",
        connection: connection.name,
        path,
        histories,
        folders: Object.fromEntries(named) as Record<string, string[]>,
        several,
      });
    } catch (error) {
      if (own === turn) {
        post({ type: "failed", message: errorMessage(error) });
      }
    }
  };

  const choose = async ({ tool, table }: MigrationHistory): Promise<void> => {
    const guesses = await candidates(tool);
    let chosen: string[] | undefined;
    if (guesses.length > 0) {
      const items = guesses.map((folder) => ({
        label: vscode.workspace.asRelativePath(folder),
        folders: [folder],
      }));
      const picked = await vscode.window.showQuickPick(
        [
          ...items,
          ...(guesses.length > 1 ? [{ label: "All of These", folders: guesses }] : []),
          { label: "Browse…", folders: [] },
        ],
        { title: `Migrations of ${table}`, placeHolder: "Where are their files?" },
      );
      if (!picked) {
        return;
      }
      chosen = picked.folders;
    }
    if (!chosen?.length) {
      const picked = await vscode.window.showOpenDialog({
        canSelectFiles: false,
        canSelectFolders: true,
        canSelectMany: true,
        openLabel: "Choose",
        title: `Migrations of ${table}`,
      });
      chosen = picked?.map((uri) => uri.fsPath);
    }
    if (chosen?.length) {
      await storage.update(keyOf(table), chosen);
      await load();
    }
  };

  panel.webview.onDidReceiveMessage(async (message: FromMigrations) => {
    if (message.type === "ready" || message.type === "again") {
      await load();
      return;
    }
    const history = histories[message.history];
    if (!history) {
      return;
    }
    try {
      if (message.type === "choose") {
        await choose(history);
        return;
      }
      const file = history.migrations[message.migration]?.file;
      if (file) {
        await vscode.window.showTextDocument(vscode.Uri.file(file));
      }
    } catch (error) {
      void vscode.window.showErrorMessage(`Rowdeo: ${errorMessage(error)}`);
    }
  });
  panel.onDidDispose(() => {
    closed = true;
  });
  panel.webview.html = webviewHtml(panel.webview, root, "migrations");
}
