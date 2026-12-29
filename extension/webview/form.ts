import {
  COLOURS,
  type Connection,
  type FromForm,
  type FormValues,
  type Pasted,
  type Product,
  type ToForm,
} from "../src/messages.ts";
import { isLocal, lacksTls, productOf } from "./addresses.ts";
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
    <label>Colour
      <span class="select"><i class="colour"></i><select name="colour">
        <option value="">None</option>
        ${COLOURS.map((colour) => `<option value="${colour}">${colour[0]?.toUpperCase() ?? ""}${colour.slice(1)}</option>`).join("")}
      </select>${icon("chevron")}</span>
    </label>
  </section>
  <section>
    <div class="row browsed file">
      <label>File <input name="file" required spellcheck="false"></label>
      <button type="button" class="browse secondary" value="file">Browse…</button>
    </div>
    <div class="row server">
      <label>Host <input name="host" required value="localhost" spellcheck="false"
        pattern="(?!.*:\\/\\/)[^@]*" title="Only the name of the server, without a user or a password"></label>
      <label class="port">Port <input name="port" type="number" min="1" max="65535" required></label>
    </div>
    <p class="hint server paste">You can also paste a whole address here, such as <span class="address"></span></p>
    <p class="hint about"></p>
    <label class="check cluster"><input name="srv" type="checkbox">
      <span>The DNS lists the servers of this host, as for a mongodb+srv address</span></label>
    <div class="row server account">
      <label><span class="user"></span> <input name="user" spellcheck="false" autocomplete="off"></label>
      <label><span class="password"></span> <input name="password" type="password" autocomplete="off"></label>
    </div>
    <p class="hint server account">The <span class="password"></span> goes to your system's secret storage, never to the settings.</p>
    <div class="row cluster">
      <label>Replica set <input name="replicaSet" spellcheck="false" placeholder="None, or given by the DNS"></label>
      <label>Database of the account <input name="authDatabase" spellcheck="false" placeholder="admin"></label>
    </div>
    <div class="row browsed cluster">
      <label>Client certificate <input name="certificate" spellcheck="false" placeholder="None"></label>
      <button type="button" class="browse secondary" value="certificate">Browse…</button>
    </div>
    <p class="hint cluster">A PEM file with the certificate and its key. Rowdeo keeps its path, not the key. To sign in with it, leave the user empty: the password is then the passphrase of the key.</p>
    <label class="server">Database <input name="database" spellcheck="false" placeholder="Server default"></label>
    <label class="server">Encryption
      <span class="select"><select name="tls">
        <option value="verify">TLS, certificate verified</option>
        <option value="disable">None: the password and data travel in clear</option>
      </select>${icon("chevron")}</span>
    </label>
  </section>
  <section>
    <label class="check mode"><input name="readOnly" type="checkbox" checked> <span></span></label>
    <div class="writable" role="alert" hidden></div>
  </section>
  <div class="buttons">
    <button type="submit" value="save">Save</button>
    <button type="submit" value="test" class="secondary">Test Connection</button>
  </div>
  <div class="result" role="status" hidden></div>
  <button type="button" class="plain secondary" hidden>Test Without Encryption</button>
</form>`;

const CLUSTER = ["replicaSet", "authDatabase", "certificate"] as const;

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
  const fields = ".file, .server, .account, .cluster";
  for (const element of document.querySelectorAll<HTMLElement>(fields)) {
    element.hidden = element.classList.contains("cluster")
      ? chosen.service === null
      : !element.classList.contains(address.type);
    // A hidden field must not stop the form.
    for (const field of element.querySelectorAll("input, select")) {
      (field as HTMLInputElement).disabled = element.hidden;
    }
  }
  const [scheme] = chosen.schemes;
  // The hint of a database with several servers says it already.
  find(".paste").hidden ||= scheme === undefined || chosen.service !== null;
  find(".address").textContent = `${scheme ?? ""}://user:password@host/database`;
  const isAccount = address.type === "account";
  find("span.user").textContent = isAccount ? "Account ID" : "User";
  find("label .password").textContent = isAccount ? "Token" : "Password";
  find(".hint .password").textContent = isAccount ? "token" : "password";
  input("user").placeholder = isAccount ? "Found with the token" : "";
  input("user").required = address.type === "server" && address.user;
  if (address.type === "server") {
    const encrypts = address.tlsPort !== null;
    const verify = find<HTMLOptionElement>('[value="verify"]');
    if (!encrypts) {
      input("tls").value = "disable";
    } else if (verify.disabled) {
      // The user did not turn encryption off: the database chosen before did.
      input("tls").value = "verify";
    }
    verify.disabled = !encrypts;
    showServers();
  }
  const about = find(".about");
  about.textContent = chosen.hint;
  about.hidden = chosen.hint === null;
  const readOnly = input("readOnly");
  readOnly.disabled = !chosen.readOnly;
  readOnly.checked &&= chosen.readOnly;
  find(".mode span").textContent = `Read-only, enforced by the ${isFile ? "database" : "server"}`;
  showWarning();
}

const isSrv = (): boolean => input("srv").checked && !input("srv").disabled;

/** The DNS gives the ports, and nobody checks what it says without TLS. */
function showServers(): void {
  find(".port").hidden = isSrv();
  input("port").disabled = isSrv();
  find<HTMLOptionElement>('[value="disable"]').disabled = isSrv();
  if (isSrv()) {
    input("tls").value = "verify";
  }
}

