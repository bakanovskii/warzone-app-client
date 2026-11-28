import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";

const source = await readFile(new URL("../web/app.js", import.meta.url), "utf8");
const start = source.indexOf("async function launch(online = false) {");
const end = source.indexOf('document.querySelector("#open-help").addEventListener', start);
assert.ok(start >= 0 && end > start);

function launcher() {
  const events = [];
  const failures = [];
  let resolveProfile;
  let rejectProfile;
  const profile = new Promise((resolve, reject) => {
    resolveProfile = resolve;
    rejectProfile = reject;
  });
  // Stop before WASM compilation while exercising the actual launch ordering.
  const assetBoundary = Error("asset download boundary");
  const element = { classList: { add() {}, remove() {} } };
  const context = vm.createContext({
    document: { querySelector: () => element, body: element },
    statusText: element,
    downloads: {},
    fitLoader() {},
    preferLandscape() {},
    showProgress() {},
    window: {
      WarzoneAudio: { init() {} },
      WarzoneStorage: { requestPersistence() {} },
      WarzoneOnline: {
        api(path) {
          assert.equal(path, "profile?playing=true");
          events.push("profile");
          return profile;
        },
        trackPresence() {
          events.push("presence");
          return () => events.push("stop-presence");
        },
      },
    },
    navigator: { locks: { request: (_name, _options, run) => run({}) } },
    loadScript() {
      events.push("script");
      return Promise.resolve();
    },
    downloadGameFile(name) {
      events.push(name);
      return Promise.reject(assetBoundary);
    },
    fail: (error) => failures.push(error),
  });
  vm.runInContext(`${source.slice(start, end)}\nglobalThis.startGame = launch;`, context);
  return {
    launch: context.startGame,
    events,
    failures,
    resolveProfile,
    rejectProfile,
    assetBoundary,
  };
}

test("online startup finishes the profile response before starting large game downloads", async () => {
  const client = launcher();
  const pending = client.launch(true);
  await new Promise(setImmediate);
  assert.deepEqual(client.events, ["profile"]);
  client.resolveProfile('{"revision":0,"state":{}}');
  await pending;
  assert.deepEqual(client.events, ["profile", "presence", "script", "game.wasm", "stop-presence"]);
  assert.deepEqual(client.failures, [client.assetBoundary]);
});

test("a profile timeout leaves game downloads and presence stopped", async () => {
  const client = launcher();
  const pending = client.launch(true);
  const timeout = Error("profile timeout");
  client.rejectProfile(timeout);
  await pending;
  assert.deepEqual(client.events, ["profile"]);
  assert.deepEqual(client.failures, [timeout]);
});

test("offline startup proceeds without any online profile or presence request", async () => {
  const client = launcher();
  await client.launch(false);
  assert.deepEqual(client.events, ["script", "game.wasm"]);
  assert.deepEqual(client.failures, [client.assetBoundary]);
});
