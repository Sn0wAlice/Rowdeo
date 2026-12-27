// What the comparison page shows of long values.

const LENGTH = 200;
/** Kept before the first character that differs. */
const BEFORE = 20;

/** A part of a text, never cut in the middle of a character. */
function cut(text: string, from: number): string {
  const isInside = (at: number): boolean => /^[\uDC00-\uDFFF]/.test(text.charAt(at));
  const start = isInside(from) ? from - 1 : from;
  const end = isInside(start + LENGTH) ? start + LENGTH - 1 : start + LENGTH;
  return `${start > 0 ? "…" : ""}${text.slice(start, end)}${end < text.length ? "…" : ""}`;
}

export const excerpt = (text: string | null): string | null => text && cut(text, 0);

/** Two values that are not the same, from where the difference shows. */
export function excerpts(
  left: string | null,
  right: string | null,
): [string | null, string | null] {
  const isShort = Math.max(left?.length ?? 0, right?.length ?? 0) <= LENGTH;
  if (left === null || right === null || left === right || isShort) {
    return [excerpt(left), excerpt(right)];
  }
  let first = 0;
  while (first < left.length && left.charAt(first) === right.charAt(first)) {
    first += 1;
  }
  const from = first <= LENGTH - BEFORE ? 0 : first - BEFORE;
  return [cut(left, from), cut(right, from)];
}
