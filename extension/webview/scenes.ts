// Drawn for Rowdeo. The resting state is what the markup says; `empty.css` only animates the way
// there, so that nothing is lost without animations.

/** A rope, with its twist on top. */
const rope = (d: string, name = ""): string =>
  `<g class="${name}"><path class="rope" pathLength="1" d="${d}"/><path class="twist" d="${d}"/></g>`;
const loop = (x: number, y: number, rx: number, ry: number): string =>
  `M${String(x - rx)} ${String(y)}a${String(rx)} ${String(ry)} 0 1 1 ${String(2 * rx)} 0a${String(rx)} ${String(ry)} 0 1 1 ${String(-2 * rx)} 0`;
/** A row of a table. */
const row = (x: number, y: number, name = ""): string =>
  `<g class="${name}"><rect class="card" x="${String(x)}" y="${String(y)}" width="56" height="14" rx="3"/><path class="ink" d="M${String(x + 7)} ${String(y + 7)}h10m6 0h26"/></g>`;
const GROUND = '<path class="ground" d="M14 100h132"/>';

export const SCENES = {
  /** The lasso of the logo writes its R. */
  logo: `<mask id="gap" maskUnits="userSpaceOnUse" x="0" y="0" width="96" height="96"><rect fill="#fff" width="96" height="96"/><path stroke="#000" stroke-width="15" fill="none" d="M52 54C38 55 24 52 11 44"/></mask>
<g transform="translate(32 8)"><g mask="url(#gap)">${rope("M28 87V35C28 18 42 10 58 10C75 10 87 19 87 31C87 45 71 53 52 54", "draw one")}</g>${rope("M52 54C38 55 24 52 11 44", "draw two")}${rope("M55 54C65 59 69 76 85 87", "draw three")}</g>`,
  /** The loop turns above the hand. */
  twirl: `${GROUND}<ellipse class="shadow" cx="80" cy="100" rx="34" ry="3"/><g class="swing">${rope("M80 54C74 70 86 80 80 98")}<g class="spin">${rope(loop(80, 38, 46, 15))}</g><circle class="knot" cx="80" cy="53" r="5"/></g>`,
  /** A tumbleweed of rope rolls in. */
  tumbleweed: `${GROUND}<ellipse class="shadow roll-shadow" cx="80" cy="100" rx="22" ry="3"/><g class="roll"><g class="turn thin">${rope(loop(80, 74, 25, 25))}${rope(loop(77, 70, 17, 19))}${rope(loop(86, 78, 17, 15))}<g transform="rotate(35 80 74)">${rope(loop(80, 74, 24, 11))}</g><g transform="rotate(115 80 74)">${rope(loop(80, 74, 24, 9))}</g>${rope("M99 58C107 54 108 47 103 44M58 86C51 88 47 84 49 79")}</g></g><g class="dust"><circle cx="40" cy="96" r="2"/><circle cx="31" cy="92" r="3"/><circle cx="21" cy="96" r="2"/></g>`,
  /** The loop falls flat, the row is already gone. */
  miss: `${GROUND}<g class="throw">${rope("M4 74C16 92 24 96 34 95")}${rope(loop(62, 95, 28, 7))}<circle class="knot" cx="35" cy="95" r="5"/></g><g class="escape"><g transform="rotate(-12 124 62)">${row(96, 55)}</g></g><g class="marks"><path class="ground" d="M88 76l-7 5M98 82l-6 6M84 66l-9 2"/></g>`,
  /** The rows are caught. */
  caught: `${GROUND}<g class="tighten">${rope("M42 74a38 9 0 0 1 76 0")}</g>${row(52, 54)}${row(52, 69)}${row(52, 84)}<g class="tighten">${rope("M118 74a38 9 0 0 1-76 0")}${rope("M45 79C30 88 18 80 6 66")}<circle class="knot" cx="45" cy="79" r="5"/></g><g class="pop"><circle class="badge" cx="80" cy="27" r="14"/><path class="check" pathLength="1" d="M73 27l5 5 9-10"/></g>`,
  /** The rope gave way. */
  broken: `<g class="left">${rope("M6 58C26 46 38 72 60 58")}<path class="fray" d="M60 58l9-7M60 58l11-1M60 58l8 6"/></g><g class="right">${rope("M154 58C134 70 122 44 100 60")}<path class="fray" d="M100 60l-9 7M100 60l-11 1M100 60l-8-6"/></g>`,
  /** Coiled and put down. */
  coil: `${GROUND}<ellipse class="shadow" cx="80" cy="100" rx="42" ry="3"/><g class="drop third">${rope(loop(80, 90, 38, 9))}</g><g class="drop second">${rope(loop(80, 80, 36, 9))}</g><g class="drop first">${rope(loop(80, 70, 34, 9))}${rope("M112 74C124 80 118 92 138 95")}</g>`,
} as const;
