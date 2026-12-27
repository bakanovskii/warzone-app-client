import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";
import { locale } from "./locale.mjs";

const source = await readFile(new URL("../app.js", import.meta.url), "utf8");
const html = await readFile(new URL("../index.html", import.meta.url), "utf8");
const start = source.indexOf("function updateSwitch(");
const end = source.indexOf("const profileSwitches =", start);
assert.ok(start >= 0 && end > start);

test("map settings switch tabs by pointer and keyboard without replacing controls", () => {
  const panels = new Map();
  const tabs = [];
  let focused;
  for (const id of ["screen", "map", "battle", "sound"]) {
    const markup = html.split(`id="tab-${id}"`)[1].split("</button>")[0];
    const panel = markup.match(/aria-controls="([^"]+)"/)[1];
    const attrs = { "aria-controls": panel };
    const section = html.split(`id="${panel}"`)[1].split(">")[0];
    assert.ok(section.includes(`aria-labelledby="tab-${id}"`));
    assert.equal(section.includes("hidden"), id !== "screen");
    assert.ok(markup.includes(`aria-selected="${id === "screen"}"`));
    panels.set(panel, { hidden: id !== "screen" });
    tabs.push(
      Object.assign(new EventTarget(), {
        getAttribute: (name) => attrs[name],
        setAttribute: (name, value) => {
          attrs[name] = value;
        },
        focus() {
          focused = this;
        },
      }),
    );
  }
  let keydown;
  const tabList = {
    querySelectorAll: () => tabs,
    addEventListener(type, cb) {
      assert.equal(type, "keydown");
      keydown = cb;
    },
  };
  const actions = { querySelector: () => tabList, scrollTop: 80 };
  const script = source.slice(
    source.indexOf("const tabList ="),
    source.indexOf("function updateSlider("),
  );
  vm.runInNewContext(script, { actions, document: { getElementById: (id) => panels.get(id) } });
  const check = (index) => {
    assert.equal(focused, tabs[index]);
    assert.equal(actions.scrollTop, 0);
    tabs.forEach((tab, i) => {
      assert.equal(tab.tabIndex, i === index ? 0 : -1);
      assert.equal(tab.getAttribute("aria-selected"), String(i === index));
      assert.equal(panels.get(tab.getAttribute("aria-controls")).hidden, i !== index);
    });
  };
  tabs[1].dispatchEvent(new Event("click"));
  check(1);
  for (const [key, index] of [
    ["End", 3],
    ["ArrowRight", 0],
    ["ArrowLeft", 3],
    ["Home", 0],
  ]) {
    let handled = false;
    keydown({
      key,
      target: focused,
      preventDefault() {
        handled = true;
      },
    });
    assert.ok(handled);
    check(index);
  }
});

const winterEnd = Date.parse("2027-02-28T21:00:00Z");
function toolbar(localStorage, now = Date.parse("2026-12-26T12:00:00Z")) {
  const buttons = {};
  const window = new EventTarget();
  const game = {};
  const document = {
    documentElement: {},
    querySelectorAll(selector) {
      return selector === "[data-i18n]" ? Object.values(buttons).map((button) => button.title) : [];
    },
    getElementById(id) {
      const markup = html.split(`id="${id}"`)[1].split("</button>")[0];
      const checked = markup.match(/aria-checked="(\w+)"/)[1];
      const [, i18n] = markup.match(/\{\{(\w+)\}\}/);
      const title = { dataset: { i18n }, textContent: WarzoneLocale.text(i18n) };
      const label = {};
      const button = Object.assign(new EventTarget(), {
        title,
        label,
        attrs: { "aria-checked": checked },
        getAttribute(name) {
          return this.attrs[name];
        },
        setAttribute(name, value) {
          this.attrs[name] = value;
        },
        querySelector(selector) {
          assert.equal(selector, '[aria-hidden="true"]');
          return label;
        },
      });
      buttons[id] = button;
      return button;
    },
  };
  const WarzoneLocale = locale(document);
  vm.runInNewContext(source.slice(start, end), {
    WarzoneLocale,
    __WINTER_END_MS__: winterEnd,
    localStorage,
    window,
    document,
    game,
    Date: { parse: Date.parse, now: () => now },
  });
  return { button: buttons["new-interface"], buttons, window, game };
}

