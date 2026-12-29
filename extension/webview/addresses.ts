// What the form of a connection makes of an address. No page here: this is tested alone.

import type { Product } from "../src/messages.ts";

/** The type of database that an address is for: `current` if it can be. */
export function productOf(
  text: string,
  products: readonly Pick<Product, "id" | "address" | "schemes">[],
  current: string,
): string | undefined {
  const [scheme = ""] = text
    .trim()
    .replace(/^jdbc:/, "")
    .toLowerCase()
    .split("://", 1);
  const able = products.filter(
    ({ address, schemes }) => address.type === "server" && schemes.includes(scheme),
  );
  // Some products speak the protocol of another one, whose name is the scheme or starts like it.
  return (
    able.find(({ id }) => id === current) ??
    able.find(({ id }) => scheme.startsWith(id)) ??
    able[0]
  )?.id;
}

/** This computer: nobody else can listen in between. */
export const isLocal = (host: string): boolean =>
  /^(localhost|127(\.\d{1,3}){3}|::1|\[::1\])$/i.test(host.trim());

/** The connection failed on its encryption, as far as the error says. It only offers a button. */
export const lacksTls = (error: string): boolean => /\bTLS\b/i.test(error);
