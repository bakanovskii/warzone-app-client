import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";

const source = await readFile(new URL("../app.js", import.meta.url), "utf8");
const start = source.indexOf("async function launch() {");
const end = source.indexOf("const welcomeScreen", start);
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
  const pending = client.launch();
  await new Promise(setImmediate);
  assert.deepEqual(client.events, ["profile"]);
  client.resolveProfile('{"revision":0,"state":{}}');
  await pending;
  assert.deepEqual(client.events, ["profile", "presence", "script", "game.wasm", "stop-presence"]);
  assert.deepEqual(client.failures, [client.assetBoundary]);
});

test("a profile timeout leaves game downloads and presence stopped", async () => {
  const client = launcher();
  const pending = client.launch();
  const timeout = Error("profile timeout");
  client.rejectProfile(timeout);
  await pending;
  assert.deepEqual(client.events, ["profile"]);
  assert.deepEqual(client.failures, [timeout]);
});

function playback(storage, discarded = false) {
  const events = {};
  const register = (name, handler) => {
    events[name] = handler;
  };
  const element = { classList: { add() {}, remove() {} } };
  const context = vm.createContext({
    addEventListener: register,
    canvas: { addEventListener: register },
    sessionStorage: storage,
    document: { wasDiscarded: discarded, body: element, querySelector: () => element },
    statusText: element,
    console: { error() {} },
    stage: element,
    running: true,
    fitLoader() {},
  });
  const marker = source.indexOf("const playMarker =");
  assert.ok(marker >= 0);
  vm.runInContext(`${source.slice(marker, start)}\nglobalThis.failGame = fail;`, context);
  return { events, status: element, fail: context.failGame };
}

test("abrupt reload distinguishes discarded pages and lost WebGL from normal navigation", () => {
  const data = new Map();
  const storage = {
    getItem: (key) => data.get(key),
    setItem: (key, value) => data.set(key, value),
    removeItem: (key) => data.delete(key),
  };
  const page = playback(storage);
  assert.equal(page.status.textContent, "");
  page.events["warzone-frame"]();
  assert.match(playback(storage, true).status.textContent, /выгрузил/);
  assert.equal(playback(storage).status.textContent, "");
  page.events["warzone-frame"]();
  page.events.webglcontextlost();
  assert.match(playback(storage).status.textContent, /видеоустройством/);
  page.events.webglcontextrestored();
  assert.match(playback(storage).status.textContent, /прерывания/);
  page.events["warzone-frame"]();
  page.events.pagehide();
  assert.equal(playback(storage).status.textContent, "");
  page.events.pageshow({ persisted: true });
  storage.setItem("warzone.updateResume", "1");
  assert.equal(playback(storage).status.textContent, "");
  data.clear();
  page.events["warzone-frame"]();
  page.fail(Error("OOM"));
  assert.match(page.status.textContent, /Игра остановилась.*OOM/);
  assert.equal(data.size, 0);
});

test("playback diagnostics tolerate disabled storage", () => {
  const page = playback(undefined);
  page.events["warzone-frame"]();
  page.events.pagehide();
  assert.equal(page.status.textContent, "");
});