test("snow starts on outside test sites and stays local to the browser", () => {
  const values = new Map();
  const storage = { getItem: values.get.bind(values), setItem: values.set.bind(values) };
  const page = toolbar(storage);
  assert.match(html, /id="winter-base" role="switch" aria-checked="true">/);
  assert.equal(page.buttons["winter-base"].title.textContent, "Снежная карта");
  assert.equal(page.window.WarzoneWinter(), true);
  page.buttons["winter-base"].dispatchEvent(new Event("click"));
  assert.equal(toolbar(storage).window.WarzoneWinter(), false);
  assert.equal(page.window.WarzoneIdleMarkers, true);
});

test("snow turns off at Moscow midnight on March 1 even in a running game", () => {
  const end = winterEnd;
  const values = new Map([["warzone-winter-base", "1"]]);
  const storage = { getItem: values.get.bind(values), setItem: values.set.bind(values) };
  const page = toolbar(storage, end + 1000);
  const button = page.buttons["winter-base"];
  assert.equal(page.window.WarzoneWinter(), false);
  page.game.warzoneOnline = { clockOffset: -1001 };
  assert.equal(page.window.WarzoneWinter(), true);
  assert.equal(button.attrs["aria-checked"], "true");
  page.game.warzoneOnline.clockOffset++;
  assert.equal(page.window.WarzoneWinter(), false);
  assert.equal(button.attrs["aria-checked"], "false");
  assert.equal(button.label.textContent, "Выкл.");
  assert.equal(toolbar(storage, end).window.WarzoneWinter(), false);
  button.dispatchEvent(new Event("click"));
  assert.equal(toolbar(storage, end + 1).window.WarzoneWinter(), true);
  assert.equal(toolbar(undefined, end).window.WarzoneWinter(), false);
});

test("idle markers default on and have a separate persistent switch", () => {
  const values = new Map();
  const storage = { getItem: values.get.bind(values), setItem: values.set.bind(values) };
  const page = toolbar(storage);
  assert.equal(page.window.WarzoneIdleMarkers, true);
  page.buttons["idle-markers"].dispatchEvent(new Event("click"));
  assert.equal(toolbar(storage).window.WarzoneIdleMarkers, false);
  assert.equal(toolbar(storage).window.WarzoneNewInterface, true);
});

test("the death camera defaults on and remembers its own preference in both languages", () => {
  const storage = new Map([["warzone-new-interface", "0"]]);
  const local = { getItem: storage.get.bind(storage), setItem: storage.set.bind(storage) };
  const { buttons, window, game } = toolbar(local);
  const camera = buttons["death-camera"];
  assert.equal(window.WarzoneNewInterface, false);
  assert.equal(window.WarzoneDeathCamera, true);
  assert.equal(camera.title.textContent, "Камера при гибели бойца");
  assert.equal(camera.getAttribute("aria-checked"), "true");
  camera.dispatchEvent(new Event("click"));
  assert.equal(camera.label.textContent, "Выкл.");
  assert.equal(camera.getAttribute("aria-checked"), "false");
  assert.equal(storage.get("warzone-death-camera"), "0");
  assert.equal(toolbar(local).window.WarzoneDeathCamera, false);
  game.warzoneEnglish = true;
  window.dispatchEvent(new Event("warzone-preferences"));
  assert.equal(camera.title.textContent, "Pan to fallen troops");
  assert.equal(camera.label.textContent, "Off");
  camera.dispatchEvent(new Event("click"));
  assert.equal(camera.label.textContent, "On");
  assert.equal(storage.get("warzone-new-interface"), "0");
  assert.equal(toolbar(local).window.WarzoneDeathCamera, true);
});

test("selection circles start on and remember the local choice independently", () => {
  const storage = new Map();
  const local = { getItem: storage.get.bind(storage), setItem: storage.set.bind(storage) };
  const page = toolbar(local);
  assert.equal(page.window.WarzoneNewInterface, true);
  assert.equal(page.window.WarzoneShowWoundedHealth, false);
  assert.equal(page.window.WarzonePvpDeselectUnit, false);
  assert.equal(storage.size, 0);
  page.button.dispatchEvent(new Event("click"));
  assert.equal(page.window.WarzoneNewInterface, false);
  assert.equal(page.button.getAttribute("aria-checked"), "false");
  assert.deepEqual([...storage], [["warzone-new-interface", "0"]]);
  const reloaded = toolbar(local);
  assert.equal(reloaded.window.WarzoneNewInterface, false);
  reloaded.button.dispatchEvent(new Event("click"));
  assert.equal(toolbar(local).window.WarzoneNewInterface, true);
});

