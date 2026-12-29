import assert from "node:assert/strict";
import { test } from "node:test";
import { isLocal, lacksTls, productOf } from "../webview/addresses.ts";

const server = { type: "server", port: 1, tlsPort: 1, user: false } as const;
const products = [
  { id: "timescaledb", address: server, schemes: ["postgres", "postgresql"] },
  { id: "postgres", address: server, schemes: ["postgres", "postgresql"] },
  { id: "mysql", address: server, schemes: ["mysql", "mariadb"] },
  { id: "mariadb", address: server, schemes: ["mysql", "mariadb"] },
  { id: "sqlite", address: { type: "file" } as const, schemes: ["libsql"] },
  { id: "libsql", address: server, schemes: ["libsql"] },
];

test("an address chooses its type of database, unless the chosen one can be", () => {
  const of = (text: string, current = "mysql"): string | undefined =>
    productOf(text, products, current);
  assert.equal(of("postgresql://h/d"), "postgres");
  assert.equal(of("postgres://h/d", "timescaledb"), "timescaledb");
  assert.equal(of(" jdbc:mariadb://h/d", "postgres"), "mariadb");
  assert.equal(of("libsql://h"), "libsql");
  assert.equal(of("ftp://h"), undefined);
});

test("only this computer can do without encryption", () => {
  for (const host of ["localhost", "127.0.0.1", "::1", "LOCALHOST"]) {
    assert.ok(isLocal(host), host);
  }
  for (const host of ["localhost.example.com", "127.0.0.1.example.com", "10.0.0.1", ""]) {
    assert.ok(!isLocal(host), host);
  }
  assert.ok(lacksTls("error performing TLS handshake: server does not support TLS"));
  assert.ok(!lacksTls("password authentication failed"));
});
