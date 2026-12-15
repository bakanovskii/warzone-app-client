import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";

const source = await readFile(new URL("../telegram.js", import.meta.url), "utf8");

function launch(version, hash = "#tgWebAppData=signed") {
  const calls = [];
  const handlers = {};
  const app = {
    ready: () => calls.push("ready"),
    expand: () => calls.push("expand"),
    isVersionAtLeast: (v) => version >= Number(v),
    onEvent: (name, fn) => {
      handlers[name] = fn;
    },
    requestFullscreen: () => calls.push("enter"),
    exitFullscreen: () => calls.push("exit"),
    safeAreaInset: { top: 24 },
    contentSafeAreaInset: { top: 32 },
  };
  const window = Object.assign(new EventTarget(), { Telegram: { WebApp: app } });
  vm.runInNewContext(source, { window, location: { hash }, URLSearchParams, Event });
  return { client: window.WarzoneTelegram, app, calls, handlers };
}

test("browser launch leaves the Fullscreen API alone", () => {
  assert.equal(launch(8, "").client, null);
});
test("older Telegram clients can expand without a fullscreen request", () => {
  const { client, calls } = launch(7);
  assert.deepEqual(calls, ["ready", "expand"]);
  assert.equal(client.toggle(), false);
});
test("Mini App follows the host state and falls back on refusal", () => {
  const { client, app, calls, handlers } = launch(8);
  assert.deepEqual(calls, ["ready", "expand", "enter"]);
  assert.equal(client.active, false);
  handlers.fullscreenFailed();
  assert.equal(calls.at(-1), "expand");
  client.toggle();
  app.isFullscreen = true;
  handlers.fullscreenChanged();
  assert.equal(client.active, true);
  assert.equal(client.inset("top"), 56);
  client.toggle();
  assert.equal(calls.at(-1), "exit");
});
