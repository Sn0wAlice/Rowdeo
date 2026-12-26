// Fails on a link to a page, a heading or an image of the wiki that does not exist, and on a page
// that the sidebar forgets. GitHub shows both without a word.

import { existsSync, readdirSync, readFileSync } from "node:fs";

const folder = new URL("../wiki/", import.meta.url);
const pages = new Map(
  readdirSync(folder)
    .filter((file) => file.endsWith(".md"))
    .map((file) => [file.slice(0, -3), readFileSync(new URL(file, folder), "utf8")]),
);
const withoutCode = (text) => text.replace(/^```.*?^```/gms, "").replace(/`[^`\n]*\]\([^`\n]*`/g, "");
// ponytail: two headings with the same text in a page get the same anchor here, not on GitHub.
const anchors = (text) =>
  [...withoutCode(text).matchAll(/^#+ (.+)$/gm)].map(([, title]) =>
    title
      .toLowerCase()
      .replace(/[^\p{L}\p{N}\s_-]/gu, "")
      .replaceAll(" ", "-"),
  );

const problems = [];
for (const [name, text] of pages) {
  for (const [, link] of withoutCode(text).matchAll(/\]\(([^)\s]+)\)/g)) {
    if (/^https?:/.test(link)) continue;
    if (link.startsWith("images/")) {
      if (!existsSync(new URL(link, folder))) problems.push(`${name}.md: no ${link}`);
      continue;
    }
    const [page, anchor] = link.split("#");
    const target = pages.get(page || name);
    if (target === undefined || (anchor && !anchors(target).includes(anchor))) {
      problems.push(`${name}.md: no ${link}`);
    }
  }
  if (!name.startsWith("_") && !pages.get("_Sidebar")?.includes(`](${name})`)) {
    problems.push(`${name}.md is not in _Sidebar.md`);
  }
}
console.log(problems.join("\n") || `${pages.size} pages, every link leads somewhere`);
process.exitCode = problems.length > 0 ? 1 : 0;
