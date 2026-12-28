// How wide a text is in Helvetica, which every PDF reader has. Arial and Liberation Sans have the
// same widths, so a diagram has the same size on a page, in a picture and in a PDF.

export const FONT = "Helvetica, Arial, 'Liberation Sans', sans-serif";

/** In thousandths of the size, from the space to the tilde. */
const WIDTHS = [
  278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
  556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667,
  611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
  667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500,
  222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];
/** No letter of the bold font is much wider than that, compared to the other. */
const BOLD = 1.1;

function widthOf(char: string): number {
  const code = char.codePointAt(0) ?? 0;
  // An accent changes nothing.
  const plain = code < 0x250 ? (char.normalize("NFD").codePointAt(0) ?? code) : code;
  // Other alphabets have letters of any width: the widest, so that nothing overflows.
  return (WIDTHS[plain - 32] ?? 1000) / 1000;
}

export function measure(text: string, size: number, bold = false): number {
  let width = 0;
  for (const char of text) {
    width += widthOf(char);
  }
  return width * size * (bold ? BOLD : 1);
}

/** On one line, and no wider than `width`. */
export function cut(text: string, width: number, size: number, bold = false): string {
  // Those of the start are enough: a name of a megabyte is only read once.
  const line = text
    .slice(0, 500)
    .replaceAll(/[\s\p{Cc}]+/gu, " ")
    .toWellFormed();
  if (line.length === text.length && measure(line, size, bold) <= width) {
    return line;
  }
  let room = width - measure("…", size, bold);
  let kept = "";
  for (const char of line) {
    room -= measure(char, size, bold);
    if (room < 0) {
      break;
    }
    kept += char;
  }
  return `${kept.trimEnd()}…`;
}
