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

/** Which of two is the largest, as `sort` wants it. */
export function compare(a: Exact, b: Exact): number {
  const { digits } = add(a, { digits: -b.digits, scale: b.scale });
  return digits > 0n ? 1 : digits < 0n ? -1 : 0;
}

/** Rounded to six decimals more than what is divided, without the zeros at the end. */
export function divide({ digits, scale }: Exact, by: number): Exact {
  const [top, bottom] = [digits * 10n ** 6n * 2n, BigInt(by) * 2n];
  const half = BigInt(digits < 0n ? -by : by);
  return trim({ digits: (top + half) / bottom, scale: scale + 6 });
}

/** The same number, always written in the same way. */
export function trim({ digits, scale }: Exact): Exact {
  while (scale > 0 && digits % 10n === 0n) {
    digits /= 10n;
    scale--;
  }
  return { digits, scale };
}

/** As many decimals as the most precise of what was added. */
export function write({ digits, scale }: Exact): string {
  const text = String(digits < 0n ? -digits : digits).padStart(scale + 1, "0");
  const point = text.length - scale;
  const sign = digits < 0n ? "-" : "";
  return sign + text.slice(0, point) + (scale > 0 ? `.${text.slice(point)}` : "");
}
