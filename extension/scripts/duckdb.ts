// Downloads the DuckDB that its authors compiled for this platform, and checks that it is the one
// we know. Compiling it ourselves takes most of the time of a package.

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { duckdb } from "./licenses.ts";

// The SHA-256 of `duckdb-static-libs-<name>.tar.gz`, from the page of the release on GitHub. A new
// version of DuckDB needs new ones: the build stops until they are here.
const archives: Partial<Record<string, [name: string, sha256: string]>> = {
  "darwin-arm64": ["osx-arm64", "adaada35202db67d010b06277320aa700f1313d9997b549a948349c9fd749a41"],
  "darwin-x64": ["osx-amd64", "c4458122a44182f8e790d2b1e731139d7f8437ce0b14fe5a0e461612979db76b"],
  "linux-arm64": [
    "linux-arm64",
    "3d581ff935f1836363cc459e640737cdc1892ab3ed69e74853e93f01d9d071f0",
  ],
  "linux-x64": ["linux-amd64", "2d5655fd5948dfb0cd16df5fc8f7cdf0b37948374cf0629af995cf4a5e3a4c82"],
  "win32-arm64": [
    "windows-arm64",
    "e4804c699d6d1d693e0e42c6af4cd0ec7ab9617bc05609acde3aa3ebf252c652",
  ],
  "win32-x64": [
    "windows-amd64",
    "5dc279579e87ae657bc7b5e2988742a6fd6ca3cd1c326990c05bb0a0f9939bf0",
  ],
};

/** The folder of the libraries, for `DUCKDB_LIB_DIR`. */
export async function downloadDuckdb(target: string): Promise<string> {
  const archive = archives[target];
  if (!archive) throw new Error(`DuckDB is not compiled for ${target}`);
  const [name, sha256] = archive;
  // The crate 1.20001.0 is DuckDB 2.0.1.
  const number = Number(duckdb.split(".")[1]);
  const version = [Math.floor(number / 10000), Math.floor(number / 100) % 100, number % 100];
  const folder = resolve("../target/duckdb-static", `${name}-${sha256.slice(0, 16)}`);
  // The cache of GitHub keeps the folder, but not its files.
  if (existsSync(join(folder, "duckdb.h"))) return folder;

  const url = `https://github.com/duckdb/duckdb/releases/download/v${version.join(".")}/duckdb-static-libs-${name}.tar.gz`;
  console.log(`Downloading ${url}`);
  const response = await fetch(url);
  if (!response.ok) throw new Error(`${url} answered ${String(response.status)}`);
  const content = Buffer.from(await response.arrayBuffer());
  const found = createHash("sha256").update(content).digest("hex");
  if (found !== sha256) throw new Error(`${url} is not the file we know: its SHA-256 is ${found}`);

  // Only what was checked is unpacked, and a folder that has its files has all of them.
  rmSync(folder, { recursive: true, force: true });
  rmSync(`${folder}.part`, { recursive: true, force: true });
  mkdirSync(`${folder}.part`, { recursive: true });
  writeFileSync(join(`${folder}.part`, "archive.tar.gz"), content);
  execFileSync("tar", ["-xzf", "archive.tar.gz"], { cwd: `${folder}.part`, stdio: "inherit" });
  rmSync(join(`${folder}.part`, "archive.tar.gz"));
  renameSync(`${folder}.part`, folder);
  return folder;
}
