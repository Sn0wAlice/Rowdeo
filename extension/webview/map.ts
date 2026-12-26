import type { Place } from "../src/messages.ts";
import { drawingOf, type Sheet } from "./place.ts";

/** Longer texts are cut on screen, and copied whole. */
const MAX_CHARS = 20_000;

function shape(tag: string, attributes: Record<string, string | number>, text = ""): SVGElement {
  const made = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [name, value] of Object.entries(attributes)) {
    made.setAttribute(name, String(value));
  }
  made.textContent = text;
  return made;
}

const path = (...steps: (string | number)[]): string => steps.join(" ");

function picture(sheet: Sheet, title: string): SVGElement {
  const { width, height, across, up, edges, bar } = sheet;
  const { left, right, top, bottom } = edges;
  const svg = shape("svg", { width, height, role: "img", "aria-label": title });
  const frame = { x: left, y: top, width: right - left, height: bottom - top };
  svg.append(shape("rect", { ...frame, class: "sheet" }));
  for (const { at, main } of across) {
    svg.append(
      shape("path", { d: path("M", at, top, "V", bottom), class: main ? "main" : "rule" }),
    );
  }
  for (const { at, main } of up) {
    svg.append(
      shape("path", { d: path("M", left, at, "H", right), class: main ? "main" : "rule" }),
    );
  }
  // Those of the two sides would be on each other in the corner.
  for (const { at, label } of up.filter(({ at }) => at > top + 12 && at < bottom - 20)) {
    svg.append(shape("text", { x: left + 4, y: at - 3 }, label));
  }
  let free = left;
  for (const { at, label } of across) {
    // About the width of its letters.
    const half = label.length * 3 + 4;
    if (at - half >= free && at + half <= right) {
      svg.append(shape("text", { x: at, y: bottom - 4, "text-anchor": "middle" }, label));
      free = at + half;
    }
  }
  // Over the labels, which must not hide where a shape is.
  svg.append(
    shape("path", { d: sheet.areas, class: "area" }),
    shape("path", { d: sheet.lines, class: "line" }),
    shape("path", { d: sheet.points, class: "ring" }),
    shape("path", { d: sheet.points, class: "point" }),
  );
  if (bar) {
    const [from, to, y] = [right - 8 - bar.length, right - 8, top + 20];
    svg.append(
      shape("path", { d: path("M", from, y - 4, "V", y, "H", to, "V", y - 4), class: "bar" }),
      shape("text", { x: to, y: y - 7, "text-anchor": "end" }, bar.label),
    );
  }
  return svg;
}

export interface Map {
  element: HTMLElement;
  /** Nothing without a place nor an error. */
  show(found: { place?: Place; error?: string } | undefined): void;
}

/** The shape of a value on a grid of latitudes and longitudes. Nothing is asked to anyone. */
export function createMap(name: string): Map {
  const element = document.createElement("figure");
  element.className = "map";
  element.hidden = true;
  const canvas = document.createElement("div");
  const caption = document.createElement("figcaption");
  const details = document.createElement("details");
  const summary = document.createElement("summary");
  summary.textContent = "Coordinates";
  const text = document.createElement("pre");
  text.tabIndex = 0;
  text.role = "region";
  text.ariaLabel = `Coordinates of ${name}, longitude or x first`;
  const copy = document.createElement("button");
  copy.type = "button";
  copy.className = "quiet";
  copy.textContent = "Copy as WKT";
  details.append(summary, text, copy);
  element.append(canvas, caption, details);

  let place: Place | undefined;
  let drawn = 0;

  function draw(): void {
    const width = Math.floor(element.clientWidth);
    if (!place || width === 0) {
      return;
    }
    drawn = width;
    const { sheet, title, notes } = drawingOf(place, width);
    canvas.replaceChildren(...(sheet ? [picture(sheet, `${name}: ${title}`)] : []));
    const first = document.createElement("b");
    first.textContent = title;
    const others = notes.map((note) => {
      const line = document.createElement("p");
      line.textContent = note;
      return line;
    });
    caption.replaceChildren(first, ...others);
  }

  copy.addEventListener("click", () => {
    const done = (said: string) => (): void => {
      copy.textContent = said;
    };
    navigator.clipboard.writeText(place?.text ?? "").then(done("Copied"), done("Not copied"));
  });
  new ResizeObserver(() => {
    if (Math.floor(element.clientWidth) !== drawn) {
      draw();
    }
  }).observe(element);

  return {
    element,
    show(found) {
      place = found?.place;
      element.hidden = !place && !found?.error;
      details.hidden = !place;
      copy.textContent = "Copy as WKT";
      const wkt = place?.text ?? "";
      text.textContent = wkt.length > MAX_CHARS ? `${wkt.slice(0, MAX_CHARS)}…` : wkt;
      if (place) {
        draw();
      } else {
        canvas.replaceChildren();
        caption.textContent = found?.error ?? "";
      }
    },
  };
}
