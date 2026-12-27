import * as vscode from "vscode";
import { BUTTONS, buttonNames, hiddenIn, type ButtonName } from "./buttons.ts";
import type { ColumnRequest, GoToColumn, GridButtons } from "./messages.ts";

const SETTING = "grid.hiddenButtons";

/**
 * Asks for a column of a grid. `refocus` gives the keyboard back to the grid: VS Code would give it
 * to the editor.
 */
export async function chooseColumn(
  { columns, current }: ColumnRequest,
  refocus: () => void,
): Promise<GoToColumn | undefined> {
  const picker = vscode.window.createQuickPick<vscode.QuickPickItem & { column: number }>();
  picker.placeholder = "Go to a column";
  picker.items = columns.map(({ name, typeName }, column) => ({
    label: name,
    description: typeName,
    column,
  }));
  picker.activeItems = picker.items.filter(({ column }) => column === current);
  const column = await new Promise<number | undefined>((resolve) => {
    picker.onDidAccept(() => {
      resolve(picker.activeItems[0]?.column);
      picker.hide();
    });
    picker.onDidHide(() => {
      resolve(undefined);
    });
    picker.show();
  });
  picker.dispose();
  refocus();
  return column === undefined ? undefined : { type: "goToColumn", column };
}

const read = (): ButtonName[] =>
  hiddenIn(vscode.workspace.getConfiguration("rowdeo").get<unknown>(SETTING));

export const gridButtons = (): GridButtons => ({ type: "buttons", hidden: read() });

/** Tells a grid each time the user hides or shows a button. */
export const onButtons = (tell: (buttons: GridButtons) => void): vscode.Disposable =>
  vscode.workspace.onDidChangeConfiguration((event) => {
    if (event.affectsConfiguration(`rowdeo.${SETTING}`)) {
      tell(gridButtons());
    }
  });

/** Asks which buttons the grids show. */
export async function chooseButtons(): Promise<void> {
  const hidden = read();
  const items = buttonNames.map((name) => ({
    label: BUTTONS[name],
    name,
    picked: !hidden.includes(name),
  }));
  const shown = await vscode.window.showQuickPick(items, {
    canPickMany: true,
    title: "Buttons of the Grids",
    placeHolder: "Choose the buttons to show, in results and tables",
  });
  if (!shown) {
    return;
  }
  const next = items.filter((item) => !shown.includes(item)).map(({ name }) => name);
  const settings = vscode.workspace.getConfiguration("rowdeo");
  // Where it is already set, or the choice would have no effect.
  const { Global, Workspace } = vscode.ConfigurationTarget;
  const target = settings.inspect(SETTING)?.workspaceValue === undefined ? Global : Workspace;
  await settings.update(SETTING, next.length > 0 ? next : undefined, target);
}
