import assert from "node:assert/strict";
import { test } from "node:test";
import type { Place, Point } from "../src/messages.ts";
import { drawingOf, latitude, longitude } from "../webview/place.ts";

const place = (kind: "point" | "line" | "polygon", line: Point[], more = {}): Place => ({
  text: "",
  shapes: [{ kind, lines: [line] }],
  degrees: true,
  round: false,
  system: "SRID 4326",
  more: false,
  ...more,
});
const numbers = (path: string): number[] => (path.match(/-?[\d.]+/g) ?? []).map(Number);

void test("a point alone is shown in the whole world", () => {
  const { sheet, title, notes } = drawingOf(place("point", [[2.35, 48.85]]), 360);
  assert.equal(title, "48.85° N, 2.35° E");
  assert.deepEqual(notes, []);
  assert.deepEqual(numbers(sheet?.points ?? "").slice(0, 2), [182.3, 41.1]);
  assert.equal(sheet?.height, 180);
  assert.deepEqual(
    sheet.up.map(({ label }) => label),
    ["60° S", "30° S", "0°", "30° N", "60° N"],
  );
});

void test("a shape keeps its proportions, and says its size", () => {
  // At 60° north, a degree of longitude is half of one of latitude.
  const square: Point[] = [
    [10, 59.5],
    [12, 59.5],
    [12, 60.5],
    [10, 60.5],
    [10, 59.5],
  ];
  const { sheet, title } = drawingOf(place("polygon", square), 300);
  const [x0 = 0, y0 = 0, x1 = 0, , , y2 = 0] = numbers(sheet?.areas ?? "");
  assert.ok(Math.abs((x1 - x0) / (y0 - y2) - 1) < 0.01);
  assert.equal(title, "1 polygon, 5 points: 59.5° N to 60.5° N, 10° E to 12° E");
  assert.ok(sheet?.bar);
  assert.equal(sheet.bar.label, "50 km");
  assert.ok(Math.abs(sheet.bar.length / (y0 - y2) - 50 / 111.195) < 0.01);
  for (const { at } of sheet.across) {
    assert.ok(at >= 0 && at <= 300);
  }
});

void test("what is not in degrees is never drawn as if it were", () => {
  const point: Point[] = [[48.85, 2.35]];
  const unknown = drawingOf(place("point", point, { degrees: false, system: null }), 300);
  assert.equal(unknown.title, "x 48.85, y 2.35");
  assert.match(unknown.notes.join(), /does not say its system/);
  const metres = drawingOf(
    place("point", [[261600, 6250000]], { degrees: false, system: "SRID 3857" }),
    300,
  );
  assert.match(metres.notes.join(), /SRID 3857/);
  for (const { sheet } of [unknown, metres]) {
    assert.equal(sheet?.bar, undefined);
    assert.ok(sheet?.across.every(({ label }) => !label.includes("°")));
  }
  const wrong = drawingOf(place("point", [[261600, 6250000]]), 300);
  assert.equal(wrong.title, "x 261600, y 6250000");
  assert.match(wrong.notes.join(), /no longitudes and latitudes/);
});

void test("the 180th meridian and the poles", () => {
  const across: Point[] = [
    [179, 0],
    [-179, 0],
    [-179, 1],
    [179, 0],
  ];
  const near = drawingOf(place("polygon", across, { round: true }), 300);
  assert.match(near.title, /179° E to 179° W/);
  const flat = drawingOf(place("polygon", across), 300);
  assert.match(flat.notes.join(), /more than half of the world/);
  const pole: Point[] = [
    [0, 80],
    [120, 80],
    [-120, 80],
    [0, 80],
  ];
  const round = drawingOf(place("polygon", pole, { round: true }), 300);
  assert.equal(round.sheet, undefined);
  assert.match(round.title, /pole/);
});

void test("odd shapes still give a drawing", () => {
  assert.equal(drawingOf({ ...place("point", []), shapes: [] }, 300).sheet, undefined);
  const lines: Point[][] = [
    [
      [1, 1],
      [1, 1],
    ],
    [
      [0, 0],
      [1e-9, 0],
    ],
    [
      [0, -90],
      [0, 90],
    ],
    [
      [-180, -90],
      [180, 90],
    ],
    [
      [5, 5],
      [5, 6],
    ],
  ];
  for (const line of lines) {
    for (const degrees of [true, false]) {
      const { sheet } = drawingOf(place("line", line, { degrees }), 246);
      assert.ok(sheet && !JSON.stringify(sheet).includes("null"), JSON.stringify(sheet));
      assert.ok(!sheet.lines.includes("NaN") && sheet.across.length < 12 && sheet.up.length < 12);
      assert.ok(numbers(sheet.lines).every((n) => n >= -0.1 && n <= 246.1));
    }
  }
  const huge = drawingOf(
    place(
      "line",
      [
        [1e300, 0],
        [-1e300, 5],
      ],
      { degrees: false },
    ),
    300,
  );
  assert.ok(!JSON.stringify(huge).includes("null"));
});

void test("sides of the world", () => {
  assert.deepEqual(
    [latitude(-33.9), latitude(0), longitude(-70.25), longitude(181)],
    ["33.9° S", "0°", "70.25° W", "179° W"],
  );
});
