import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

interface Manifest {
  capabilities: { untrustedWorkspaces: { supported: boolean } };
}

test("the extension is disabled in untrusted workspaces", () => {
  const url = new URL("../package.json", import.meta.url);
  const manifest = JSON.parse(readFileSync(url, "utf8")) as Manifest;
  assert.equal(manifest.capabilities.untrustedWorkspaces.supported, false);
});
