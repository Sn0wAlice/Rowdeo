// Where the migrations of a project are, from the names of its files.

import type { MigrationHistory } from "./messages.ts";

type Tool = MigrationHistory["tool"];

/** The usual names, for `findFiles`. Each tool can have others in its settings. */
export const PATTERNS: Record<Tool, string> = {
  flyway: "**/{V,R,B}*__*.sql",
  prisma: "**/migrations/*/migration.sql",
  rails: "**/db/{migrate,*_migrate}/**/*.rb",
};

/** Copies made by builds and packages, not the project itself. */
export const NOT_THERE = "**/{node_modules,.git,target,build,dist,out,bin,vendor}/**";

/** `path` has slashes, and `folder` is what the user would name. */
function folderOf(tool: Tool, path: string): string {
  const parent = path.slice(0, path.lastIndexOf("/"));
  switch (tool) {
    case "flyway":
      return /^.*?\/db\/migration(?=\/)/.exec(path)?.[0] ?? parent;
    case "prisma":
      return parent.slice(0, parent.lastIndexOf("/"));
    case "rails":
      return /^.*\/db\/(?:\w+_)?migrate(?=\/)/.exec(path)?.[0] ?? parent;
  }
}

/** Those that hold these files, without the ones that are in another. */
export function foldersOf(tool: Tool, paths: string[]): string[] {
  const folders = [...new Set(paths.map((path) => folderOf(tool, path)))].sort();
  return folders.filter((folder) => !folders.some((other) => folder.startsWith(`${other}/`)));
}
