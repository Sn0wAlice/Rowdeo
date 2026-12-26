import type { FromWelcome } from "../src/messages.ts";
import { createEmpty } from "./empty.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromWelcome): void };
const vscode = acquireVsCodeApi();

const main = document.createElement("main");
document.body.append(main);
createEmpty(main)({
  scene: "logo",
  title: "Nothing in the pen yet",
  text: "Add a connection to browse a PostgreSQL or ClickHouse database. It stays read-only unless you say otherwise.",
  actions: [
    {
      label: "Add Connection",
      run: () => {
        vscode.postMessage({ type: "addConnection" });
      },
    },
  ],
});
