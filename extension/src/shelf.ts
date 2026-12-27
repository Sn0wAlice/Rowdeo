// A folder of small files, in the storage of the extension on this machine: neither in the project
// nor in what VS Code synchronizes. One file for each thing kept, so two windows never write in the
// same one, and what one removes cannot come back with what the other saves. Nothing here needs an
// editor.

import { randomUUID } from "node:crypto";
import { mkdir, readdir, readFile, rename, rm, stat, writeFile } from "node:fs/promises";
import { join } from "node:path";

/** Changes with the format: files of another version are ignored. */
const VERSION = 1;
const ID = /^[\w-]+$/;

export type Kept<T> = T & { id: string };

export class Shelf<T extends object> {
  readonly folder: string;

  constructor(folder: string) {
    this.folder = folder;
  }

  /** Names of the files, sorted. */
  async ids(): Promise<string[]> {
    const files = await readdir(this.folder).catch(() => []);
    return files
      .filter((file) => file.endsWith(".json"))
      .map((file) => file.slice(0, -".json".length))
      .sort();
  }

  /** Those that cannot be read are left out: another window may have just removed one. */
  async list(): Promise<Kept<T>[]> {
    const read = async (id: string): Promise<Kept<T>[]> => {
      try {
        const file = JSON.parse(await readFile(this.#path(id), "utf8")) as {
          version: number;
          value: T;
        };
        return file.version === VERSION ? [{ ...file.value, id }] : [];
      } catch {
        return [];
      }
    };
    return (await Promise.all((await this.ids()).map(read))).flat();
  }

  async save(value: T, id: string = randomUUID()): Promise<void> {
    await mkdir(this.folder, { recursive: true, mode: 0o700 });
    const path = this.#path(id);
    const draft = `${path}.${randomUUID()}`;
    try {
      // For this user of the machine only, where the system knows how.
      await writeFile(draft, JSON.stringify({ version: VERSION, value }), { mode: 0o600 });
      await rename(draft, path);
    } catch (error) {
      await rm(draft, { force: true });
      throw error;
    }
  }

  async remove(id: string): Promise<void> {
    await rm(this.#path(id), { force: true });
  }

  /** Also what a window that was killed left half written. */
  async clear(): Promise<void> {
    const files = await readdir(this.folder).catch(() => []);
    await Promise.all(files.map((file) => rm(join(this.folder, file), { force: true })));
  }

  async size(id: string): Promise<number> {
    return (await stat(this.#path(id)).catch(() => undefined))?.size ?? 0;
  }

  #path(id: string): string {
    if (!ID.test(id)) {
      throw new Error("This is not in the storage of Rowdeo");
    }
    return join(this.folder, `${id}.json`);
  }
}