/** An address goes to the driver, and leaves the field at once: it may hold a password. */
function takeAddress(text: string): boolean {
  if (product()?.address.type !== "server" || !text.includes("://")) {
    return false;
  }
  const other = productOf(text, products, input("driver").value);
  if (other !== undefined && other !== input("driver").value) {
    input("driver").value = other;
    input("driver").dispatchEvent(new Event("change"));
  }
  input("host").value = "";
  busy(true);
  showMessage(result, "busy", "Reading the address…");
  vscode.postMessage({ type: "address", driver: input("driver").value, text });
  return true;
}

/** What the address does not say is emptied: it was about another one. */
function fillAddress(address: Pasted): void {
  for (const name of ["user", "password", "host", "database", ...CLUSTER] as const) {
    input(name).value = address[name];
  }
  input("srv").checked = address.srv;
  input("port").value = address.port === null ? "" : String(address.port);
  if (!find<HTMLOptionElement>('[value="verify"]').disabled) {
    input("tls").value = "verify";
  }
  showServers();
  suggestPort();
  const text = ["The address filled in the fields.", ...address.notes].join("\n");
  showMessage(result, address.notes.length > 0 ? "warning" : "ok", text);
  result.scrollIntoView({ block: "nearest" });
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

function showColour(): void {
  find(".colour").dataset["colour"] = input("colour").value;
}

function fill(connection: Connection): void {
  input("colour").value = connection.colour ?? "";
  showColour();
  for (const name of ["name", "driver", "host", "user", "tls"] as const) {
    input(name).value = connection[name];
  }
  input("file").value = connection.file ?? "";
  input("port").value = connection.port === 0 ? "" : String(connection.port);
  input("database").value = connection.database ?? "";
  input("readOnly").checked = connection.readOnly;
  input("srv").checked = connection.cluster?.srv ?? false;
  for (const name of CLUSTER) {
    input(name).value = connection.cluster?.[name] ?? "";
  }
  input("password").placeholder = "unchanged";
}

function values(): FormValues {
  const text = (name: string): string => input(name).value.trim();
  const colour = COLOURS.find((one) => one === input("colour").value);
  const common = {
    name: text("name"),
    driver: text("driver"),
    readOnly: input("readOnly").checked,
    ...(colour ? { colour } : {}),
  };
  if (product()?.address.type === "file") {
    const file = { file: text("file"), host: "", port: 0, user: "", tls: "disable" as const };
    return { connection: { ...common, ...file }, password: "" };
  }
  if (product()?.address.type === "account") {
    const account = { host: "", port: 0, user: text("user"), tls: "verify" as const };
    return { connection: { ...common, ...account }, password: input("password").value };
  }
  const database = text("database");
  const cluster = {
    srv: isSrv(),
    replicaSet: text("replicaSet"),
    authDatabase: text("authDatabase"),
    certificate: text("certificate"),
  };
  return {
    connection: {
      ...common,
      host: text("host"),
      port: isSrv() ? 0 : input("port").valueAsNumber,
      user: text("user"),
      ...(database === "" ? {} : { database }),
      tls: text("tls") === "disable" ? "disable" : "verify",
      ...(product()?.service == null ? {} : { cluster }),
    },
    password: input("password").value,
  };
}

function busy(isBusy: boolean): void {
  for (const button of buttons) {
    button.disabled = isBusy;
  }
}

input("colour").addEventListener("change", showColour);
input("readOnly").addEventListener("change", showWarning);
input("driver").addEventListener("change", () => {
  // Read-only again, if the database chosen before could not be.
  input("readOnly").checked ||= input("readOnly").disabled;
  showFields();
  suggestPort();
});
for (const button of document.querySelectorAll<HTMLButtonElement>(".browse")) {
  button.addEventListener("click", () => {
    const field = button.value === "certificate" ? "certificate" : "file";
    vscode.postMessage({ type: "browse", field });
  });
}
input("srv").addEventListener("change", () => {
  showServers();
  suggestPort();
});
input("host").addEventListener("paste", (event) => {
  if (takeAddress(event.clipboardData?.getData("text") ?? "")) {
    event.preventDefault();
  }
});
// Typed, or dropped there.
input("host").addEventListener("change", () => {
  takeAddress(input("host").value);
});
input("tls").addEventListener("change", suggestPort);
// A name is only needed to save. The click comes before the form is checked.
const testButton = find<HTMLButtonElement>('[value="test"]');
testButton.addEventListener("click", () => {
  input("name").required = false;
});
find('[value="save"]').addEventListener("click", () => {
  input("name").required = true;
});
const plain = find(".plain");
plain.addEventListener("click", () => {
  input("tls").value = "disable";
  suggestPort();
  testButton.click();
});
form.addEventListener("submit", (event) => {
  event.preventDefault();
  plain.hidden = true;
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
    input(data.field).value = data.path;
    return;
  }
  busy(false);
  if (data.type === "address") {
    fillAddress(data.address);
    return;
  }
  showMessage(result, data.ok ? "ok" : "error", data.message);
  const { host, tls } = values().connection;
  // Anywhere else, a server without TLS is not a reason to do without.
  plain.hidden = data.ok || tls === "disable" || !isLocal(host) || !lacksTls(data.message);
  result.scrollIntoView({ block: "nearest" });
});
vscode.postMessage({ type: "ready" });
