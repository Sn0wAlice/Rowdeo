// Writes a drawing as a PDF of one page: lines and texts, so it stays sharp and can be searched.

import type { Shape, Tone } from "./arranging.ts";
import { measure } from "./lettering.ts";

/** How much of each point a text covers, from 0 to 255. */
export interface Paint {
  width: number;
  height: number;
  cover: Uint8Array;
}

/** The fonts of a PDF reader only have these letters, after those of Latin 1. */
const MORE = "€\0‚ƒ„…†‡ˆ‰Š‹Œ\0Ž\0\0‘’“”•–—˜™š›œ\0žŸ";
/** Points for a pixel: 72 in an inch, instead of 96. */
const SCALE = 0.75;
/** No reader has to open a wider page. */
const WIDEST = 14_400;
/** How much of its size a letter goes above its line, and below it. */
export const ABOVE = 1;
export const BELOW = 0.4;

const number = (value: number): string => String(Math.round(value * 100) / 100);

/** As hexadecimal, or null when a letter is missing. */
function encode(text: string): string | null {
  let bytes = "";
  for (const char of text) {
    const code = char.codePointAt(0) ?? 0;
    const more = char === "\0" ? -1 : MORE.indexOf(char);
    const byte = (code >= 32 && code < 127) || (code >= 160 && code < 256) ? code : more + 128;
    if (byte < 32 || byte === 127) {
      return null;
    }
    bytes += byte.toString(16).padStart(2, "0");
  }
  return bytes;
}

const titleOf = (text: string): string =>
  `FEFF${Array.from({ length: text.length }, (_, i) => text.charCodeAt(i).toString(16).padStart(4, "0")).join("")}`;

/** `paint` draws the texts whose letters the fonts of the readers do not have. */
export function pdf(
  title: string,
  drawing: { shapes: Shape[]; width: number; height: number },
  colors: Record<Tone, string>,
  paint: (text: string, size: number, bold: boolean) => Paint,
): Uint8Array<ArrayBuffer> {
  const color = (tone: Tone): string =>
    [1, 3, 5].map((at) => number(parseInt(colors[tone].slice(at, at + 2), 16) / 255)).join(" ");
  const scale = Math.min(SCALE, WIDEST / drawing.width, WIDEST / drawing.height);
  const [width, height] = [drawing.width * scale, drawing.height * scale];
  const images: { paint: Paint; tone: Tone }[] = [];
  // From here on, y goes down as on a screen.
  const lines = [`${scale.toFixed(6)} 0 0 ${(-scale).toFixed(6)} 0 ${number(height)} cm`];
  for (const shape of drawing.shapes) {
    if (shape.type === "box") {
      const place = [shape.x, shape.y, shape.width, shape.height].map(number).join(" ");
      lines.push(`${color("card")} rg ${color("line")} RG 1 w ${place} re B`);
    } else if (shape.type === "text") {
      const { x, y, text, size, bold, tone } = shape;
      const bytes = encode(text);
      if (bytes !== null) {
        const font = `/${bold ? "B" : "R"} ${number(size)} Tf`;
        lines.push(
          `BT ${color(tone)} rg ${font} 1 0 0 -1 ${number(x)} ${number(y)} Tm <${bytes}> Tj ET`,
        );
        continue;
      }
      images.push({ paint: paint(text, size, bold), tone });
      const [wide, high] = [measure(text, size, bold), size * (ABOVE + BELOW)];
      const place = [wide, 0, 0, -high, x, y + size * BELOW].map(number).join(" ");
      lines.push(`q ${place} cm /I${String(images.length - 1)} Do Q`);
    } else {
      const points = shape.points.map(number);
      const at = (from: number, to: number): string => points.slice(from, to).join(" ");
      lines.push(
        shape.type === "curve"
          ? `${color(shape.tone)} RG 1.2 w [${shape.dashed ? "5 4" : ""}] 0 d ${at(0, 2)} m ${at(2, 8)} c S [] 0 d`
          : `${color(shape.tone)} rg ${at(0, 2)} m ${at(2, 4)} l ${at(4, 6)} l f`,
      );
    }
  }

  const parts: Uint8Array[] = [];
  const offsets: number[] = [];
  let written = 0;
  const encoder = new TextEncoder();
  const write = (part: string | Uint8Array): void => {
    const bytes = typeof part === "string" ? encoder.encode(part) : part;
    parts.push(bytes);
    written += bytes.length;
  };
  const object = (facts: string, stream?: Uint8Array): void => {
    offsets.push(written);
    write(`${String(offsets.length)} 0 obj\n`);
    if (stream) {
      write(`<< ${facts} /Length ${String(stream.length)} >>\nstream\n`);
      write(stream);
      write("\nendstream");
    } else {
      write(`<< ${facts} >>`);
    }
    write("\nendobj\n");
  };
  const FIRST_IMAGE = 8;
  const names = images.map((_, i) => `/I${String(i)} ${String(FIRST_IMAGE + i * 2)} 0 R`).join(" ");
  const font = (name: string): string =>
    `/Type /Font /Subtype /Type1 /BaseFont /${name} /Encoding /WinAnsiEncoding`;
  write("%PDF-1.4\n");
  object("/Type /Catalog /Pages 2 0 R");
  object("/Type /Pages /Kids [3 0 R] /Count 1");
  object(
    `/Type /Page /Parent 2 0 R /MediaBox [0 0 ${number(width)} ${number(height)}] /Contents 4 0 R ` +
      `/Resources << /Font << /R 5 0 R /B 6 0 R >> /XObject << ${names} >> >>`,
  );
  object("", encoder.encode(lines.join("\n")));
  object(font("Helvetica"));
  object(font("Helvetica-Bold"));
  object(`/Title <${titleOf(title)}> /Producer (Rowdeo)`);
  for (const [index, image] of images.entries()) {
    const { width, height, cover } = image.paint;
    const facts = "/Type /XObject /Subtype /Image /BitsPerComponent 8";
    const size = (width: number, height: number): string =>
      `/Width ${String(width)} /Height ${String(height)}`;
    const mask = `/SMask ${String(FIRST_IMAGE + index * 2 + 1)} 0 R`;
    // One point of colour, stretched: the mask gives it the shape of the text.
    const hex = colors[image.tone];
    const point = Uint8Array.from([1, 3, 5], (at) => parseInt(hex.slice(at, at + 2), 16));
    object(`${facts} ${size(1, 1)} /ColorSpace /DeviceRGB ${mask}`, point);
    object(`${facts} ${size(width, height)} /ColorSpace /DeviceGray`, cover);
  }
  const table = written;
  const total = String(offsets.length + 1);
  const rows = offsets.map((offset) => `${String(offset).padStart(10, "0")} 00000 n \n`);
  write(`xref\n0 ${total}\n0000000000 65535 f \n${rows.join("")}`);
  write(
    `trailer\n<< /Size ${total} /Root 1 0 R /Info 7 0 R >>\nstartxref\n${String(table)}\n%%EOF\n`,
  );
  const whole = new Uint8Array(written);
  let at = 0;
  for (const part of parts) {
    whole.set(part, at);
    at += part.length;
  }
  return whole;
}
