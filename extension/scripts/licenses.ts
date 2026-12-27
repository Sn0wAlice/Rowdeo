// Writes the licences of the Rust libraries of the sidecar, for this platform, in
// `licenses/rust.txt`. Those of DuckDB are in `licenses/duckdb.txt`: its crate leaves them out.

import { execFileSync } from "node:child_process";
import { globSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

interface Metadata {
  packages: {
    id: string;
    name: string;
    version: string;
    source: string | null;
    license: string | null;
    authors: string[];
    repository: string | null;
    manifest_path: string;
  }[];
  resolve: {
    nodes: { id: string; deps: { pkg: string; dep_kinds: { kind: string | null }[] }[] }[];
  };
}

const run = (command: string, args: string[]) =>
  execFileSync(command, args, { encoding: "utf8", maxBuffer: 1 << 28 });

function known<T>(value: T | null | undefined): T {
  if (value == null) throw new Error("cargo did not answer as expected");
  return value;
}

const platform =
  process.env.CARGO_BUILD_TARGET ?? known(/^host: (.+)$/m.exec(run("rustc", ["-vV"]))?.[1]);
const metadata = JSON.parse(
  run("cargo", ["metadata", "--format-version=1", "--locked", `--filter-platform=${platform}`]),
) as Metadata;
const packages = new Map(metadata.packages.map((each) => [each.id, each]));
const nodes = new Map(metadata.resolve.nodes.map((each) => [each.id, each]));

// What ends up in the binary: neither the tools of the build nor those of the tests.
const linked = new Set([
  known(metadata.packages.find((each) => each.name === "rowdeo-sidecar")).id,
]);
for (const id of linked) {
  for (const { pkg, dep_kinds } of known(nodes.get(id)).deps) {
    if (dep_kinds.some(({ kind }) => kind === null)) linked.add(pkg);
  }
}

// Many libraries share the same text: it is written once, under all their names.
const texts = new Map<string, string[]>();
const add = (text: string, name: string) => texts.set(text, [...(texts.get(text) ?? []), name]);
const libraries = [...linked].map((id) => known(packages.get(id))).filter((each) => each.source);
for (const { name, version, license, authors, repository, manifest_path } of libraries) {
  const folder = dirname(manifest_path);
  const find = (pattern: string) =>
    globSync(pattern, { cwd: folder })
      .filter((file) => !/\.(rs|c|h|py|toml)$/.test(file) && statSync(join(folder, file)).isFile())
      .sort();
  // COPYING only when it is alone: next to a licence, it is the GPL of the tools of zstd, lz4 and
  // xz, which are not in the binary.
  let files = find("**/{LICEN[CS]E,licen[cs]e,NOTICE,UNLICENSE,COPYRIGHT}*");
  if (files.length === 0) files = find("COPYING*");
  const label = `${name} ${version} (${license ?? "see below"})`;
  for (const file of files) {
    add(readFileSync(join(folder, file), "utf8").replaceAll("\r\n", "\n").trim(), label);
  }
  if (files.length === 0) {
    const by = authors.map((author) => author.replace(/ <.*/, "")).join(", ") || name;
    add(`No licence file in the library. By ${by}: ${repository ?? "no address"}`, label);
  }
}

/** The version of the crate that holds DuckDB. */
export const duckdb = known(libraries.find((each) => each.name === "libduckdb-sys")).version;
if (!readFileSync("licenses/duckdb.txt", "utf8").includes(`for libduckdb-sys ${duckdb}\n`)) {
  throw new Error(`licenses/duckdb.txt is not the one of libduckdb-sys ${duckdb}`);
}

const line = "=".repeat(80);
const sections = [...texts].map(([text, names]) => `${line}\n${names.join("\n")}\n\n${text}\n`);
writeFileSync("licenses/rust.txt", sections.join("\n"));
console.log(`Licences of ${String(libraries.length)} Rust libraries`);
