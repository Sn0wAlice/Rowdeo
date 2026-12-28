import * as vscode from "vscode";
import { fixOf } from "../webview/indexing.ts";
import { errorMessage } from "./form.ts";
import type {
  Connection,
  DesignReview,
  FromIndexes,
  IndexCheck,
  IndexFinding,
  IndexFix,
  ToIndexes,
} from "./messages.ts";
import type { Services } from "./sources.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";

/** Opens the form of a table with a change in it, and calls `changed` once it ran. */
type Review = (path: string[], fix: IndexFix, changed: () => void) => Promise<void>;

/** Opens the page about the indexes of the tables in `path`. It only reads: `review` changes. */
export async function openIndexes(
  { extensionUri, sidecar, connections }: Services,
  { connection, path }: { connection: Connection; path: string[] },
  review: Review,
): Promise<void> {
  const product = (await sidecar.products()).find(({ id }) => id === connection.driver);
  if (!product) {
    throw new Error("Rowdeo does not know this database any more.");
  }
  const root = webviewRoot(extensionUri);
  const panel = vscode.window.createWebviewPanel(
    "rowdeo.indexes",
    `Indexes: ${path.at(-1) ?? connection.name}`,
    vscode.ViewColumn.Active,
    { enableScripts: true, localResourceRoots: [root], retainContextWhenHidden: true },
  );
  panel.iconPath = new vscode.ThemeIcon("checklist");
  let closed = false;
  const post = (message: ToIndexes): void => {
    if (!closed) {
      void panel.webview.postMessage(message);
    }
  };
  let findings: IndexFinding[] = [];
  /** Only the last one counts. */
  let turn = 0;

  const ask = async <T>(method: string, params: object): Promise<T> =>
    sidecar.request<T>(method, { sessionId: await connections.session(connection.id), ...params });

  const check = async (): Promise<void> => {
    turn += 1;
    const own = turn;
    post({ type: "checking" });
    try {
      const checked = await ask<IndexCheck>("indexes", { path });
      if (own === turn) {
        ({ findings } = checked);
        post({
          type: "checked",
          connection: connection.name,
          path,
          language: product.syntax.language,
          writable: !connection.readOnly,
          checked,
        });
      }
    } catch (error) {
      if (own === turn) {
        post({ type: "failed", message: errorMessage(error) });
      }
    }
  };

  panel.webview.onDidReceiveMessage(async (message: FromIndexes) => {
    if (message.type === "ready" || message.type === "again") {
      await check();
      return;
    }
    const { finding: at } = message;
    const finding = findings[at];
    if (!finding) {
      return;
    }
    const own = turn;
    try {
      const fix = fixOf(finding);
      if (message.type === "review") {
        await review(finding.path, fix, () => {
          if (!closed) {
            void check();
          }
        });
        return;
      }
      const { statements, notes } = await ask<DesignReview>("fixIndex", {
        path: finding.path,
        fix,
      });
      if (own === turn) {
        post({ type: "sql", finding: at, statements, notes });
      }
    } catch (error) {
      if (own === turn) {
        post({ type: "noSql", finding: at, message: errorMessage(error) });
      }
    }
  });
  panel.onDidDispose(() => {
    closed = true;
  });
  panel.webview.html = webviewHtml(panel.webview, root, "indexes");
}
