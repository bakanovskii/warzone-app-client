import assert from "node:assert/strict";
import { createHash, webcrypto } from "node:crypto";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";
import { locale } from "./locale.mjs";

const source = await readFile(new URL("../assets.js", import.meta.url), "utf8");
const origin = "https://game.test/";
const hash = (data) => createHash("sha256").update(data).digest("hex");
const data = new TextEncoder().encode("0123456789abcdef");
function manifest(bytes = data) {
  return {
    size: bytes.length,
    sha256: hash(bytes),
    chunk_size: 4,
    chunks: Array.from({ length: Math.ceil(bytes.length / 4) }, (_, i) =>
      hash(bytes.subarray(i * 4, i * 4 + 4)),
    ),
  };
}
class Storage {
  stores = new Map();
  fail = false;
  async open(name) {
    if (this.fail) throw Error("storage unavailable");
    if (!this.stores.has(name)) this.stores.set(name, new Map());
    const store = this.stores.get(name);
    const key = (url) => new URL(url, origin).href;
    return {
      match: async (url) => store.get(key(url))?.clone(),
      put: async (url, response) => {
        store.set(key(url), new Response(await response.arrayBuffer()));
      },
      delete: async (url) => store.delete(key(url)),
    };
  }
}
function factory(storage, fetcher, options = {}) {
  const context = {
    WarzoneLocale: locale(),
    URL,
    Response,
    ReadableStream,
    TextEncoder,
    TextDecoder,
    Uint8Array,
    DataView,
    AbortController,
    setTimeout,
    clearTimeout,
    console,
    location: new URL(origin),
  };
  vm.runInNewContext(source, context);
  return context.WarzoneAssets.create({
    storage,
    fetcher,
    crypto: webcrypto,
    files: { "game.data": manifest() },
    urlFor: (name) => `${origin}${name}?v=${hash(data).slice(0, 20)}`,
    attempts: 1,
    delay: async () => {},
    warn() {},
    ...options,
  });
}
function partial(options, body = data) {
  const [, a, b] = options.headers.Range.match(/bytes=(\d+)-(\d+)/);
  return new Response(body.subarray(+a, +b + 1), {
    status: 206,
    headers: { "Content-Range": `bytes ${a}-${b}/${body.length}` },
  });
}
async function bundle(entries) {
  const header = new TextEncoder().encode(
    JSON.stringify(
      entries.map(([name, bytes]) => ({ name, size: bytes.length, sha256: hash(bytes) })),
    ),
  );
  const prefix = new Uint8Array(12);
  prefix.set(new TextEncoder().encode("WZCACHE1"));
  new DataView(prefix.buffer).setUint32(8, header.length);
  return new Blob([prefix, header, ...entries.map(([, bytes]) => bytes)]);
}

test("a fresh loader resumes only missing verified chunks after an interrupted response", async () => {
  const storage = new Storage();
  const requests = [];
  let broken = true;
  const fetcher = async (_url, options) => {
    requests.push(options.headers.Range);
    if (broken && requests.length === 2) throw Error("connection reset");
    return partial(options);
  };
  await assert.rejects(factory(storage, fetcher).download("game.data"), /connection reset/);
  broken = false;
  const result = await factory(storage, fetcher).download("game.data");
  assert.deepEqual(result, data);
  assert.deepEqual(requests, ["bytes=0-3", "bytes=4-7", "bytes=4-7", "bytes=8-11", "bytes=12-15"]);
  const cached = factory(storage, () => {
    throw Error("must be offline");
  });
  assert.deepEqual(await cached.download("game.data"), data);
});

test("retry, idle timeout and cancellation keep completed chunks", async () => {
  let requests = 0;
  const storage = new Storage();
  const client = factory(
    storage,
    async (_url, options) => {
      if (requests++ === 0) throw Error("temporary failure");
      return partial(options);
    },
    { attempts: 2 },
  );
  assert.deepEqual(await client.download("game.data"), data);
  const controller = new AbortController();
  const cancelledStorage = new Storage();
  await assert.rejects(
    factory(cancelledStorage, async (_url, options) => partial(options)).download("game.data", {
      signal: controller.signal,
      progress: ({ loaded }) => {
        if (loaded === 4) controller.abort();
      },
    }),
  );
  const ranges = [];
  assert.deepEqual(
    await factory(cancelledStorage, async (_url, options) => {
      ranges.push(options.headers.Range);
      return partial(options);
    }).download("game.data"),
    data,
  );
  assert.equal(
    ranges[0],
    "bytes=0-3",
    "An abort before validation cannot persist an unverified chunk",
  );
  const stalled = factory(
    new Storage(),
    (_url, { signal }) =>
      new Promise((_, reject) => {
        signal.addEventListener("abort", () => reject(Error("idle timeout")));
      }),
    { idleMs: 10 },
  );
  await assert.rejects(stalled.download("game.data"), /idle timeout/);
});

