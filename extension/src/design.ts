import * as vscode from "vscode";
import { errorMessage, showError } from "./form.ts";
import type {
  Connection,
  Design,
  DesignReview,
  DesignStart,
  FromDesign,
  Node,
  Reshaped,
  ToDesign,
} from "./messages.ts";
import { pickTable } from "./pick.ts";
import type { Services } from "./sources.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";
import { outcome } from "../webview/designing.ts";

export interface Place {
  connection: Connection;
  /** The table, or what will hold the new one. */
  path: string[];
  create: boolean;
  /** A change to begin with. */
  start?: DesignStart;
}

interface Uses {
  openTable: (path: string[]) => void;
  /** The tree does not show it yet. */
  changed: () => void;
}

/** Opens the form of a table. Nothing runs that the user did not review. */
export async function openDesign(
  { extensionUri, sidecar, connections }: Services,
  { connection, ...place }: Place,
  { openTable, changed }: Uses,
): Promise<void> {
  const product = (await sidecar.products()).find(({ id }) => id === connection.driver);
  const editor = product?.capabilities.editor;
  if (!product || !editor) {
    throw new Error("Rowdeo cannot change the tables of this database.");
  }
  const { language } = product.syntax;
  let { path, create, start = null } = place;
  const root = webviewRoot(extensionUri);
  const title = (): string =>
    create
      ? language === "mongodb"
        ? "New Collection"
        : "New Table"
      : `Edit ${path.at(-1) ?? ""}`;
  const panel = vscode.window.createWebviewPanel(
    "rowdeo.design",
    title(),
    vscode.ViewColumn.Active,
    { enableScripts: true, localResourceRoots: [root], retainContextWhenHidden: true },
  );
  panel.iconPath = new vscode.ThemeIcon("edit");
  let closed = false;
  const post = (message: ToDesign): void => {
    if (!closed) {
      void panel.webview.postMessage(message);
    }
  };
  /** How the table was when the form was filled. */
  let state = "";
  let reviewed: { order: object; path: string[]; review: DesignReview } | undefined;
  let running = false;

  const ask = async <T>(method: string, params: object): Promise<T> =>
    sidecar.request<T>(method, { sessionId: await connections.session(connection.id), ...params });

  const open = async (
    message: Extract<ToDesign, { type: "open" }>["message"] = null,
  ): Promise<void> => {
    reviewed = undefined;
    let design: Design = { columns: [], parts: [] };
    if (!create) {
      const read = await ask<Design & { state: string }>("design", { path });
      ({ state } = read);
      design = { columns: read.columns, parts: read.parts };
      if (start?.type === "draft" && start.state !== state) {
        start = null;
        const text = "The table changed since it was compared: compare again.";
        message = { text, failed: true };
      }
    }
    const { name } = connection;
    const opened = { connection: name, language, editor, create, path, design, start, message };
    start = null;
    post({ type: "open", ...opened });
  };

  const apply = async (): Promise<void> => {
    if (!reviewed || running) {
      return;
    }
    const { order, path: made, review } = reviewed;
    const { statements, allOrNothing } = review;
    reviewed = undefined;
    running = true;
    const name = made.at(-1) ?? "";
    try {
      const progress = {
        // A notification would hide what the page says.
        location: vscode.ProgressLocation.Window,
        title: create ? `Creating ${name}…` : `Changing ${name}…`,
      };
      const done = await vscode.window.withProgress(progress, () =>
        ask<Reshaped>("reshape", { ...order, statements }),
      );
      const success = `${create ? "Created" : "Changed"} “${name}” on ${connection.name}.`;
      const text = outcome(done, statements, allOrNothing, success);
      const failed = done.error !== null;
      changed();
      if (closed) {
        void (failed
          ? vscode.window.showErrorMessage(text)
          : vscode.window.showInformationMessage(text));
        return;
      }
      if (failed && done.applied === 0 && (create || !done.lost)) {
        // The form still fits what is there: what was typed stays.
        post({ type: "refused", message: text });
        return;
      }
      // What a new table has already, even without its indexes, is changed from now on.
      if (create) {
        path = made;
        create = false;
        panel.title = title();
      }
      const again = failed ? "\nThe form shows it as it is now." : "";
      await open({ text: `${text}${again}`, failed });
    } finally {
      running = false;
    }
  };

  panel.webview.onDidReceiveMessage(async (message: FromDesign) => {
    try {
      switch (message.type) {
        case "ready":
        case "reload":
          await open();
          break;
        case "pick": {
          const title = "Refer to a table";
          const picked = await pickTable(extensionUri, sidecar, connections, title, [connection]);
          if (picked) {
            post({ type: "picked", part: message.part, path: picked.path });
          }
          break;
        }
        case "columns": {
          const { nodes } = await ask<{ nodes: Node[] }>("introspect", { path: message.path });
          const names = nodes.map(({ name }) => name);
          post({ type: "columns", path: message.path, names });
          break;
        }
        case "review": {
          reviewed = undefined;
          const target = create ? [...path, message.name] : path;
          const order = { path: target, create, draft: message.draft, state };
          const review = await ask<DesignReview>("reviewDesign", order);
          reviewed = { order, path: target, review };
          post({ type: "review", ...review });
          break;
        }
        case "apply":
          await apply();
          break;
        case "openTable":
          openTable(path);
          break;
      }
    } catch (error) {
      if (closed) {
        showError(error);
      }
      post({ type: "refused", message: errorMessage(error) });
    }
  });
  panel.onDidDispose(() => {
    closed = true;
  });
  panel.webview.html = webviewHtml(panel.webview, root, "design");
}
