// Keeps the last answers of the documents on disk. They hold data of the user's databases: they
// stay in the storage of the extension, never next to the document, where Git would take them.

import { createHash, randomUUID } from "node:crypto";
import { mkdir, readdir, readFile, rename, rm, stat, writeFile } from "node:fs/promises";
import { join } from "node:path";
import type { Kept } from "./rdeo.ts";

/** Changes with the format: files of another version are ignored. */
const VERSION = 1;

/** One file per document. Its name is a hash: it tells nothing about the document. */
export class AnswerCache {
  readonly #folder: string;
  /** Of all the files together, in bytes. */
  readonly #limit: number;

  constructor(folder: string, limit = 50_000_000) {
    this.#folder = folder;
    this.#limit = limit;
  }

  /** Nothing when there is none, or when it cannot be read: the user can always run again. */
  async load(document: string): Promise<Kept[]> {
    try {
      const saved = JSON.parse(await readFile(this.#path(document), "utf8")) as {
        version: number;
        answers: Kept[];
      };
      return saved.version === VERSION ? saved.answers : [];
    } catch {
      return [];
    }
  }

  /** The oldest answers go when a document has too many, then the oldest documents. */
  async save(document: string, answers: Kept[]): Promise<void> {
    if (answers.length === 0) {
      await this.clear(document);
      return;
    }
    const texts: string[] = [];
    let size = 0;
    for (const answer of answers.toSorted((a, b) => b.at - a.at)) {
      const text = JSON.stringify(answer);
      size += Buffer.byteLength(text) + 1;
      if (size > this.#limit / 2) {
        break;
      }
      texts.push(text);
    }
    await mkdir(this.#folder, { recursive: true, mode: 0o700 });
    const path = this.#path(document);
    const draft = `${path}.${randomUUID()}`;
    try {
      const text = `{"version":${String(VERSION)},"answers":[${texts.join(",")}]}`;
      // For this user of the machine only.
      await writeFile(draft, text, { mode: 0o600 });
      await rename(draft, path);
    } catch (error) {
      await rm(draft, { force: true });
      throw error;
    }
    await this.#evict(path);
  }

  async clear(document: string): Promise<void> {
    await rm(this.#path(document), { force: true });
  }

  async clearAll(): Promise<void> {
    await rm(this.#folder, { recursive: true, force: true });
  }

  #path(document: string): string {
    return join(this.#folder, `${createHash("sha256").update(document).digest("hex")}.json`);
  }

  async #evict(kept: string): Promise<void> {
    const files = [];
    for (const name of await readdir(this.#folder)) {
      const path = join(this.#folder, name);
      // Another window may have just removed it.
      const found = await stat(path).catch(() => undefined);
      if (found) {
        files.push({ path, size: found.size, at: path === kept ? Infinity : found.mtimeMs });
      }
    }
    let total = 0;
    for (const { path, size } of files.sort((a, b) => b.at - a.at)) {
      total += size;
      if (total > this.#limit && path !== kept) {
        await rm(path, { force: true });
      }
    }
  }
}