test("a server ignoring Range is consumed once and cached safely", async () => {
  let requests = 0;
  const storage = new Storage();
  const client = factory(storage, async () => {
    requests++;
    return new Response(data);
  });
  assert.deepEqual(await client.download("game.data"), data);
  assert.equal(requests, 1);
  assert.deepEqual(await client.download("game.data"), data);
  assert.equal(requests, 1);
});

test("invalid ranges, truncated bodies and corrupt bytes never become a full cached file", async () => {
  for (const failure of [
    () =>
      new Response(data.subarray(0, 4), {
        status: 206,
        headers: { "Content-Range": "bytes 1-4/16" },
      }),
    () =>
      new Response(data.subarray(0, 3), {
        status: 206,
        headers: { "Content-Range": "bytes 0-3/16" },
      }),
    () =>
      new Response(new Uint8Array(4), {
        status: 206,
        headers: { "Content-Range": "bytes 0-3/16" },
      }),
  ]) {
    const storage = new Storage();
    await assert.rejects(factory(storage, failure).download("game.data"));
    const full = await storage.open("wz-assets-v1");
    assert.equal(await full.match(`${origin}game.data?v=${hash(data).slice(0, 20)}`), undefined);
  }
});

test("a corrupt full cache is repaired and storage failure does not prevent play", async () => {
  const storage = new Storage();
  const full = await storage.open("wz-assets-v1");
  await full.put(`${origin}game.data?v=${hash(data).slice(0, 20)}`, new Response("wrong cache"));
  assert.deepEqual(
    await factory(storage, async (_url, options) => partial(options)).download("game.data"),
    data,
  );
  const unavailable = new Storage();
  unavailable.fail = true;
  const client = factory(unavailable, async (_url, options) => partial(options));
  assert.deepEqual(await client.download("game.data"), data);
  await assert.rejects(client.download("game.data", { bytes: false }), /место/);
});

test("unavailable partial storage does not hide an already cached full file", async () => {
  const storage = new Storage();
  const key = `${origin}game.data?v=${hash(data).slice(0, 20)}`;
  await (await storage.open("wz-assets-v1")).put(key, new Response(data));
  const limited = {
    open(name) {
      if (name === "wz-downloads-v1") throw Error("quota");
      return storage.open(name);
    },
  };
  assert.deepEqual(
    await factory(limited, () => {
      throw Error("offline");
    }).download("game.data"),
    data,
  );
});

test("imported cache works offline, and old clients do not discard matching resource packages", async () => {
  const storage = new Storage();
  const client = factory(
    storage,
    () => {
      throw Error("network must not be used");
    },
    {
      files: { "game.data": manifest(), "game.wasm": manifest(new Uint8Array([9, 8, 7, 6])) },
    },
  );
  const imported = await client.importFile(
    await bundle([
      ["game.data", data],
      ["game.wasm", new Uint8Array([1, 2, 3, 4])],
    ]),
  );
  assert.equal(imported.imported, 1);
  assert.equal(imported.skipped, 1);
  assert.deepEqual(await client.download("game.data"), data);
});

test("malformed, truncated, duplicate and corrupt imports cannot replace a valid cached file", async () => {
  const storage = new Storage();
  const client = factory(storage, async (_url, options) => partial(options));
  await client.download("game.data");
  const good = await bundle([["game.data", data]]);
  const bytes = new Uint8Array(await good.arrayBuffer());
  bytes[bytes.length - 1] ^= 1;
  for (const file of [
    new Blob(["not a cache"]),
    good.slice(0, good.size - 1),
    await bundle([
      ["game.data", data],
      ["game.data", data],
    ]),
    new Blob([bytes]),
  ]) {
    await assert.rejects(client.importFile(file));
    assert.deepEqual(await client.download("game.data"), data);
  }
});
