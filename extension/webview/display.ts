// How a column can be shown. Only what is drawn changes: a copy, an edit or an export has the text
// of the server. No page here: this is tested alone.

import type { Format, FormatChoice } from "../src/messages.ts";
import { linkTo } from "../src/links.ts";
import { exact, trim, write } from "./exact.ts";

/** Longer than any number worth reading. */
const MAX_DIGITS = 400;
/** What `Intl` can write. */
const MAX_DECIMALS = 100;
/** Data nested thousands of times must not become gigabytes of spaces. */
const MAX_INDENT = 50;
const EXAMPLE_CHARS = 60;

const NAMES: Record<string, string> = {
  fraction: "percent",
  percent: "percent",
  json: "JSON",
  link: "link",
  uuid: "UUID",
  hex: "hex",
};

/** Making one takes longer than using it for a whole screen. */
const writers = new Map<string, Intl.NumberFormat>();
function writer(options: Intl.NumberFormatOptions, decimals: number): Intl.NumberFormat {
  const key = JSON.stringify([options, decimals]);
  let made = writers.get(key);
  if (!made) {
    made = new Intl.NumberFormat("en-US", options);
    // Never fewer decimals than the value has: a rounded amount would be another one.
    const least = made.resolvedOptions().minimumFractionDigits ?? 0;
    made = new Intl.NumberFormat("en-US", {
      ...options,
      maximumFractionDigits: Math.max(least, decimals),
    });
    writers.set(key, made);
  }
  return made;
}

/** `shift`: decimals that the style takes away. */
function number(text: string, options: Intl.NumberFormatOptions, shift = 0): string | undefined {
  const read = text.length > MAX_DIGITS ? undefined : exact(text);
  if (!read) {
    return undefined;
  }
  const value = trim(read);
  // As a text, `Intl` keeps every digit.
  return value.scale > MAX_DECIMALS
    ? undefined
    : writer(options, value.scale - shift).format(write(value) as Intl.StringNumericLiteral);
}

/** Only spaces and line breaks change: a number read by `JSON.parse` could lose digits. */
function indent(text: string): string | undefined {
  if (!/^\s*[[{]/.test(text)) {
    return undefined;
  }
  try {
    JSON.parse(text);
  } catch {
    return undefined;
  }
  const tokens = text.match(/"(?:[^"\\]+|\\.)*"|[{}[\],:]|[^\s{}[\],:"]+/g) ?? [];
  let depth = 0;
  const line = (): string => `\n${"  ".repeat(Math.min(depth, MAX_INDENT))}`;
  return tokens
    .map((token, index) => {
      const [before = "", after = ""] = [tokens[index - 1], tokens[index + 1]];
      switch (token) {
        case "{":
        case "[":
          depth++;
          return /^[}\]]$/.test(after) ? token : token + line();
        case "}":
        case "]":
          depth--;
          return /^[{[]$/.test(before) ? token : line() + token;
        case ",":
          return token + line();
        case ":":
          return ": ";
        default:
          return token;
      }
    })
    .join("");
}

/** Where a value leads, if it is the address of a page. Nothing else becomes a link. */
function address(text: string): string | undefined {
  return /^https?:\/\/\S+$/i.test(text) ? linkTo(text) : undefined;
}

/** The 16 bytes of a UUID, as the databases write bytes. */
function uuid(text: string): string | undefined {
  const [, digits] = /^(?:0x|\\x|x')?([\da-f]{32})'?$/i.exec(text) ?? [];
  return digits?.toLowerCase().replace(/^(.{8})(.{4})(.{4})(.{4})/, "$1-$2-$3-$4-");
}

function hexadecimal(text: string): string | undefined {
  if (text.length > MAX_DIGITS || !/^-?\d+$/.test(text)) {
    return undefined;
  }
  const value = BigInt(text);
  return value < 0n ? `-0x${(-value).toString(16)}` : `0x${value.toString(16)}`;
}

/** Undefined when the value is not one for this format: it is then shown as it is. */
export function display(text: string, format: Format): string | undefined {
  switch (format) {
    case "fraction":
      return number(text, { style: "percent" }, 2);
    case "percent":
      return number(text, { style: "unit", unit: "percent" });
    case "json":
      return indent(text);
    case "link":
      return address(text);
    case "uuid":
      return uuid(text);
    case "hex":
      return hexadecimal(text);
    default:
      return number(text, { style: "currency", currency: format.slice("currency:".length) });
  }
}

/** On the single line of a cell, JSON and links keep their text. */
export const inCell = (text: string, format: Format | undefined): string =>
  (format && format !== "json" && format !== "link" ? display(text, format) : undefined) ?? text;

/** Goes after the type of a column: what is on screen is not the text of the server. */
export const nameOf = (format: Format): string => NAMES[format] ?? format.slice("currency:".length);

/** The formats that change something in at least one of these values, with what it becomes. */
export function choicesFor(values: readonly string[]): FormatChoice[] {
  const formats = ["currency:USD", "fraction", "percent", "json", "link", "uuid", "hex"] as const;
  return formats.flatMap((format) => {
    for (const value of values) {
      const shown = display(value, format);
      if (shown !== undefined) {
        const line = shown.replaceAll(/\s+/g, " ");
        const example = line.length > EXAMPLE_CHARS ? `${line.slice(0, EXAMPLE_CHARS)}…` : line;
        return [{ format, example }];
      }
    }
    return [];
  });
}
