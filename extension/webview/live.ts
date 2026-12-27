import type { FromLive, ToLive } from "../src/messages.ts";
import { copyRequest } from "./copy.ts";
import { display } from "./display.ts";
import { createEmpty } from "./empty.ts";
import { channelsIn, Heard, timeOf } from "./heard.ts";
import { find, icon, keys, onFocus, showMessage } from "./ui.ts";
import { createViewer, number, plural, ROW_HEIGHT } from "./viewer.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromLive): void };
const vscode = acquireVsCodeApi();

document.body.innerHTML = `
<header>
  <form>
    <label for="channels">Channels</label>
    <input id="channels" placeholder="orders, stock" spellcheck="false" autocomplete="off"
      title="Names between commas, in their exact case. Quotes keep a comma: &quot;a, b&quot;">
    <button class="listen">Listen</button>
    <button class="stop secondary" type="button" hidden>Stop</button>
  </form>
  <span class="status"><b role="status"></b><span class="facts"></span></span>
  <span class="actions">
    <button class="copy-as quiet" title="Copy the selected cells in another format (${keys("⇧⌘C", "Ctrl+Shift+C")})">${icon("copy")} Copy As…</button>
    <button class="export quiet" title="Write these messages to a file">${icon("export")} Export…</button>
    <button class="clear quiet" title="Remove these messages from the tab">${icon("trash")} Clear</button>
  </span>
</header>
<div class="message" role="alert" hidden></div>
<main></main>`;

const field = find<HTMLInputElement>("#channels");
const listenButton = find<HTMLButtonElement>(".listen");
const stopButton = find<HTMLButtonElement>(".stop");
const stateBox = find(".status b");
const factsBox = find(".facts");
const errorBox = find(".message");
const heard = new Heard();
const viewer = createViewer(find("main"), {
  onSelect: draw,
  onOpen: (url) => {
    vscode.postMessage({ type: "openLink", url });
  },
  onRefuse: (reason) => {
    vscode.postMessage({ type: "copyRefused", reason });
  },
});
const scroller = find(".scroller");
const showEmpty = createEmpty(find("main"));

let state: "idle" | "starting" | "listening" = "idle";
let channels: string[] = [];
let place = "";
/** The grid has its columns. */
let shown = false;

function draw(): void {
  const names = channels.map((name) => (name.includes(",") ? `"${name}"` : name)).join(", ");
  const said = {
    idle: "Not listening",
    starting: "Connecting…",
    listening: `Listening to ${names}`,
  }[state];
  // Only when it changes, or screen readers would say it again with each message.
  if (stateBox.textContent !== said) {
    stateBox.textContent = said;
  }
  const { count, missed, dropped } = heard;
  const facts = [
    viewer.describe() || (count > 0 ? plural(count, "message") : ""),
    missed > 0 ? `${number.format(missed)} missed: they came too fast` : "",
    dropped > 0 ? `the oldest ${number.format(dropped)} removed` : "",
    place,
  ];
  factsBox.textContent = facts.map((fact) => (fact === "" ? "" : ` · ${fact}`)).join("");
  find(".status").title = said + factsBox.textContent;

  field.disabled = state !== "idle";
  listenButton.hidden = state !== "idle";
  stopButton.hidden = state === "idle";
  find(".actions").hidden = count === 0;
  if (count > 0) {
    showEmpty(undefined);
  } else if (state === "idle") {
    showEmpty({
      scene: "coil",
      title: "Which channels?",
      text: "Write the channels that your NOTIFY statements send to. The server cannot list them.",
    });
  } else {
    showEmpty({
      scene: "twirl",
      title: state === "starting" ? "Connecting…" : `Listening to ${names}`,
      text: "Messages show up here as they are sent. The earlier ones are gone: the server does not keep them.",
    });
  }
}

function hideRows(): void {
  shown = false;
  viewer.show(undefined);
}

function add(rows: (string | null)[][]): void {
  // Someone who reads further up stays there.
  const following =
    scroller.scrollTop + scroller.clientHeight >= scroller.scrollHeight - ROW_HEIGHT;
  const selected = viewer.selected();
  const gone = heard.add(rows, timeOf(new Date()));
  if (!shown) {
    shown = true;
    viewer.show(heard);
    const payload = heard.columns.findIndex(({ name }) => name === "payload");
    const first = heard.get(0)[payload] ?? "";
    if (/^\s*[{[]/.test(first) && display(first, "json") !== undefined) {
      // On several lines in the panel. The cells keep the text.
      viewer.formats(heard.columns.map((_, at) => (at === payload ? "json" : undefined)));
    }
  } else if (gone > 0) {
    const { scrollTop } = scroller;
    if (selected && selected.row >= gone) {
      viewer.select(selected.row - gone, selected.column);
    } else {
      viewer.replace(heard);
    }
    scroller.scrollTop = scrollTop - gone * ROW_HEIGHT;
  }
  viewer.draw();
  if (following) {
    // After the grid, which first makes room for the new rows.
    requestAnimationFrame(() => {
      scroller.scrollTop = scroller.scrollHeight;
    });
  }
  draw();
}

find("form").addEventListener("submit", (event) => {
  event.preventDefault();
  channels = channelsIn(field.value);
  if (state !== "idle" || channels.length === 0) {
    field.focus();
    return;
  }
  state = "starting";
  showMessage(errorBox, "error", "");
  vscode.postMessage({ type: "listen", channels });
  draw();
  stopButton.focus();
});
stopButton.addEventListener("click", () => {
  state = "idle";
  vscode.postMessage({ type: "stop" });
  draw();
  field.focus();
});

function askCopy(): void {
  vscode.postMessage(copyRequest(heard, viewer.area()));
}
find(".copy-as").addEventListener("click", askCopy);
find(".export").addEventListener("click", () => {
  const rows = Array.from({ length: heard.count }, (_, index) => heard.get(index));
  vscode.postMessage({ type: "export", columns: heard.columns, rows });
});
find(".clear").addEventListener("click", () => {
  heard.clear();
  hideRows();
  draw();
  (state === "idle" ? field : stopButton).focus();
});

window.addEventListener("message", ({ data }: MessageEvent<ToLive>) => {
  switch (data.type) {
    case "open":
      place = `${data.database} on ${data.connection}`;
      break;
    case "listening":
      state = "listening";
      break;
    case "heard":
      if (data.columns) {
        heard.begin(data.columns);
      }
      add(data.rows);
      return;
    case "ended": {
      const was = state;
      state = "idle";
      const lost = "\nMessages sent from now on are lost until you listen again.";
      showMessage(errorBox, "error", data.message + (was === "listening" ? lost : ""));
      break;
    }
    case "copyAs":
      askCopy();
      return;
    default:
      // The grid of this tab has no such command.
      return;
  }
  draw();
});

onFocus((focused) => {
  vscode.postMessage({ type: "focus", focused });
});
draw();
field.focus();
vscode.postMessage({ type: "ready" });
