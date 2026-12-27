import * as vscode from "vscode";
import type { SavedFilter, SavedFilters } from "./filters.ts";

interface Choice extends vscode.QuickPickItem {
  saved?: SavedFilter;
}

/** Asks for the name of a filter, then keeps it. */
async function save(
  filters: SavedFilters,
  connection: string,
  path: string[],
  filter: string,
): Promise<void> {
  const known = filters.list(connection, path);
  const name = await vscode.window.showInputBox({
    title: `Save Filter of ${path.at(-1) ?? ""}`,
    prompt: "Its values are kept with it on this computer, outside of your settings and project.",
    placeHolder: "Unpaid orders",
    ignoreFocusOut: true,
    validateInput(text) {
      if (text.trim() === "") {
        return "Give it a name";
      }
      return known.some((saved) => saved.name === text.trim())
        ? {
            message: "Replaces the one of this name",
            severity: vscode.InputBoxValidationSeverity.Info,
          }
        : undefined;
    },
  });
  if (name !== undefined) {
    await filters.save(connection, path, { name: name.trim(), filter });
  }
}

/**
 * The filters saved for a table, and how to save `filter`, the one in the field. Returns the one to
 * use, if any.
 */
export async function chooseFilter(
  filters: SavedFilters,
  connection: string,
  path: string[],
  filter: string,
): Promise<string | undefined> {
  const pick = vscode.window.createQuickPick<Choice>();
  const remove = { iconPath: new vscode.ThemeIcon("trash"), tooltip: "Delete This Filter" };
  const show = (): void => {
    const saved = filters.list(connection, path);
    const isNew = filter.trim() !== "" && !saved.some((one) => one.filter === filter);
    pick.items = [
      ...(isNew
        ? [
            { label: "$(add) Save This Filter…", detail: filter, alwaysShow: true },
            { label: "Saved", kind: vscode.QuickPickItemKind.Separator },
          ]
        : []),
      ...saved.map((one) => ({
        label: one.name,
        detail: one.filter,
        buttons: [remove],
        saved: one,
      })),
    ];
  };
  pick.title = `Filters of ${path.at(-1) ?? ""}`;
  pick.placeholder = "Choose a filter for these rows";
  pick.matchOnDetail = true;
  show();
  try {
    const picked = await new Promise<Choice | undefined>((resolve) => {
      pick.onDidTriggerItemButton(async ({ item }) => {
        if (item.saved) {
          await filters.remove(connection, path, item.saved.name);
          show();
          if (pick.items.length === 0) {
            resolve(undefined);
          }
        }
      });
      pick.onDidAccept(() => {
        resolve(pick.selectedItems[0]);
      });
      pick.onDidHide(() => {
        resolve(undefined);
      });
      pick.show();
    });
    if (picked && !picked.saved) {
      await save(filters, connection, path, filter);
    }
    return picked?.saved?.filter;
  } finally {
    pick.dispose();
  }
}
