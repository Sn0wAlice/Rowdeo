// A DNS server of its own, which says what each test wants, and the real sidecar.

import assert from "node:assert/strict";
import { createSocket } from "node:dgram";
import { Resolver } from "node:dns/promises";
import { once } from "node:events";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { lookUp } from "../src/lookup.ts";
import type { Pasted } from "../src/messages.ts";
import { Sidecar } from "../src/sidecar.ts";

type Zone = Record<string, { srv?: [string, number][]; txt?: string[][]; code?: number }>;
const SRV = 33;

const name = (text: string): Buffer =>
  Buffer.concat([
    ...text.split(".").map((label) => Buffer.from([label.length, ...Buffer.from(label)])),
    Buffer.from([0]),
  ]);
const word = (value: number): Buffer => Buffer.from([value >> 8, value & 255]);

/** Answers one question (RFC 1035 and 2782). */
function answer(question: Buffer, zone: Zone): Buffer {
  const labels: string[] = [];
  let at = 12;
  for (let length = question.readUInt8(at); length > 0; length = question.readUInt8(at)) {
    labels.push(question.toString("latin1", at + 1, at + 1 + length));
    at += 1 + length;
  }
  const kind = question.readUInt16BE(at + 1);
  const found = zone[labels.join(".")];
  const records =
    kind === SRV
      ? (found?.srv ?? []).map(([host, port]) =>
          Buffer.concat([word(0), word(0), word(port), name(host)]),
        )
      : (found?.txt ?? []).map((pieces) =>
          Buffer.concat(pieces.map((piece) => Buffer.from([piece.length, ...Buffer.from(piece)]))),
        );
  const code = found ? (found.code ?? 0) : 3;
  return Buffer.concat([
    question.subarray(0, 2),
    Buffer.from([0x85, 0x80 | code, 0, 1]),
    word(records.length),
    word(0),
    word(0),
    question.subarray(12, at + 5),
    ...records.map((data) =>
      Buffer.concat([word(0xc00c), word(kind), word(1), word(0), word(5), word(data.length), data]),
    ),
  ]);
}

async function withZone(zone: Zone, run: (resolver: Resolver) => Promise<void>): Promise<void> {
  const server = createSocket("udp4");
  server.on("message", (question, { port, address }) => {
    server.send(answer(question, zone), port, address);
  });
  server.bind(0, "127.0.0.1");
  await once(server, "listening");
  const resolver = new Resolver({ timeout: 1000, tries: 1 });
  resolver.setServers([`127.0.0.1:${String(server.address().port)}`]);
  try {
    await run(resolver);
  } finally {
    server.close();
  }
}

void test("asks which servers a name stands for", async () => {
  const zone: Zone = {
    "_mongodb._tcp.c0.example.net": {
      srv: [
        ["a.example.net", 27017],
        ["b.example.net", 27018],
      ],
    },
    "c0.example.net": { txt: [["authSource=admin&", "replicaSet=rs"]] },
    "_mongodb._tcp.bare.example.net": { srv: [["a.example.net", 27017]] },
    "_mongodb._tcp.broken.example.net": { srv: [["a.example.net", 27017]] },
    "broken.example.net": { code: 2 },
  };
  await withZone(zone, async (resolver) => {
    const found = await lookUp("_mongodb._tcp", "c0.example.net.", resolver);
    found.servers.sort();
    assert.deepEqual(found, {
      servers: [
        ["a.example.net", 27017],
        ["b.example.net", 27018],
      ],
      texts: ["authSource=admin&replicaSet=rs"],
    });
    const bare = await lookUp("_mongodb._tcp", "bare.example.net", resolver);
    assert.deepEqual(bare.texts, []);
    const nowhere = await lookUp("_mongodb._tcp", "nowhere.example.net", resolver);
    assert.deepEqual(nowhere, { servers: [], texts: [] });
    // The options that the TXT record holds would be missing without a word.
    await assert.rejects(
      lookUp("_mongodb._tcp", "broken.example.net", resolver),
      /DNS did not say/,
    );
  });
});

void test("gives the answer to the driver, which does not trust it", async () => {
  const path = fileURLToPath(new URL("../../target/debug/rowdeo-sidecar", import.meta.url));
  const sidecar = new Sidecar({ path, log: () => undefined, onCrash: () => undefined });
  const text = "mongodb+srv://al:hunter2@c0.example.test/shop?retryWrites=true";
  const read = await sidecar.request<Pasted>("address", { product: "mongodb", text });
  assert.deepEqual([read.host, read.srv, read.password], ["c0.example.test", true, "hunter2"]);
  const connect = async (srv: [string, number][], txt: string[][]): Promise<unknown> => {
    const zone = { "_mongodb._tcp.c0.example.test": { srv }, "c0.example.test": { txt } };
    let connected: Promise<unknown> = Promise.resolve();
    await withZone(zone, async (resolver) => {
      const records = await lookUp("_mongodb._tcp", read.host, resolver);
      const { host, user, password } = read;
      const config = { host, user, password, tls: "verify", cluster: { records } };
      connected = sidecar.request("connect", { product: "mongodb", config });
      await connected.catch(() => undefined);
    });
    return connected;
  };
  try {
    // Nobody answers to these names, but both were tried.
    const near: [string, number][] = [
      ["s1.example.test", 27017],
      ["s2.example.test", 27017],
    ];
    await assert.rejects(connect(near, [["replicaSet=rs"]]), (error: Error) => {
      assert.match(error.message, /No server of this address[^]*s1\.example[^]*s2\.example/);
      return !error.message.includes("hunter2");
    });
    await assert.rejects(connect([...near, ["evil.test", 27017]], []), /not in the domain/);
    await assert.rejects(connect(near, [["tls=false"]]), /TXT record sets something else/);
    await assert.rejects(connect([], []), /The DNS lists no server/);
  } finally {
    await sidecar.stop();
  }
});
