import assert from "node:assert/strict";
import { test } from "node:test";
import { ByTable, keysOf } from "../src/byTable.ts";
import type { Format } from "../src/messages.ts";
import { choicesFor, display, inCell } from "../webview/display.ts";

const all = (format: Format, values: Record<string, string | undefined>): void => {
  for (const [text, shown] of Object.entries(values)) {
    assert.equal(display(text, format), shown, `${text} as ${format}`);
  }
};

test("writes amounts with every digit", () => {
  all("currency:EUR", {
    "1234.5": "€1,234.50",
    "12.5000": "€12.50",
    "-0.12345": "-€0.12345",
    "12345678901234567890.125": "€12,345,678,901,234,567,890.125",
    "1e3": "€1,000.00",
    NaN: undefined,
    "": undefined,
    "12 EUR": undefined,
    ["9".repeat(500)]: undefined,
  });
  all("currency:JPY", { "1234": "¥1,234", "1234.5": "¥1,234.5" });
});

test("writes both kinds of percentages", () => {
  all("fraction", { "0.25": "25%", "0.12345": "12.345%", "1": "100%", "-0.005": "-0.5%" });
  all("percent", { "25": "25%", "12.345": "12.345%", "1234": "1,234%", x: undefined });
  const digits = "0.12345678901234567890123";
  assert.equal(display(digits, "fraction"), "12.345678901234567890123%");
});

test("indents JSON without reading its numbers", () => {
  assert.equal(
    display('{"id":12345678901234567890,"a":[1.10,{}],"b":[],"c":"x, {\\"y\\": 1}"}', "json"),
    `{
  "id": 12345678901234567890,
  "a": [
    1.10,
    {}
  ],
  "b": [],
  "c": "x, {\\"y\\": 1}"
}`,
  );
  // An array of PostgreSQL, a text cut short, and values that indenting would not change.
  all("json", { "{1,2}": undefined, '{"a":1': undefined, "12": undefined, '"a"': undefined });
  const big = JSON.stringify({ text: "a".repeat(5_000_000), escapes: "\n".repeat(500_000) });
  assert.deepEqual(JSON.parse(display(big, "json") ?? ""), JSON.parse(big));
  const deep = "[".repeat(3000) + "]".repeat(3000);
  assert.ok((display(deep, "json")?.length ?? Infinity) < 1_000_000);
});

test("only links to pages", () => {
  all("link", {
    "https://example.com/a?b=1": "https://example.com/a?b=1",
    "HTTP://Example.com": "http://example.com/",
    "javascript:alert(1)": undefined,
    "command:workbench.action.quit": undefined,
    "file:///etc/passwd": undefined,
    "vscode://file/x": undefined,
    "see https://example.com": undefined,
    "https://": undefined,
    "https://a b": undefined,
  });
});

test("writes UUIDs and hexadecimal", () => {
  const shown = "00112233-4455-6677-8899-aabbccddeeff";
  const digits = "00112233445566778899AABBCCDDEEFF";
  all("uuid", {
    [digits]: shown,
    [`0x${digits}`]: shown,
    [`\\x${digits}`]: shown,
    [`X'${digits}'`]: shown,
    "0x0011": undefined,
    text: undefined,
  });
  all("hex", { "255": "0xff", "-1": "-0x1", "18446744073709551615": "0xffffffffffffffff" });
  all("hex", { "1.5": undefined, "": undefined, text: undefined });
});

test("shows what does not fit as it is", () => {
  assert.equal(inCell("n/a", "currency:EUR"), "n/a");
  assert.equal(inCell('{"a":1}', "json"), '{"a":1}');
  assert.equal(inCell("12", undefined), "12");
});

test("offers the formats that change something", () => {
  const offered = (...values: string[]): string =>
    choicesFor(values)
      .map(({ format }) => format)
      .join(" ");
  assert.equal(offered("a", "b"), "");
  assert.equal(offered("a", "0.5"), "currency:USD fraction percent");
  assert.equal(offered("5"), "currency:USD fraction percent hex");
  assert.equal(offered("https://example.com"), "link");
  assert.deepEqual(choicesFor(['{"a":1}']), [{ format: "json", example: '{ "a": 1 }' }]);
});

test("keeps the formats of each table until its connection goes", async () => {
  const stored = new Map<string, unknown>();
  const storage = {
    get: <T>(key: string, otherwise: T): T => (stored.get(key) as T | undefined) ?? otherwise,
    update: (key: string, value: unknown): Promise<void> => {
      if (value === undefined) {
        stored.delete(key);
      } else {
        stored.set(key, value);
      }
      return Promise.resolve();
    },
  };
  const formats = new ByTable<Record<string, Format>>(storage, "formats");
  await formats.set("one", ["db", "orders"], { price: "currency:EUR" });
  await formats.set("one", ["db", "users"], { site: "link" });
  assert.deepEqual(formats.get("one", ["db", "orders"]), { price: "currency:EUR" });
  assert.equal(formats.get("two", ["db", "orders"]), undefined);
  assert.ok([...stored.keys()].every((key) => keysOf("one").includes(key)));
  await formats.set("one", ["db", "orders"], undefined);
  await formats.set("one", ["db", "users"], undefined);
  assert.equal(stored.size, 0);
});
