import * as vscode from "vscode";
import type { Language } from "./messages.ts";

/** How VS Code names the files of each language. */
const FILES: Record<Language, string> = { sql: "sql", mongodb: "rowdeo-mongodb" };

/** Whether Rowdeo can run what this file holds. */
export const isQuery = (document: vscode.TextDocument): boolean =>
  Object.values(FILES).includes(document.languageId);

/** What this file is written in. SQL when Rowdeo does not know. */
export const languageOf = (document: vscode.TextDocument): Language =>
  document.languageId === FILES.mongodb ? "mongodb" : "sql";

export const openQuery = async (
  language: Language,
  content: string,
): Promise<vscode.TextDocument> =>
  vscode.workspace.openTextDocument({ language: FILES[language], content });

/** Colours and commands follow the connection that the user chose for a file. */
export async function speak(document: vscode.TextDocument, language: Language): Promise<void> {
  if (isQuery(document) && document.languageId !== FILES[language]) {
    await vscode.languages.setTextDocumentLanguage(document, FILES[language]);
  }
}
