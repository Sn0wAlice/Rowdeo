import * as vscode from "vscode";
import { isAccount } from "./account.ts";
import type { Connection } from "./messages.ts";

/** Before Rowdeo reads whole tables, where the service counts the rows. False to give up. */
export async function agreeToRead(connection: Connection, what: string): Promise<boolean> {
  if (!isAccount(connection)) {
    return true;
  }
  const read = "Read";
  const detail =
    "Cloudflare counts every row that D1 reads. Your plan has a daily limit, or bills them past a certain number.";
  const question = `Read ${what} on ${connection.name}?`;
  return (await vscode.window.showWarningMessage(question, { modal: true, detail }, read)) === read;
}
