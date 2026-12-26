// Decimal numbers with all their digits, from the texts of the server. No page here.

/** `digits` × 10^-`scale`. */
export interface Exact {
  digits: bigint;
  scale: number;
}

const NUMBER = /^([+-]?)(\d*)(?:\.(\d*))?(?:e([+-]?\d{1,4}))?$/i;
/** Beyond the exponents of any float: writing the zeros would freeze the page. */
const MAX_EXPONENT = 400;

/** Undefined when the text is not a finite number. */
export function exact(text: string): Exact | undefined {
  const [, sign = "", whole = "", part = "", exponent = "0"] = NUMBER.exec(text) ?? [];
  const power = Number(exponent);
  if (whole + part === "" || Math.abs(power) > MAX_EXPONENT) {
    return undefined;
  }
  const digits = BigInt(whole + part) * (sign === "-" ? -1n : 1n);
  const scale = part.length - power;
  return scale < 0 ? { digits: digits * 10n ** BigInt(-scale), scale: 0 } : { digits, scale };
}

export function add(a: Exact, b: Exact): Exact {
  const scale = Math.max(a.scale, b.scale);
  const at = ({ digits, scale: from }: Exact): bigint =>
    from === scale ? digits : digits * 10n ** BigInt(scale - from);
  return { digits: at(a) + at(b), scale };
}

/** As many decimals as the most precise of what was added. */
export function write({ digits, scale }: Exact): string {
  const text = String(digits < 0n ? -digits : digits).padStart(scale + 1, "0");
  const point = text.length - scale;
  const sign = digits < 0n ? "-" : "";
  return sign + text.slice(0, point) + (scale > 0 ? `.${text.slice(point)}` : "");
}
