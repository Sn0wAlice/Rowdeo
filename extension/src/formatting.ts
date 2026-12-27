// Lays out SQL files with the commands of VS Code. The sidecar does the work: it knows how each
// database reads its SQL, and gives only the statements that change.

import * as vscode from "vscode";
import type { Connection } from "./messages.ts";
import type { Sidecar } from "./sidecar.ts";

interface Edit {
  start: number;
  end: number;
  text: string;
}

export class Formatting
  implements vscode.DocumentFormattingEditProvider, vscode.DocumentRangeFormattingEditProvider
{
  readonly #sidecar: Sidecar;
  readonly #connectionOf: (uri: vscode.Uri) => Connection | undefined;

  constructor(sidecar: Sidecar, connectionOf: (uri: vscode.Uri) => Connection | undefined) {
    this.#sidecar = sidecar;
    this.#connectionOf = connectionOf;
  }

  /** Every statement that the selection touches, whole. */
  async provideDocumentRangeFormattingEdits(
    document: vscode.TextDocument,
    range: vscode.Range,
    options: vscode.FormattingOptions,
  ): Promise<vscode.TextEdit[]> {
    const edits = await this.provideDocumentFormattingEdits(document, options);
    return edits.filter((edit) => {
      const common = edit.range.intersection(range);
      // A whole line selected ends where the next one starts, and does not touch it.
      return common && (range.isEmpty || !common.isEmpty);
    });
  }

  async provideDocumentFormattingEdits(
    document: vscode.TextDocument,
    { insertSpaces, tabSize }: vscode.FormattingOptions,
  ): Promise<vscode.TextEdit[]> {
    const connection = this.#connectionOf(document.uri);
    if (!connection) {
      // A message in a box would come back at each save.
      const why =
        "Rowdeo: select a connection to format this file, databases do not read SQL alike";
      vscode.window.setStatusBarMessage(why, 8000);
      return [];
    }
    try {
      const { edits } = await this.#sidecar.request<{ edits: Edit[] }>("layout", {
        product: connection.driver,
        sql: document.getText(),
        indent: insertSpaces ? " ".repeat(tabSize) : "\t",
      });
      return edits.map(({ start, end, text }) => {
        const range = new vscode.Range(document.positionAt(start), document.positionAt(end));
        return vscode.TextEdit.replace(range, text);
      });
    } catch (error) {
      // VS Code only writes in its log what a formatter throws.
      const message = error instanceof Error ? error.message : String(error);
      void vscode.window.showErrorMessage(message);
      return [];
    }
  }
}
