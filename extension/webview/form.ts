import type { Connection, FromForm, FormValues, Product, ToForm } from "../src/messages.ts";
import { find, icon, showMessage } from "./ui.ts";

declare function acquireVsCodeApi(): { postMessage(message: FromForm): void };
const vscode = acquireVsCodeApi();

document.body.innerHTML = `
<form>
  <h1></h1>
  <section>
    <label>Name <input name="name" required autofocus></label>
    <label>Database type
      <span class="select"><select name="driver" required></select>${icon("chevron")}</span>
    </label>
  </section>
  <section>
    <div class="row file">
      <label>File <input name="file" required spellcheck="false"></label>
      <button type="button" class="browse secondary">Browse…</button>
    </div>
    <div class="row server">
      <label>Host <input name="host" required value="localhost" spellcheck="false"></label>
      <label class="port">Port <input name="port" type="number" min="1" max="65535" required></label>
    </div>
    <p class="hint about"></p>
    <div class="row server">
      <label>User <input name="user" spellcheck="false" autocomplete="off"></label>
      <label>Password <input name="password" type="password" autocomplete="off"></label>
    </div>
    <p class="hint server">The password goes to your system's secret storage, never to the settings.</p>
    <label class="server">Database <input name="database" spellcheck="false" placeholder="Server default"></label>
    <label class="server">Encryption
      <span class="select"><select name="tls">
        <option value="verify">TLS, certificate verified</option>
        <option value="disable">None: the password and data travel in clear</option>
      </select>${icon("chevron")}</span>
    </label>
  </section>
  <section>
    <label class="check"><input name="readOnly" type="checkbox" checked> <span></span></label>
    <div class="writable" role="alert" hidden></div>
  </section>
  <div class="buttons">
    <button type="submit" value="save">Save</button>
    <button type="submit" value="test" class="secondary">Test Connection</button>
  </div>
  <div class="result" role="status" hidden></div>
</form>`;

const form = find<HTMLFormElement>("form");
const input = (name: string): HTMLInputElement => find(`[name="${name}"]`);
const result = find(".result");
const writable = find(".writable");
const buttons = document.querySelectorAll("button");

let products: Product[] = [];
const product = (): Product | undefined => products.find(({ id }) => id === input("driver").value);

function showWarning(): void {
  const chosen = product();
  const text =
    chosen?.readOnly === false
      ? `${chosen.name} has no read-only connections: queries on this one will be able to change data.\nTo be safe, use an account that cannot write.`
      : "Queries on this connection will be able to change data.";
  showMessage(writable, "warning", input("readOnly").checked ? "" : text);
}

/** Asks only for what the chosen database needs. */
function showFields(): void {
  const chosen = product();
  if (!chosen) {
    return;
  }
  const { address } = chosen;
  const isFile = address.type === "file";
  for (const element of document.querySelectorAll<HTMLElement>(".file, .server")) {
    element.hidden = isFile === element.classList.contains("server");
    // A hidden field must not stop the form.
    for (const field of element.querySelectorAll("input, select")) {
      (field as HTMLInputElement).disabled = element.hidden;
    }
  }
  if (address.type === "server") {
    input("user").required = address.user;
    const encrypts = address.tlsPort !== null;
    const verify = find<HTMLOptionElement>('[value="verify"]');
    if (!encrypts) {
      input("tls").value = "disable";
    } else if (verify.disabled) {
      // The user did not turn encryption off: the database chosen before did.
      input("tls").value = "verify";
    }
    verify.disabled = !encrypts;
  }
  const about = find(".about");
  about.textContent = chosen.hint;
  about.hidden = chosen.hint === null;
  const readOnly = input("readOnly");
  readOnly.disabled = !chosen.readOnly;
  readOnly.checked &&= chosen.readOnly;
  find(".check span").textContent = `Read-only, enforced by the ${isFile ? "database" : "server"}`;
  showWarning();
}

/** Follows the database type and the encryption, unless the user typed a port of their own. */
function suggestPort(): void {
  const port = input("port");
  const usual = products.flatMap(({ address }) =>
    address.type === "server" ? [address.port, address.tlsPort] : [],
  );
  const address = product()?.address;
  if (address?.type === "server" && (port.value === "" || usual.includes(port.valueAsNumber))) {
    const plain = input("tls").value === "disable";
    port.value = String(plain ? address.port : (address.tlsPort ?? address.port));
  }
}

function fill(connection: Connection): void {
  for (const name of ["name", "driver", "host", "user", "tls"] as const) {
    input(name).value = connection[name];
  }
  input("file").value = connection.file ?? "";
  input("port").value = connection.port === 0 ? "" : String(connection.port);
  input("database").value = connection.database ?? "";
  input("readOnly").checked = connection.readOnly;
  input("password").placeholder = "unchanged";
}

function values(): FormValues {
  const text = (name: string): string => input(name).value.trim();
  const common = {
    name: text("name"),
    driver: text("driver"),
    readOnly: input("readOnly").checked,
  };
  if (product()?.address.type === "file") {
    const file = { file: text("file"), host: "", port: 0, user: "", tls: "disable" as const };
    return { connection: { ...common, ...file }, password: "" };
  }
  const database = text("database");
  return {
    connection: {
      ...common,
      host: text("host"),
      port: input("port").valueAsNumber,
      user: text("user"),
      ...(database === "" ? {} : { database }),
      tls: text("tls") === "disable" ? "disable" : "verify",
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
input("driver").addEventListener("change", () => {
  // Read-only again, if the database chosen before could not be.
  input("readOnly").checked ||= input("readOnly").disabled;
  showFields();
  suggestPort();
});
find(".browse").addEventListener("click", () => {
  vscode.postMessage({ type: "browse" });
});
input("tls").addEventListener("change", suggestPort);
form.addEventListener("submit", (event) => {
  event.preventDefault();
  const test = event.submitter?.getAttribute("value") === "test";
  busy(true);
  showMessage(result, "busy", test ? "Connecting…" : "");
  vscode.postMessage({ type: test ? "test" : "save", ...values() });
});

window.addEventListener("message", ({ data }: MessageEvent<ToForm>) => {
  if (data.type === "edit") {
    find("h1").textContent = data.connection ? "Edit connection" : "New connection";
    ({ products } = data);
    const names = products.map(({ id, name }) => new Option(name, id));
    names.sort((a, b) => a.text.localeCompare(b.text));
    find<HTMLSelectElement>("select").replaceChildren(...names);
    if (data.connection) {
      fill(data.connection);
      showFields();
      return;
    }
    if (products.some(({ id }) => id === "postgres")) {
      input("driver").value = "postgres";
    }
    showFields();
    suggestPort();
    return;
  }
  if (data.type === "file") {
    input("file").value = data.path;
    return;
  }
  busy(false);
  showMessage(result, data.ok ? "ok" : "error", data.message);
});
vscode.postMessage({ type: "ready" });
