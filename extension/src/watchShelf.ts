import { mkdirSync } from "node:fs";
import * as vscode from "vscode";

/** Calls `changed` when this window or another one adds or removes something in a shelf. */
export function watchShelf(folder: string, changed: () => void): vscode.Disposable {
  // What does not exist cannot be watched everywhere.
  mkdirSync(folder, { recursive: true, mode: 0o700 });
  const pattern = new vscode.RelativePattern(vscode.Uri.file(folder), "*.json");
  const watcher = vscode.workspace.createFileSystemWatcher(pattern);
  let timer: NodeJS.Timeout | undefined;
  const later = (): void => {
    // Clearing removes hundreds of files at once.
    clearTimeout(timer);
    timer = setTimeout(changed, 100);
  };
  watcher.onDidCreate(later);
  watcher.onDidChange(later);
  watcher.onDidDelete(later);
  return vscode.Disposable.from(watcher, {
    dispose: () => {
      clearTimeout(timer);
    },
  });
}
