import type { FromBackup, ToBackup } from "../src/messages.ts";
import { find, showMessage } from "./ui.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromBackup): void };
const vscode = acquireVsCodeApi();

document.body.innerHTML = `
<main>
  <h1></h1>
  <p class="file muted"></p>
  <div class="review" hidden>
    <p class="plan"></p>
    <section>
      <h2>What it holds</h2>
      <ul class="holds"></ul>
    </section>
    <section>
      <h2 class="without"></h2>
      <ul class="leaves"></ul>
    </section>
  </div>
  <div class="buttons">
    <button type="button" class="run" hidden></button>
    <button type="button" class="stop secondary" hidden>Cancel</button>
    <button type="button" class="add" hidden>Add Connection</button>
    <button type="button" class="reveal secondary" hidden>Show in Folder</button>
  </div>
  <div role="status" hidden></div>
</main>`;

const status = find("[role=status]");
const run = find<HTMLButtonElement>(".run");
const PLANS = {
  backup:
    "Rowdeo copies the whole database into a new file, which opens like the first one. The database itself is only read. If the copy fails or you cancel it, no file is left.",
  restore:
    "Rowdeo copies the backup into a new file. Your databases and the backup stay as they are. If the copy fails or you cancel it, no file is left.",
};

let mode: "backup" | "restore" | undefined;
let path = "";
let reviewed = false;
let state: "reading" | "ready" | "asking" | "copying" | "done" = "reading";
let added = false;

/** A size to have an idea, not to count. */
function size(bytes: number): string {
  const units = ["bytes", "kB", "MB", "GB", "TB"];
  const at = Math.min(Math.floor(Math.log10(Math.max(bytes, 1)) / 3), units.length - 1);
  const value = (bytes / 1000 ** at).toLocaleString("en-US", { maximumFractionDigits: 1 });
  return `${value} ${units[at] ?? ""}`;
}

function list(selector: string, texts: string[]): void {
  const items = texts.map((text) => {
    const item = document.createElement("li");
    item.textContent = text;
    return item;
  });
  find(selector).replaceChildren(...items);
}

function show(): void {
  run.hidden = state === "reading" || state === "copying" || state === "done";
  run.disabled = state === "asking";
  run.textContent = !reviewed ? "Try Again" : mode === "backup" ? "Back Up…" : "Restore…";
  find(".stop").hidden = state !== "copying";
  find(".reveal").hidden = state !== "done";
  find(".add").hidden = state !== "done" || mode !== "restore" || added;
}

function read(): void {
  state = "reading";
  showMessage(status, "busy", "Reading what it holds…");
  vscode.postMessage({ type: "ready" });
  show();
}

run.addEventListener("click", () => {
  if (!reviewed) {
    read();
    return;
  }
  state = "asking";
  showMessage(status, "ok", "");
  vscode.postMessage({ type: "copy" });
  show();
});
for (const type of ["reveal", "add"] as const) {
  find(`.${type}`).addEventListener("click", () => {
    vscode.postMessage({ type });
  });
}
find(".stop").addEventListener("click", () => {
  vscode.postMessage({ type: "cancel" });
});

window.addEventListener("message", ({ data }: MessageEvent<ToBackup>) => {
  switch (data.type) {
    case "job":
      ({ mode, file: path } = data);
      find("h1").textContent = mode === "backup" ? `Back Up ${data.name}` : "Restore a Backup";
      find(".file").textContent = path;
      find(".plan").textContent = PLANS[mode];
      find(".without").textContent =
        mode === "backup" ? "What it leaves out" : "What no backup of this type holds";
      return;
    case "review": {
      state = "ready";
      reviewed = true;
      const { holds, leavesOut, bytes } = data.contents;
      find(".file").textContent = `${path} · ${size(bytes)}`;
      list(".holds", holds.length > 0 ? holds : ["Nothing: it is empty"]);
      list(".leaves", leavesOut);
      find(".review").hidden = false;
      showMessage(status, "ok", "");
      break;
    }
    case "ready":
      state = "ready";
      break;
    case "progress":
      state = "copying";
      showMessage(
        status,
        "busy",
        data.percent < 100 ? `Copying… ${String(data.percent)}%` : "Checking the new file…",
      );
      break;
    case "done": {
      state = "done";
      const { file, copied } = data;
      const what = mode === "backup" ? "Backed up" : "Restored";
      const holds = copied.holds.join("; ") || "nothing: it is empty";
      const done = `${what} to ${file} (${size(copied.bytes)})`;
      if (copied.damage === null) {
        showMessage(status, "ok", `${done}\nRead in the new file: ${holds}.`);
      } else {
        showMessage(
          status,
          "warning",
          `The database is damaged, and so is the copy\n${done}\n${copied.damage}`,
        );
      }
      break;
    }
    case "added":
      added = true;
      showMessage(
        status,
        "ok",
        `${data.name} is in your connections${data.readOnly ? ", read-only" : ""}.`,
      );
      break;
    case "cancelled":
      state = "ready";
      showMessage(status, "warning", "Cancelled: no file was written.");
      break;
    case "refused":
      state = state === "done" ? "done" : "ready";
      showMessage(status, "error", data.message);
      break;
  }
  show();
});

read();
