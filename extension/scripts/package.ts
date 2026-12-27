// Packages the extension with the binary of this platform, or of the processor that
// `CARGO_BUILD_TARGET` asks for. Arguments go to vsce (`--pre-release`).

import { execFileSync } from "node:child_process";
import { cpSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import "./licenses.ts";

const windows = process.platform === "win32";
// Without this the binary holds the home folder, and so the name, of whoever builds it.
const env = {
  ...process.env,
  // On Windows, the C++ runtime goes in the binary: not every computer has it.
  RUSTFLAGS: `--remap-path-prefix=${homedir()}=~${windows ? " -C target-feature=+crt-static" : ""}`,
  CFLAGS: windows ? "" : `-ffile-prefix-map=${homedir()}=~`,
};
const cargo = ["build", "--release", "--locked", "-p", "rowdeo-sidecar"];
execFileSync("cargo", cargo, { stdio: "inherit", env });

const binary = `rowdeo-sidecar${windows ? ".exe" : ""}`;
rmSync("bin", { recursive: true, force: true });
const triple = process.env.CARGO_BUILD_TARGET;
cpSync(`../target/${triple ? `${triple}/` : ""}release/${binary}`, `bin/${binary}`);
const target = `${process.platform}-${triple?.startsWith("aarch64") ? "arm64" : process.arch}`;
const vsce = ["--yes", "@vscode/vsce@4.1.1", "package", "--no-dependencies", "--target", target];
vsce.push(...process.argv.slice(2));
execFileSync("npx", vsce, { stdio: "inherit", shell: windows });
