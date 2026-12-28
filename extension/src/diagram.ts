import * as vscode from "vscode";
import { defaultFile, offerFile, rememberFolder } from "./export.ts";
import { errorMessage, showError } from "./form.ts";
import type { Connection, Diagram, DiagramFormat, FromDiagram, ToDiagram } from "./messages.ts";
import type { Services } from "./sources.ts";
import { webviewHtml, webviewRoot } from "./webview.ts";

const FORMATS: (vscode.QuickPickItem & { format: DiagramFormat; extension: string })[] = [
  {
    ...{ format: "pdf", extension: "pdf", label: "PDF" },
    description: "One page, sharp at any size",
  },
  { format: "png", extension: "png", label: "PNG", description: "An image" },
  {
    ...{ format: "page", extension: "html", label: "Web Page" },
    description: "One file to open in a browser, even offline",
  },
];

/** Opens the diagram of what `path` holds. It only reads, whatever the connection allows. */
export async function openDiagram(
  { extensionUri, sidecar, connections }: Services,
  connection: Connection,
  path: string[],
  openTable: (path: string[]) => void,
): Promise<void> {
  const product = (await sidecar.products()).find(({ id }) => id === connection.driver);
  if (!product?.capabilities.diagram) {
    throw new Error("Rowdeo cannot draw the tables of this database.");
  }
  const name = path.at(-1) ?? connection.name;
  const root = webviewRoot(extensionUri);
  const panel = vscode.window.createWebviewPanel(
    "rowdeo.diagram",
    `Diagram: ${name}`,
    vscode.ViewColumn.Active,
    { enableScripts: true, localResourceRoots: [root], retainContextWhenHidden: true },
  );
  panel.iconPath = new vscode.ThemeIcon("type-hierarchy");
  let closed = false;
  const post = (message: ToDiagram): void => {
    if (!closed) {
      void panel.webview.postMessage(message);
    }
  };

  let last = 0;
  const read = async (): Promise<void> => {
    last += 1;
    const turn = last;
    post({ type: "reading" });
    try {
      const sessionId = await connections.session(connection.id);
      const diagram = await sidecar.request<Diagram>("diagram", { sessionId, path });
      if (turn === last) {
        const { language } = product.syntax;
        post({ type: "diagram", title: name, connection: connection.name, language, diagram });
      }
    } catch (error) {
      if (turn === last) {
        post({ type: "failed", message: errorMessage(error) });
      }
    }
  };

  /** Where what the page draws goes, once the user has chosen. */
  let file: vscode.Uri | undefined;
  const choose = async (): Promise<void> => {
    const title = `Export the diagram of ${name}`;
    const picked = await vscode.window.showQuickPick(FORMATS, {
      ...{ title, placeHolder: "Choose a format" },
    });
    if (!picked) {
      return;
    }
    // The dialog also asks before it replaces a file.
    file = await vscode.window.showSaveDialog({
      ...{ title, saveLabel: "Export" },
      defaultUri: defaultFile(`${name}.${picked.extension}`),
      filters: { [picked.label]: [picked.extension] },
    });
    if (file) {
      rememberFolder(file);
      post({ type: "draw", format: picked.format });
    }
  };
  const write = async (content: Uint8Array, reduced: number | null): Promise<void> => {
    const target = file;
    file = undefined;
    if (!target) {
      return;
    }
    await vscode.workspace.fs.writeFile(target, content);
    const written = `Exported the diagram to ${target.path.split("/").at(-1) ?? ""}.`;
    const warning =
      reduced === null
        ? ""
        : `It is too big for an image, which has ${String(Math.round(reduced * 100))}% of its size. A PDF stays sharp.`;
    // Not awaited: the file is there, and this message may stay for long.
    offerFile(target, written, warning).catch(showError);
  };

  panel.webview.onDidReceiveMessage(async (message: FromDiagram) => {
    try {
      if (message.type === "ready" || message.type === "refresh") {
        await read();
      } else if (message.type === "openTable") {
        openTable(message.path);
      } else if (message.type === "export") {
        await choose();
      } else if (message.type === "drawn") {
        await write(message.content, message.reduced);
      } else {
        file = undefined;
        throw new Error(message.message);
      }
    } catch (error) {
      showError(error);
    }
  });
  panel.onDidDispose(() => {
    closed = true;
  });
  panel.webview.html = webviewHtml(panel.webview, root, "diagram", true);
}
