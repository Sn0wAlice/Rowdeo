import assert from "node:assert/strict";
import { test } from "node:test";
import { linkTo } from "../src/links.ts";

test("keeps every escape of an address", () => {
  for (const url of [
    "https://example.com/?next=a%26b%3D1&x=2",
    "https://example.com/s?sig=ab%2Bcd%3D",
    "https://example.com/a%2Fb#c%23d",
    "https://example.com/%25/%C3%A9",
    "mailto:a@example.com?subject=A%26B",
  ]) {
    assert.equal(linkTo(url), url);
  }
});

test("shows where an address really leads", () => {
  assert.equal(linkTo("HTTPS://Example.com"), "https://example.com/");
  assert.equal(linkTo("https://b\u0430nk.example/"), "https://xn--bnk-6cd.example/");
});

test("leads to pages and mails only", () => {
  for (const text of [
    "javascript:alert(1)",
    " javascript:alert(1)",
    "java\nscript:alert(1)",
    "command:workbench.action.quit",
    "vscode://file/x",
    "file:///etc/passwd",
    "data:text/html,x",
    "https://",
    "/page",
    "#part",
    "",
  ]) {
    assert.equal(linkTo(text), undefined, text);
  }
});
