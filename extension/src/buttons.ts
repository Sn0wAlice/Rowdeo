// The buttons of the grids that the user can hide. Nothing here needs an editor.

/** By their name in the setting. */
export const BUTTONS = {
  row: "Row",
  chart: "Chart",
  pivot: "Pivot",
  format: "Format…",
  copyAs: "Copy As…",
  related: "Related Rows…",
  export: "Export…",
  compare: "Compare…",
  goToColumn: "Go to Column…",
  transpose: "Transpose",
} as const;

export type ButtonName = keyof typeof BUTTONS;

export const buttonNames = Object.keys(BUTTONS) as ButtonName[];

/** The setting may hold anything: it is written by hand too. */
export const hiddenIn = (setting: unknown): ButtonName[] =>
  Array.isArray(setting) ? buttonNames.filter((name) => setting.includes(name)) : [];
