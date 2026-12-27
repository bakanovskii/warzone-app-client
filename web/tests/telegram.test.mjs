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
  const elements = new Map();
  function getElementById(id) {
    if (!elements.has(id)) elements.set(id, new EventTarget());
    return elements.get(id);
  }
  const dialog = getElementById("telegram-dialog");
  const copy = getElementById("telegram-copy");
  const copyButton = getElementById("telegram-copy-button");
  const navigator = {};
  const retry = getElementById("telegram-retry");
  const hint = getElementById("telegram-draft-hint");
  dialog.showModal = () => {
    dialog.open = true;
  };
  retry.focus = () => calls.push("focus");
  copy.focus = () => calls.push("focus-input");
  copy.select = () => calls.push("select");
  vm.runInNewContext(source, {
    window,
    navigator,
    WarzoneLocale: { text: (key) => key },
    document: { getElementById },
    location: { hash },
    URL,
    URLSearchParams,
    Event,
  });
  return {
    client: window.WarzoneTelegram,
    app,
    calls,
    handlers,
    window,
    navigator,
    dialog,
    copy,
    copyButton,
    retry,
    hint,
  };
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

const invite = "https://t.me/demo_bot?text=%2Frequest%20abc-123";
const friends = "https://t.me/demo_bot?start=friends";
test("Mini App passes the exact draft and friends menu to Telegram without opening a tab", () => {
  const { window, app, calls, dialog } = launch(7);
  app.openTelegramLink = (url) => calls.push(url);
  window.open = () => calls.push("unexpected popup");
  assert.ok(window.WarzoneOpenTelegram(invite));
  assert.ok(window.WarzoneOpenTelegram(friends));
  assert.deepEqual(calls, ["ready", "expand", invite, friends]);
  assert.ok(!dialog.open);
});
test("browser handoff leaves the game in place and detaches the new tab", () => {
  const { window, calls, dialog } = launch(8, "");
  const tab = { opener: window, location: { replace: (url) => calls.push([url, tab.opener]) } };
  window.open = (url, target) => {
    calls.push([url, target]);
    return tab;
  };
  assert.equal(window.WarzoneOpenTelegram("https://t.me.example.org/"), false);
  assert.ok(window.WarzoneOpenTelegram(invite));
  assert.deepEqual(calls, [
    ["about:blank", "_blank"],
    [invite, null],
  ]);
  assert.ok(!dialog.open);
});
test("a blocked tab offers a clickable retry and a copyable, unsent command", () => {
  const { window, dialog, retry, copy, hint, calls } = launch(8, "");
  window.open = () => null;
  assert.ok(window.WarzoneOpenTelegram(invite));
  assert.ok(dialog.open);
  assert.equal(retry.href, invite);
  assert.equal(copy.value, "/request abc-123");
  assert.equal(hint.hidden, false);
  assert.equal(calls.at(-1), "focus");
  copy.dispatchEvent(new Event("click"));
  assert.equal(calls.at(-1), "select");
  assert.ok(window.WarzoneOpenTelegram(friends));
  assert.equal(copy.value, friends);
  assert.equal(hint.hidden, true);
  assert.equal(retry.href, friends);
});
test("host and WebView exceptions still expose the draft", () => {
  const { window, app, dialog, copy } = launch(8);
  app.openTelegramLink = window.open = () => {
    throw new Error("unavailable");
  };
  assert.ok(window.WarzoneOpenTelegram(invite));
  assert.ok(dialog.open);
  assert.equal(copy.value, "/request abc-123");
});

test("retrying a dropped draft exposes the command and still opens the Mini App host", () => {
  const { window, app, calls, dialog, copy, retry } = launch(8);
  app.openTelegramLink = (url) => calls.push(url);
  window.WarzoneOpenTelegram(invite);
  assert.ok(!dialog.open);
  window.WarzoneOpenTelegram(invite);
  assert.ok(dialog.open);
  assert.equal(copy.value, "/request abc-123");
  assert.equal(calls.filter((url) => url === invite).length, 1);
  const tap = new Event("click", { cancelable: true });
  retry.dispatchEvent(tap);
  assert.ok(tap.defaultPrevented);
  assert.equal(calls.at(-1), invite);
  dialog.open = false;
  const another = invite.replace("abc-123", "bob");
  window.WarzoneOpenTelegram(another);
  assert.ok(!dialog.open);
  assert.equal(calls.at(-1), another);
});
test("copy requires a tap and only reports success after clipboard access", async () => {
  const { window, navigator, copyButton } = launch(8, "");
  const written = [];
  navigator.clipboard = { writeText: (text) => written.push(text) };
  window.open = () => null;
  window.WarzoneOpenTelegram(invite);
  assert.deepEqual(written, []);
  copyButton.dispatchEvent(new Event("click"));
  assert.equal(copyButton.textContent, "telegram_copy");
  await Promise.resolve();
  assert.deepEqual(written, ["/request abc-123"]);
  assert.equal(copyButton.textContent, "telegram_copied");
  window.WarzoneOpenTelegram(friends);
  assert.equal(copyButton.textContent, "telegram_copy");
});
test("denied clipboard selects the command without reporting a successful copy", async () => {
  const { window, navigator, copyButton, calls } = launch(8, "");
  window.open = () => null;
  window.WarzoneOpenTelegram(invite);
  navigator.clipboard = { writeText: () => Promise.reject(new Error("blocked")) };
  copyButton.dispatchEvent(new Event("click"));
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(calls.slice(-2), ["focus-input", "select"]);
  assert.equal(copyButton.textContent, "telegram_copy_manual");
});
test("failed tab cleanup cannot hide a valid retry link", () => {
  const { window, dialog, retry } = launch(8, "");
  window.open = () => ({
    close() {
      throw new Error("blocked");
    },
  });
  assert.ok(window.WarzoneOpenTelegram(invite));
  assert.ok(dialog.open);
  assert.equal(retry.href, invite);
});
