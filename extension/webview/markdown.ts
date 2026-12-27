// Draws Markdown that marked has read. It may come from anyone: every text goes through
// `textContent`, HTML stays text, and nothing is loaded.

import type { MarkedToken, Token, Tokens } from "marked";
import { linkTo } from "../src/links.ts";
import { linkElement } from "./ui.ts";

const TAGS: Record<string, string> = { strong: "strong", em: "em", del: "s" };

/**
 * `block` makes what stands for the `rowdeo` block at an index. `open` gets the address of a link
 * that the user follows.
 */
export function drawMarkdown(
  tokens: Token[],
  block: (index: number) => Node,
  open: (url: string) => void,
): Node[] {
  const all = (some: Token[] = []): Node[] => some.map(draw);
  const make = (tag: string, ...children: (Node | string)[]): HTMLElement => {
    const made = document.createElement(tag);
    made.append(...children);
    return made;
  };
  const cell = ({ tokens: inside, align, header }: Tokens.TableCell): HTMLElement => {
    const made = make(header ? "th" : "td", ...all(inside));
    made.className = align ?? "";
    return made;
  };

  function draw(token: Token): Node {
    if (token.type === "rowdeo") {
      return block(Number(token["index"]));
    }
    const known = token as MarkedToken;
    switch (known.type) {
      case "space":
      case "def":
        return document.createTextNode("");
      case "heading":
        return make(`h${String(known.depth)}`, ...all(known.tokens));
      case "paragraph":
        return make("p", ...all(known.tokens));
      case "blockquote":
        return make("blockquote", ...all(known.tokens));
      case "hr":
        return make("hr");
      case "br":
        return make("br");
      case "strong":
      case "em":
      case "del":
        return make(TAGS[known.type] ?? "span", ...all(known.tokens));
      case "code":
        return make("pre", make("code", known.text));
      case "codespan":
        return make("code", known.text);
      case "checkbox": {
        const box = make("input") as HTMLInputElement;
        box.type = "checkbox";
        box.checked = known.checked;
        box.disabled = true;
        return box;
      }
      case "list": {
        const made = make(
          known.ordered ? "ol" : "ul",
          ...known.items.map((item) => {
            const line = make("li", ...all(item.tokens));
            line.classList.toggle("task", item.task);
            return line;
          }),
        );
        if (known.ordered && known.start !== "") {
          (made as HTMLOListElement).start = known.start;
        }
        return made;
      }
      case "table": {
        const head = make("thead", make("tr", ...known.header.map(cell)));
        const rows = known.rows.map((row) => make("tr", ...row.map(cell)));
        const box = make("div", make("table", head, make("tbody", ...rows)));
        box.className = "wide";
        return box;
      }
      case "link": {
        const url = linkTo(known.href);
        if (url !== undefined) {
          return linkElement(url, open, ...all(known.tokens));
        }
        const made = make("span", ...all(known.tokens));
        // The address always shows: the text can say anything.
        made.title = known.href;
        return made;
      }
      case "image": {
        const made = make("span", `[Image not shown: ${known.text || known.href}]`);
        made.className = "absent";
        return made;
      }
      case "text":
        return known.tokens
          ? make("span", ...all(known.tokens))
          : document.createTextNode(decode(known.text));
      case "escape":
        return document.createTextNode(known.text);
      default:
        return document.createTextNode(token.raw);
    }
  }
  return all(tokens);
}

/** `&eacute;` and the like. Only such a name is ever read as HTML, in a page of its own. */
const decode = (text: string): string =>
  text.replace(
    /&(#x?[\da-f]{1,6}|[a-z][a-z\d]{1,31});/gi,
    (name) => new DOMParser().parseFromString(name, "text/html").body.textContent,
  );