test("switch can change language and work without storage", () => {
  const { button, window, game } = toolbar(undefined);
  assert.equal(window.WarzoneNewInterface, true);
  assert.equal(button.title.textContent, "Новый интерфейс боя");
  game.warzoneEnglish = true;
  window.dispatchEvent(new Event("warzone-preferences"));
  assert.equal(button.title.textContent, "New battle interface");
  assert.equal(button.label.textContent, "On");
  button.dispatchEvent(new Event("click"));
  assert.equal(button.label.textContent, "Off");
  game.warzoneEnglish = false;
  window.dispatchEvent(new Event("warzone-preferences"));
  assert.equal(button.title.textContent, "Новый интерфейс боя");
  assert.equal(button.label.textContent, "Выкл.");
  assert.equal(window.WarzoneNewInterface, false);
});

test("the top panel follows the screen by default, saves its scale and resets independently", () => {
  const values = new Map([["warzone-map-timer-size", "80"]]);
  const storage = {
    getItem: values.get.bind(values),
    setItem: values.set.bind(values),
    removeItem: values.delete.bind(values),
  };
  const page = (localStorage) => {
    const input = Object.assign(new EventTarget(), {
      min: "75",
      max: "130",
      value: "100",
      style: {
        setProperty(name, value) {
          this[name] = value;
        },
      },
      setAttribute() {},
      focus() {},
    });
    Object.defineProperty(input, "valueAsNumber", { get: () => Number(input.value) });
    const auto = new EventTarget();
    const out = {};
    const window = {};
    const document = {
      getElementById(id) {
        return { "top-panel-size": input, "top-panel-value": out, "top-panel-auto": auto }[id];
      },
    };
    const slider =
      source.slice(source.indexOf("function updateSlider("), source.indexOf("const volume =")) +
      source.slice(source.indexOf("const panelSetting ="), start);
    vm.runInNewContext(slider, { localStorage, window, document });
    return { input, auto, out, window };
  };
  const active = page(storage);
  assert.equal(active.window.WarzoneTopPanelPercent, 100);
  assert.equal(active.auto.disabled, true);
  active.input.value = "120";
  active.input.dispatchEvent(new Event("input"));
  assert.equal(active.out.textContent, "120%");
  assert.equal(parseFloat(active.input.style["--progress"]), (45 / 55) * 100);
  assert.equal(active.window.WarzoneTopPanelPercent, 120);
  active.input.dispatchEvent(new Event("change"));
  const reload = page(storage);
  assert.equal(reload.window.WarzoneTopPanelPercent, 120);
  reload.auto.dispatchEvent(new Event("click"));
  assert.equal(reload.window.WarzoneTopPanelPercent, 100);
  assert.equal(parseFloat(reload.input.style["--progress"]), (25 / 55) * 100);
  assert.deepEqual([...values], [["warzone-map-timer-size", "80"]]);
  values.set("warzone-top-panel-percent", "999");
  assert.equal(page(storage).window.WarzoneTopPanelPercent, 100);
  assert.equal(page(undefined).window.WarzoneTopPanelPercent, 100);
});

test("map controls appear once in their intended tab", () => {
  for (const [tab, controls] of Object.entries({
    screen: ["fullscreen", "zoom-in", "zoom-out", "top-panel-size"],
    map: [
      "building-timers",
      "unit-timers",
      "idle-markers",
      "winter-base",
      "map-timer-size",
      "test-gift",
    ],
    battle: ["new-interface", "wounded-health", "death-camera", "pvp-deselect-unit"],
    sound: ["play-music", "play-sound", "game-volume"],
  })) {
    const panel = html
      .split(`id="settings-${tab}"`)[1]
      .split('role="tabpanel"')[0]
      .split("</nav>")[0];
    for (const id of controls) {
      const expected = `id="${id}"`;
      assert.ok(panel.includes(expected), `${id} belongs to ${tab}`);
      assert.equal(html.split(expected).length, 2);
    }
  }
});
