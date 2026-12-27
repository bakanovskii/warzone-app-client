import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";
import { locale } from "./locale.mjs";

const source = await readFile(new URL("../update.js", import.meta.url), "utf8");
const old = "a".repeat(20);
const current = "b".repeat(20);
function page({
  build = old,
  store = new Map(),
  testSite = false,
  search = "",
  published = current,
} = {}) {
  const elements = new Map();
  let focused;
  function get(id) {
    if (!elements.has(id)) {
      const element = Object.assign(new EventTarget(), {
        hidden: true,
        open: false,
        style: {},
        clicks: 0,
        focus() {
          focused = id;
        },
        setAttribute() {},
        querySelectorAll() {
          return [];
        },
        showModal() {
          this.open = true;
        },
        close() {
          this.open = false;
          this.dispatchEvent(new Event("close"));
        },
        click() {
          this.clicks++;
          this.dispatchEvent(new Event("click"));
        },
      });
      elements.set(id, element);
    }
    return elements.get(id);
  }
  let now = 0,
    tick,
    loads = 0,
    probes = 0;
  const window = {};
  vm.runInNewContext(source, {
    WarzoneLocale: locale(),
    window,
    document: {
      querySelector: () => ({ content: build }),
      getElementById: get,
      querySelectorAll: () => [get("demo")],
    },
    location: {
      hostname: testSite ? "127.0.0.1" : "game.example",
      search,
      reload() {
        loads++;
      },
    },
    sessionStorage: {
      getItem: (key) => store.get(key) ?? null,
      setItem: (key, v) => store.set(key, v),
      removeItem: (key) => store.delete(key),
    },
    Date: { now: () => now },
    setInterval(fn) {
      tick = fn;
      return 1;
    },
    clearInterval() {
      tick = null;
    },
    URLSearchParams,
    setTimeout,
    clearTimeout,
    AbortController,
    async fetch(url, options) {
      probes++;
      assert.equal(url, "version.json");
      assert.equal(options.cache, "no-store");
      return Response.json({ build: published });
    },
  });
  const updates = window.WarzoneUpdate;
  updates.start();
  return {
    updates,
    get,
    store,
    dialog: get("client-update"),
    focused: () => focused,
    loads: () => loads,
    probes: () => probes,
    observe(status, id = current, headers = {}) {
      updates.observe(
        new Response(null, { status, headers: { "X-Warzone-Build": id, ...headers } }),
      );
    },
    async advance(ms) {
      now += ms;
      tick?.();
      await new Promise((resolve) => setImmediate(resolve));
    },
  };
}

test("update dialogs open on their title without highlighting an action", () => {
  const picker = page({ testSite: true });
  picker.get("demo").click();
  assert.equal(picker.focused(), "update-picker-title");
  for (const mode of ["required", "soft", "retry"]) {
    const preview = page({ testSite: true, search: `?update=${mode}` });
    assert.equal(preview.focused(), "update-title");
  }
});

test("mandatory update blocks commands, waits for in-flight writes, resumes just once", async () => {
  const p = page();
  let finish;
  const write = p.updates.request(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
    true,
  );
  p.observe(426);
  assert.ok(p.dialog.open);
  p.dialog.close();
  assert.ok(p.dialog.open);
  await assert.rejects(
    p.updates.request(() => assert.fail("new command was sent"), true),
    { status: 426 },
  );
  await p.advance(4000);
  assert.equal(p.get("update-seconds").textContent, "1");
  p.observe(426);
  await p.advance(1000);
  assert.equal(p.probes(), 0);
  finish();
  await write;
  await p.advance(1000);
  assert.equal(p.loads(), 1);
  const resumed = page({ build: current, store: p.store });
  assert.equal(resumed.get("open-pvp").clicks, 1);
  assert.equal(page({ build: current, store: p.store }).get("open-pvp").clicks, 0);
});

