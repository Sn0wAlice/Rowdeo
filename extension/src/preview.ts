// Which tab the next click in a tree takes the place of, as the previews of files do in VS Code.
// Nothing here needs an editor.

/** Two clicks this close on the same table are a double click, in milliseconds. */
const DOUBLE_CLICK = 500;

export class Preview {
  #tab: { key: string; close: () => void; kept: () => void } | undefined;
  #clicked = { key: "", at: -Infinity };

  /** The tab of `key` just opened as a preview. The one before it goes away. */
  open(key: string, close: () => void, kept: () => void): void {
    const before = this.#tab;
    this.#tab = { key, close, kept };
    before?.close();
  }

  is(key: string): boolean {
    return this.#tab?.key === key;
  }

  /** The tab stays: `kept` is told, once. */
  keep(key: string): void {
    if (this.#tab?.key === key) {
      const { kept } = this.#tab;
      this.#tab = undefined;
      kept();
    }
  }

  /** The user closed it. */
  closed(key: string): void {
    if (this.#tab?.key === key) {
      this.#tab = undefined;
    }
  }

  /** A click on a table, open or not. The second one of a double click keeps its tab. */
  click(key: string, now: number): void {
    if (this.#clicked.key === key && now - this.#clicked.at < DOUBLE_CLICK) {
      this.keep(key);
    }
    this.#clicked = { key, at: now };
  }
}
