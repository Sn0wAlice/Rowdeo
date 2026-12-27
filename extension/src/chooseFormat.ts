import * as vscode from "vscode";
import type { Format, FormatRequest, Formatted } from "./messages.ts";

const LABELS: Record<string, string> = {
  "currency:USD": "Currency…",
  fraction: "Percent, Where 1 Is 100%",
  percent: "Percent, Where 100 Is 100%",
  json: "Indented JSON",
  link: "Link",
  uuid: "UUID",
  hex: "Hexadecimal",
};
/** What a cell does not show. */
const DETAILS: Record<string, string> = {
  json: "In the side panel: press Space on a cell",
  link: "Opens in your browser, from the cell or from the side panel",
};
/** Before all the others, in alphabetical order. */
const COMMON = ["USD", "EUR", "GBP", "JPY", "CNY", "CHF", "CAD", "AUD", "INR", "BRL"];

const mark = (current: boolean): vscode.ThemeIcon =>
  new vscode.ThemeIcon(current ? "check" : "blank");

async function chooseCurrency(title: string, current: string): Promise<Format | undefined> {
  const names = new Intl.DisplayNames("en-US", { type: "currency" });
  const codes = new Set([...COMMON, ...Intl.supportedValuesOf("currency")]);
  const picked = await vscode.window.showQuickPick(
    [...codes].map((code) => ({
      label: code,
      description: names.of(code) ?? "",
      iconPath: mark(code === current),
    })),
    {
      title,
      placeHolder: "Choose a currency. Amounts are not converted",
      matchOnDescription: true,
    },
  );
  return picked && `currency:${picked.label}`;
}

/**
 * Asks how to show a column. Undefined when nothing changes. `refocus` gives the keyboard back to
 * the grid: VS Code would give it to the editor.
 */
export async function chooseFormat(
  { column, choices, current }: FormatRequest,
  refocus: () => void,
): Promise<Formatted | undefined> {
  if (choices.length === 0 && !current) {
    void vscode.window.showInformationMessage(
      `Rowdeo has no other way to show the loaded values of ${column}.`,
    );
    return undefined;
  }
  const title = `Show ${column} as`;
  const isMoney = current?.startsWith("currency:") ?? false;
  const picked = await vscode.window.showQuickPick(
    [
      { format: null, label: "As It Is", iconPath: mark(!current) },
      ...choices.map(({ format, example }) => {
        const money = format.startsWith("currency:");
        const detail = DETAILS[format];
        return {
          format,
          label: LABELS[format] ?? format,
          description: money ? "" : example,
          iconPath: mark(money ? isMoney : format === current),
          ...(detail !== undefined && { detail }),
        };
      }),
    ],
    { title, placeHolder: "Copies, edits and exports keep the exact values" },
  );
  let format = picked?.format;
  if (format?.startsWith("currency:")) {
    format = await chooseCurrency(title, isMoney ? (current?.slice("currency:".length) ?? "") : "");
  }
  refocus();
  return format === undefined ? undefined : { type: "formatted", format };
}
