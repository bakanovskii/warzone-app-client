import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";
import { locale } from "./locale.mjs";

const source = await readFile(new URL("../app.js", import.meta.url), "utf8");
const start = source.indexOf("let scriptPromise;");
const end = source.indexOf("async function downloadGameFile", start);
assert.ok(start >= 0 && end > start);

const glue = Buffer.from("matching Emscripten runtime");
const hash = createHash("sha256").update(glue).digest();
const matchingURL = `game.js?v=${hash.toString("hex").slice(0, 20)}`;

function runtime(responses) {
  const requests = [];
  const executed = [];
  const context = vm.createContext({
    WarzoneLocale: locale(),
    btoa,
    gameFileManifest: { "game.js": { sha256: hash.toString("hex") } },
    asset: () => matchingURL,
    document: {
      createElement(tag) {
        assert.equal(tag, "script");
        return { remove() {} };
      },
      head: {
        append(script) {
          requests.push(script);
          const bytes = responses.shift();
          assert.ok(bytes, "unexpected script request");
          const actual = createHash("sha256").update(bytes).digest("base64");
          queueMicrotask(() => {
            if (script.integrity !== `sha256-${actual}`) {
              script.onerror();
              return;
            }
            executed.push(bytes);
            script.onload();
          });
        },
      },
    },
  });
  vm.runInContext(`${source.slice(start, end)}\nglobalThis.load = loadScript;`, context);
  return { load: context.load, requests, executed };
}

test("startup shares one validated runtime load", async () => {
  const client = runtime([glue]);
  const pending = client.load();
  assert.equal(client.load(), pending);
  await pending;
  assert.equal(client.requests[0].src, matchingURL);
  assert.deepEqual(client.executed, [glue]);
});

test("startup retries a stale cached runtime with the same integrity check", async () => {
  const client = runtime(["stale runtime", glue]);
  await client.load();
  assert.equal(client.requests[0].src, matchingURL);
  assert.match(client.requests[1].src, /^game\.js\?wz-runtime-retry=\d+$/);
  assert.equal(client.requests[1].integrity, client.requests[0].integrity);
  assert.deepEqual(client.executed, [glue]);
});

test("persistent mismatches stop startup and allow a new attempt", async () => {
  const client = runtime(["stale runtime", "stale runtime", glue]);
  await assert.rejects(client.load(), /совместимую версию клиента/);
  assert.deepEqual(client.executed, []);
  await client.load();
  assert.deepEqual(client.executed, [glue]);
});
