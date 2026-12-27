// Asks the DNS of the system which servers a name stands for. The driver judges the answer.

import { Resolver } from "node:dns/promises";

export interface Records {
  servers: [string, number][];
  texts: string[];
}

const ATTEMPTS = { timeout: 3000, tries: 2 };

/** `service`: of the product, as in `_mongodb._tcp`. */
export async function lookUp(
  service: string,
  host: string,
  resolver = new Resolver(ATTEMPTS),
): Promise<Records> {
  const name = host.replace(/\.$/, "");
  const [servers, texts] = await Promise.all([
    ask(resolver.resolveSrv(`${service}.${name}`)),
    ask(resolver.resolveTxt(name)),
  ]);
  return {
    servers: servers.map((server) => [server.name, server.port]),
    // The DNS cuts a long text in pieces.
    texts: texts.map((pieces) => pieces.join("")),
  };
}

/** Nothing when there is no such record. When the DNS failed, options may be missing: an error. */
async function ask<T>(answer: Promise<T[]>): Promise<T[]> {
  try {
    return await answer;
  } catch (error) {
    const code = (error as NodeJS.ErrnoException).code ?? "";
    if (["ENODATA", "ENOTFOUND"].includes(code)) {
      return [];
    }
    throw new Error(`The DNS did not say which servers this address stands for (${code}).`);
  }
}