test("compatible release allows later, but later cannot waive a mandatory update", async () => {
  const p = page();
  p.observe(204, old);
  assert.equal(p.dialog.open, false);
  p.observe(204);
  assert.ok(p.dialog.open);
  p.get("update-later").click();
  p.observe(200);
  assert.equal(p.dialog.open, false);
  assert.equal(await p.updates.request(async () => 42, true), 42);
  p.observe(426);
  p.get("update-later").click();
  assert.ok(p.dialog.open);
  p.get("update-confirm").click();
  await p.advance(1);
  assert.equal(p.loads(), 1);
});

test("stale worker and incomplete release do not cause repeated reloads", async () => {
  const p = page();
  p.observe(426);
  await p.advance(5100);
  const stale = page({ store: p.store });
  assert.ok(stale.dialog.open);
  assert.equal(stale.get("update-confirm").textContent, "Повторить");
  await stale.advance(20000);
  assert.equal(stale.loads(), 0);
  const incomplete = page({ published: old });
  incomplete.observe(426);
  await incomplete.advance(5100);
  assert.ok(incomplete.updates.blocked);
  assert.equal(incomplete.loads(), 0);
  assert.equal(incomplete.get("update-confirm").textContent, "Повторить");
});

test("preview is gated, never reloads and cannot suppress a real update", async () => {
  const search = "?update=required";
  const prod = page({ search });
  assert.ok(!prod.dialog.open && prod.get("demo").hidden);
  prod.observe(204, old, { "X-Warzone-Test": "1" });
  assert.ok(!prod.get("demo").hidden);
  const preview = page({ testSite: true, search });
  assert.ok(preview.dialog.open && !preview.updates.blocked);
  await preview.advance(5001);
  assert.equal(preview.probes(), 0);
  assert.ok(!preview.dialog.open);
  const soft = page({ testSite: true, search: "?update=soft" });
  soft.observe(426);
  assert.ok(soft.updates.blocked && soft.get("update-later").hidden);
  await soft.advance(5001);
  assert.equal(soft.loads(), 1);
});

test("refresh preserves placement edits only for the same player, battle and revision", async () => {
  const bridge = await readFile(new URL("../bridge.c", import.meta.url), "utf8");
  const body = (name) => {
    const start = bridge.indexOf(`, wz_${name}_raid_draft, `);
    assert.notEqual(start, -1);
    return bridge.slice(bridge.indexOf("{", start), bridge.indexOf("\n});", start) + 2);
  };
  const store = new Map();
  const files = new Map();
  const context = {
    window: { WarzoneOnline: { profile: { baseCode: "baseA" } } },
    Module: {
      warzoneOnline: { revision: 7 },
      FS: { writeFile: (key, value) => files.set(key, value) },
    },
    UTF8ToString: (value) => value,
    sessionStorage: {
      getItem: (key) => store.get(key),
      setItem: (key, v) => store.set(key, v),
      removeItem: (key) => store.delete(key),
    },
  };
  const save = vm.runInNewContext(`(id,edits)=>${body("save")}`, context);
  const restore = vm.runInNewContext(`id=>${body("restore")}`, context);
  const edits = JSON.stringify([{ unit: "one", x: 4, y: 3 }]);
  for (const id of ["campaign-3", "raid"]) {
    save(id, edits);
    const before = page({ store });
    before.observe(426);
    await before.advance(5100);
    page({ build: current, store });
    assert.equal(restore("other"), 0);
    context.window.WarzoneOnline.profile.baseCode = "baseB";
    assert.equal(restore(id), 0);
    context.window.WarzoneOnline.profile.baseCode = "baseA";
    context.Module.warzoneOnline.revision = 8;
    assert.equal(restore(id), 0);
    context.Module.warzoneOnline.revision = 7;
    assert.equal(restore(id), 1);
    assert.equal(files.get("/online/raid-draft.json"), edits);
    save(null, null);
    assert.equal(restore(id), 0);
  }
});
