import type { Connection, FromForm, FormValues, ToForm } from "../src/messages.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromForm): void };
const vscode = acquireVsCodeApi();

document.body.innerHTML = `
<form>
  <h1></h1>
  <label>Name <input name="name" required autofocus></label>
  <label>Database type
    <select name="driver">
      <option value="postgres">PostgreSQL</option>
      <option value="clickhouse">ClickHouse</option>
    </select>
  </label>
  <div class="row">
    <label>Host <input name="host" required value="localhost" spellcheck="false"></label>
    <label class="port">Port <input name="port" type="number" min="1" max="65535" required value="5432"></label>
  </div>
  <p class="hint" id="native" hidden>The port of the native protocol, not the HTTP one (8123 or 8443).</p>
  <div class="row">
    <label>User <input name="user" required spellcheck="false" autocomplete="off"></label>
    <label>Password <input name="password" type="password" autocomplete="off"></label>
  </div>
  <p class="hint">The password goes to your system's secret storage, never to the settings.</p>
  <label>Database <input name="database" spellcheck="false" placeholder="server default"></label>
  <label>Encryption
    <select name="tls">
      <option value="verify">TLS, certificate verified</option>
      <option value="disable">None: the password and data travel in clear</option>
    </select>
  </label>
  <label class="check"><input name="readOnly" type="checkbox" checked> Read-only, enforced by the server</label>
  <p class="warning" role="alert" hidden>Queries on this connection will be able to change data.</p>
  <div class="buttons">
    <button type="submit" value="save">Save</button>
    <button type="submit" value="test" class="secondary">Test Connection</button>
  </div>
  <p class="result" role="status"></p>
</form>`;

function find<T extends Element>(selector: string): T {
  const element = document.querySelector<T>(selector);
  if (!element) {
    throw new Error(`no ${selector}`);
  }
  return element;
}

const form = find<HTMLFormElement>("form");
const input = (name: string): HTMLInputElement => find(`[name="${name}"]`);
const result = find<HTMLElement>(".result");
const buttons = document.querySelectorAll("button");

function showWarning(): void {
  find<HTMLElement>(".warning").hidden = input("readOnly").checked;
}

/** Usual ports, with and without TLS. */
const PORTS: Record<string, { verify: string; disable: string }> = {
  postgres: { verify: "5432", disable: "5432" },
  clickhouse: { verify: "9440", disable: "9000" },
};

/** Follows the database type and the encryption, unless the user typed a port of their own. */
function suggestPort(): void {
  const driver = input("driver").value;
  const port = input("port");
  if (
    Object.values(PORTS).some(({ verify, disable }) => [verify, disable, ""].includes(port.value))
  ) {
    port.value = PORTS[driver]?.[input("tls").value === "disable" ? "disable" : "verify"] ?? "";
  }
  find<HTMLElement>("#native").hidden = driver !== "clickhouse";
}

function fill(connection: Connection): void {
  for (const name of ["name", "driver", "host", "user", "tls"] as const) {
    input(name).value = connection[name];
  }
  input("port").value = String(connection.port);
  input("database").value = connection.database ?? "";
  input("readOnly").checked = connection.readOnly;
  input("password").placeholder = "unchanged";
  find<HTMLElement>("#native").hidden = connection.driver !== "clickhouse";
  showWarning();
}

function values(): FormValues {
  const text = (name: string): string => input(name).value.trim();
  const database = text("database");
  return {
    connection: {
      name: text("name"),
      driver: text("driver"),
      host: text("host"),
      port: input("port").valueAsNumber,
      user: text("user"),
      ...(database === "" ? {} : { database }),
      tls: text("tls") === "disable" ? "disable" : "verify",
      readOnly: input("readOnly").checked,
    },
    password: input("password").value,
  };
}

function busy(isBusy: boolean): void {
  for (const button of buttons) {
    button.disabled = isBusy;
  }
}

input("readOnly").addEventListener("change", showWarning);
input("driver").addEventListener("change", suggestPort);
input("tls").addEventListener("change", suggestPort);
form.addEventListener("submit", (event) => {
  event.preventDefault();
  const test = event.submitter?.getAttribute("value") === "test";
  busy(true);
  result.className = "result";
  result.textContent = test ? "Connecting…" : "";
  vscode.postMessage({ type: test ? "test" : "save", ...values() });
});

window.addEventListener("message", ({ data }: MessageEvent<ToForm>) => {
  if (data.type === "edit") {
    find("h1").textContent = data.connection ? "Edit connection" : "New connection";
    if (data.connection) {
      fill(data.connection);
    }
    return;
  }
  busy(false);
  result.className = `result ${data.ok ? "ok" : "failed"}`;
  result.textContent = data.message;
});
vscode.postMessage({ type: "ready" });
