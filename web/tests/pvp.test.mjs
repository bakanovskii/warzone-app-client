import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";
import { locale } from "./locale.mjs";

const source = await readFile(new URL("../pvp.js", import.meta.url), "utf8");
const bridge = await readFile(new URL("../bridge.c", import.meta.url), "utf8");

function bridgeBody(name) {
  const start = bridge.indexOf(`, wz_${name}, `);
  assert.notEqual(start, -1);
  return bridge.slice(bridge.indexOf("{", start), bridge.indexOf("\n});", start) + 2);
}

function onlineClock(module, time) {
  const bind = (name, args = "") =>
    vm.runInNewContext(`(${args}) => ${bridgeBody(name)}`, { Module: module, ...time.globals });
  return {
    read: bind("online_clock"),
    accept: bind("online_accept", "revision, now_ms"),
    refresh: bind("defence_refresh"),
  };
}

function clock() {
  let now = 0;
  const timers = new Map();
  return {
    globals: {
      Date: class extends Date {
        static now() {
          return now;
        }
      },
      setTimeout(callback, delay) {
        timers.set(callback, now + delay);
        return callback;
      },
      clearTimeout(callback) {
        timers.delete(callback);
      },
    },
    async advance(ms) {
      const end = now + ms;
      for (;;) {
        const [next] = [...timers].sort((a, b) => a[1] - b[1]);
        if (!next || next[1] > end) break;
        const [callback, at] = next;
        timers.delete(callback);
        now = at;
        await callback();
      }
      now = end;
    },
  };
}

function client(responses, options = {}) {
  const elements = new Map();
  const element = (id) => {
    if (!elements.has(id))
      elements.set(id, {
        hidden: true,
        minLength: 3,
        dataset: { maxCharacters: "12" },
        open: false,
        textContent: "",
        listeners: {},
        addEventListener(name, listener) {
          this.listeners[name] = listener;
        },
        classList: { toggle() {} },
        focus() {},
        select() {},
        removeAttribute() {},
        setAttribute() {},
        showModal() {
          this.open = true;
        },
        click() {
          this.listeners.click?.();
        },
        close() {
          this.open = false;
          this.listeners.close?.();
        },
      });
    return elements.get(id);
  };
  const window = new EventTarget();
  window.WarzoneUpdate = options.updates;
  if (options.playing)
    window.navigator = {
      locks: { query: async () => ({ held: [{ name: "warzone-save-main" }] }) },
    };
  window.open = options.open || (() => null);
  const launches = [];
  window.WarzoneLaunch = () => launches.push(true);
  window.location = new URL("https://game.example/");
  window.location.hash = options.hash || "";
  window.location.search = options.search || "";
  window.history = {
    replaceState(_state, _title, url) {
      window.location = new URL(url);
    },
  };
  const requests = [];
  const diagnostics = [];
  const files = new Map([["/online/action.json", JSON.stringify({ ToggleAudio: "playSound" })]]);
  const module = {
    warzoneOnline: { revision: 7, clockOffset: 0 },
    FS: {
      readFile: (path) => files.get(path),
      writeFile: (path, body) => files.set(path, body),
    },
  };
  const document = Object.assign(new EventTarget(), {
    baseURI: "https://game.example/",
    visibilityState: "visible",
    prerendering: !!options.prerendering,
    getElementById: element,
    querySelector: element,
  });
  vm.runInNewContext(source, {
    WarzoneLocale: locale(),
    window,
    document,
    fetch: async (path, options) => {
      requests.push({ path, ...options });
      const response = responses.shift();
      if (response instanceof Error) throw response;
      assert.ok(response, "Unexpected request or automatic command replay");
      return {
        ok: response.status === 200,
        status: response.status,
        headers: {
          get: (name) =>
            ({
              "X-Request-Id": response.requestId,
              "X-Warzone-Raid-Draft": response.drafts,
              "X-Warzone-Test": response.testSite,
              "X-Warzone-Profile-Features": response.features,
              "Content-Type": response.contentType || "application/json",
            })[name] ?? null,
        },
        text: async () => {
          if (response.bodyError) throw response.bodyError;
          return response.body;
        },
      };
    },
    AbortController,
    setTimeout,
    clearTimeout,
    TypeError,
    Date,
    ...options.clock?.globals,
    URL,
    URLSearchParams,
    performance: {
      now: () => 10,
      getEntriesByName: () => [
        { startTime: options.resourceStarted ?? 10, nextHopProtocol: options.protocol },
      ],
    },
    console: { warn: (_label, diagnostic) => diagnostics.push(diagnostic) },
  });
  return {
    online: window.WarzoneOnline,
    action: (protocol = 2) => window.WarzoneOnline.action(module, protocol),
    requests,
    module,
    files,
    diagnostics,
    element,
    launches,
    window,
    document,
  };
}

test("the nickname is edited from the HUD and updated only on confirmation", async () => {
  const c = client([
    { status: 400, body: "Invalid" },
    { status: 200, body: '{"nickname":"Командир-7"}' },
  ]);
  const dialog = c.element("nickname-dialog");
  const input = c.element("friends-nickname-input");
  const submit = () => c.element("friends-nickname-form").listeners.submit({ preventDefault() {} });
  c.online.profile.nickname = "Player";
  c.element("hud-nickname").listeners.click();
  assert.ok(dialog.open);
  assert.equal(input.value, "Player");
  assert.equal(input.maxLength, 24);
  for (const invalid of ["bad!", " ab ", "A".repeat(13), "𐐀𐐀"]) {
    input.value = invalid;
    await submit();
  }
  assert.equal(c.requests.length, 0);
  input.value = "New name";
  await submit();
  assert.ok(dialog.open);
  assert.equal(c.element("friends-nickname-error").hidden, false);
  assert.equal(c.online.profile.nickname, "Player");
  c.element("friends-nickname-cancel").listeners.click();
  assert.ok(!dialog.open);
  c.element("hud-nickname").listeners.click();
  assert.equal(input.value, "Player");
  assert.equal(c.element("friends-nickname-error").hidden, true);
  input.value = " Командир-7 ";
  await Promise.all([submit(), submit()]);
  assert.equal(c.requests.length, 2);
  assert.equal(c.requests[1].path, "api/pvp/nickname");
  assert.deepEqual(JSON.parse(c.requests[1].body), { nickname: "Командир-7" });
  assert.equal(c.online.profile.nickname, "Командир-7");
  assert.equal(c.element("friends-nickname-edit").listeners.click, undefined);
  assert.ok(!dialog.open);
});

test("nickname characters match Rust's Unicode Alphabetic and Number categories", async () => {
  for (const nickname of ["सीता", "إِسلام", "А-𐐀_Ⅷ", "٢٣٤"]) {
    const c = client([{ status: 200, body: JSON.stringify({ nickname }) }]);
    c.element("hud-nickname").listeners.click();
    c.element("friends-nickname-input").value = nickname;
    await c.element("friends-nickname-form").listeners.submit({ preventDefault() {} });
    assert.equal(c.requests.length, 1, nickname);
    assert.equal(c.online.profile.nickname, nickname);
  }
  for (const invalid of ["_-_", "abc!", "Def🚀", "x\u0301x"]) {
    const c = client([]);
    c.element("hud-nickname").listeners.click();
    c.element("friends-nickname-input").value = invalid;
    await c.element("friends-nickname-form").listeners.submit({ preventDefault() {} });
    assert.equal(c.requests.length, 0, invalid);
  }
});

test("Telegram launch opens the game even for an account without a nickname", async () => {
  const signedData = "auth_date=1700000000&user=%7B%22id%22%3A123%7D&hash=signed";
  const c = client(
    [
      { status: 200, body: '{"signed_in":true}' },
      { status: 200, body: '{"nickname":null,"needs_telegram":false}' },
    ],
    { hash: `#tgWebAppData=${encodeURIComponent(signedData)}` },
  );
  c.element("open-pvp").listeners.click();
  await new Promise(setImmediate);
  assert.deepEqual(
    c.requests.map(({ path }) => path),
    ["api/pvp/telegram/mini-app", "api/pvp/me"],
  );
  assert.deepEqual(JSON.parse(c.requests[0].body), {
    init_data: signedData,
    link_legacy: false,
  });
  assert.equal(c.element("pvp-panel").open, false);
  assert.deepEqual(c.launches, [true]);
  assert.equal(c.element("pvp-code-form").hidden, true);
});

test("only the signed-in server reply determines the New Year message", async () => {
  for (const [status, message, terms] of [
    ["level", "10-го уровня"],
    ["level", "12-го уровня", { new_year_min_level: 12 }],
    ["expired", "завершилась"],
    ["received", "уже получил 100 банкнот"],
    ["received", "уже получил 21 банкноту", { new_year_banknotes: 21 }],
    ["received", "уже получил 22 банкноты", { new_year_banknotes: 22 }],
    ["received", "уже получил 111 банкнот", { new_year_banknotes: 111 }],
    ["queued", ""],
    [undefined, ""],
  ]) {
    const time = clock();
    const c = client(
      [
        {
          status: 200,
          body: JSON.stringify({ signed_in: true, new_year_gift: status, ...terms }),
        },
      ],
      { hash: "#tgWebAppData=signed&tgWebAppStartParam=newyear2027", clock: time },
    );
    await new Promise(setImmediate);
    const note = c.element("gift-status");
    assert.equal(note.hidden, !message);
    assert.ok(note.textContent.includes(message));
    await time.advance(7000);
    assert.ok(note.hidden);
    assert.equal(c.requests.length, 1);
  }
});

test("a website gift link uses the session and opens the game only after the POST", async () => {
  const c = client(
    [
      { status: 200, body: '{"base_code":"mine","needs_telegram":false}' },
      { status: 200, body: '{"new_year_gift":"queued"}' },
    ],
    { search: "?gift=newyear2027&base_code=other&amount=999", hash: "#welcome" },
  );
  assert.equal(c.launches.length, 0);
  await new Promise(setImmediate);
  assert.deepEqual(
    c.requests.map((r) => r.path),
    ["api/pvp/me", "api/pvp/gift"],
  );
  const post = c.requests[1];
  assert.equal(post.credentials, "same-origin");
  assert.equal(post.method, "POST");
  assert.equal(post.headers["Content-Type"], "application/json");
  assert.deepEqual(JSON.parse(post.body), { gift: "newyear2027", base_code: "mine" });
  assert.equal(c.window.location.search, "?base_code=other&amount=999");
  assert.equal(c.window.location.hash, "#welcome");
  assert.equal(c.launches.length, 1);
});

test("a web gift waits for a successful login and stays in the opening tab", async () => {
  const c = client(
    [
      { status: 401, body: "{}" },
      { status: 200, body: '{"challenge":"proof","url":"https://t.me/warzone_login_bot"}' },
      { status: 200, body: '{"signed_in":true}' },
      { status: 200, body: '{"base_code":"new"}' },
      { status: 200, body: '{"new_year_gift":"level","new_year_min_level":12}' },
    ],
    { search: "?gift=newyear2027", clock: clock() },
  );
  await new Promise(setImmediate);
  assert.equal(c.requests.length, 1);
  assert.ok(c.element("pvp-panel").open);
  c.element("pvp-start-telegram").click();
  await new Promise(setImmediate);
  c.element("pvp-code").value = "123456";
  c.element("pvp-code-form").listeners.submit({ preventDefault() {} });
  await new Promise(setImmediate);
  assert.deepEqual(
    c.requests.map((r) => r.path),
    [
      "api/pvp/me",
      "api/pvp/telegram/start",
      "api/pvp/telegram/verify",
      "api/pvp/me",
      "api/pvp/gift",
    ],
  );
  assert.match(c.element("gift-status").textContent, /12-го уровня/);
  assert.equal(c.window.location.search, "");
  assert.equal(c.launches.length, 1);
});

test("a gift opened in a second tab settles through the profile without a second game", async () => {
  const c = client(
    [
      { status: 200, body: '{"base_code":"mine"}' },
      { status: 200, body: '{"new_year_gift":"queued"}' },
      { status: 200, body: '{"revision":7}' },
    ],
    { search: "?gift=newyear2027", playing: true, clock: clock() },
  );
  await new Promise(setImmediate);
  assert.deepEqual(
    c.requests.map((r) => r.path),
    ["api/pvp/me", "api/pvp/gift", "api/pvp/profile"],
  );
  assert.equal(c.launches.length, 0);
  assert.ok(!c.element("pvp-panel").open);
  assert.match(c.element("gift-status").textContent, /Вернись на базу/);
});

test("ambiguous links, prerendering and legacy sessions do not reserve a web gift", async () => {
  for (const search of ["?gift=", "?gift=A&gift=B", "?gift=wrong%20marker", "#gift=newyear2027"]) {
    const c = client([], { search });
    await new Promise(setImmediate);
    assert.equal(c.requests.length, 0);
  }
  const c = client([{ status: 200, body: '{"needs_telegram":true}' }], {
    search: "?gift=newyear2027",
    prerendering: true,
  });
  await new Promise(setImmediate);
  assert.equal(c.requests.length, 0);
  c.document.dispatchEvent(new Event("prerenderingchange"));
  await new Promise(setImmediate);
  assert.deepEqual(
    c.requests.map((r) => r.path),
    ["api/pvp/me"],
  );
  assert.ok(c.element("pvp-panel").open);
  assert.equal(c.launches.length, 0);
});

test("a failed web reservation keeps the link for retry without launching a different profile", async () => {
  for (const status of [401, 503]) {
    const c = client(
      [
        { status: 200, body: '{"base_code":"mine"}' },
        { status, body: "{}" },
      ],
      { search: "?gift=newyear2027", clock: clock() },
    );
    await new Promise(setImmediate);
    assert.equal(c.requests.length, 2);
    assert.equal(c.window.location.search, "?gift=newyear2027");
    assert.equal(c.launches.length, 0);
    if (status === 401) assert.ok(c.element("pvp-panel").open);
    else assert.match(c.element("gift-status").textContent, /Попробуй ещё раз/);
  }
});

test("the player ID comes from the same public base code on older API builds", async () => {
  const code = "abcd1234abcd";
  const c = client([{ status: 200, body: JSON.stringify({ friends: { own_code: code } }) }]);
  await c.online.loadPlayerCode(7);
  assert.equal(c.online.profile.baseCode, code);
  assert.equal(c.requests[0].path, "api/pvp/profile/action");
  assert.deepEqual(JSON.parse(c.requests[0].body), { revision: 7, operation: "FriendsList" });
  await c.online.loadPlayerCode(7);
  assert.equal(c.requests.length, 1);
});

test("opening Telegram transfers the tab to the bot and shows just the code form", async () => {
  const links = [];
  const tab = { opener: {}, location: { replace: (url) => links.push(url) } };
  const bot = "https://t.me/warzone_login_bot?start=test";
  const c = client(
    [
      { status: 401, body: "{}" },
      { status: 200, body: JSON.stringify({ challenge: "proof", url: bot }) },
    ],
    { open: () => tab },
  );
  c.element("open-pvp").listeners.click();
  await new Promise(setImmediate);
  assert.equal(c.element("pvp-telegram-start").hidden, false);
  assert.equal(c.element("pvp-code-form").hidden, true);

  c.element("pvp-start-telegram").listeners.click();
  assert.equal(tab.opener, null);
  await new Promise(setImmediate);
  assert.deepEqual(links, [bot]);
  assert.equal(c.element("pvp-title").textContent, "Код из Telegram");
  assert.equal(c.element("pvp-code-form").hidden, false);
  assert.equal(c.element("pvp-telegram-start").hidden, true);
  assert.equal(c.element("pvp-telegram-link").hidden, true);
});

test("login transport diagnostics identify the attempt without exposing auth data or replaying POST", async () => {
  const secret = "sensitive-challenge-code-cookie";
  const c = client([new TypeError(secret)]);
  await assert.rejects(
    c.online.api(`telegram/start?private=${secret}`, JSON.stringify({ code: secret })),
    (error) => {
      assert.equal(error.apiPath, "telegram/start");
      assert.equal(error.requestMethod, "POST");
      assert.equal(error.failurePhase, "request");
      assert.equal(error.responseStatus, null);
      assert.equal(error.errorType, "TypeError");
      assert.equal(error.connectionProtocol, "unknown");
      assert.match(error.requestId, /^[a-f0-9]{32}$/);
      assert.equal(c.requests[0].headers["X-Warzone-Request-Id"], error.requestId);
      return true;
    },
  );
  assert.equal(c.requests.length, 1);
  assert.equal(c.diagnostics.length, 1);
  assert.equal(c.online.lastFailure, c.diagnostics[0]);
  assert.doesNotMatch(JSON.stringify(c.diagnostics), new RegExp(secret));
  assert.deepEqual(
    Object.keys(c.diagnostics[0]).sort(),
    [
      "apiPath",
      "connectionProtocol",
      "elapsedMs",
      "errorType",
      "failurePhase",
      "occurredAt",
      "requestId",
      "requestMethod",
      "responseStatus",
      "serverRequestId",
    ].sort(),
  );
});

test("diagnostics distinguish an interrupted body from a request that never returned headers", async () => {
  const requestId = "01234567-89ab-cdef-0123-456789abcdef";
  const c = client([{ status: 200, requestId, bodyError: new TypeError("stream closed") }], {
    protocol: "h3",
  });
  await assert.rejects(c.online.api("me"), (error) => {
    assert.equal(error.failurePhase, "body");
    assert.equal(error.responseStatus, 200);
    assert.equal(error.errorType, "TypeError");
    assert.equal(error.serverRequestId, requestId);
    assert.equal(error.connectionProtocol, "h3");
    return true;
  });
  assert.equal(c.requests.length, 1);
});

test("the expected unauthenticated me response does not produce a failure report", async () => {
  const c = client([{ status: 401, body: '{"error":"login required"}' }]);
  await assert.rejects(c.online.api("me"), { status: 401 });
  assert.equal(c.diagnostics.length, 0);
  assert.equal(c.online.lastFailure, undefined);
});

test("a failed request cannot inherit the protocol of an earlier request to the same URL", async () => {
  const c = client([new TypeError("offline")], { protocol: "h3", resourceStarted: 1 });
  await assert.rejects(c.online.api("me"), (error) => error.connectionProtocol === "unknown");
});

test("the login error keeps a concise player message and separate request diagnostics", async () => {
  const c = client([new TypeError("offline")]);
  c.element("open-pvp").listeners.click();
  await new Promise(setImmediate);
  assert.match(c.element("pvp-status").textContent, /Соединение с сервером прервалось/);
  assert.equal(
    c.element("pvp-status").textContent,
    "Соединение с сервером прервалось. Попробуй ещё раз.",
  );
  assert.equal(c.online.lastFailure.apiPath, "me");
  assert.match(c.online.lastFailure.requestId, /^[a-f0-9]{32}$/);
  assert.equal(c.element("pvp-telegram-start").hidden, false);
});

test("interrupted initial profile read retries once with a fresh cancellation signal", async () => {
  const body = '{"revision":8,"state":{}}';
  for (const first of [
    new TypeError("connection reset"),
    { status: 200, bodyError: new TypeError("stream closed while reading body") },
    Object.assign(new Error("deadline"), { name: "AbortError" }),
  ]) {
    const c = client([first, { status: 200, body }]);
    assert.equal(await c.online.api("profile?playing=true"), body);
    assert.equal(c.requests.length, 2);
    assert.ok(
      c.requests.every((r) => r.method === "GET" && r.path === "api/pvp/profile?playing=true"),
    );
    assert.notEqual(c.requests[0].signal, c.requests[1].signal);
    assert.ok(c.requests.every((r) => r.priority === "high"));
  }
});

test("profile retries stop after two transport failures and identify the failing request", async () => {
  const c = client([new TypeError("reset"), new TypeError("reset again")]);
  await assert.rejects(c.online.api("profile?playing=true"), (error) => {
    assert.match(error.message, /Не удалось загрузить профиль/);
    assert.equal(error.apiPath, "profile");
    assert.equal(error.requestMethod, "GET");
    assert.equal(typeof error.elapsedMs, "number");
    return true;
  });
  assert.equal(c.requests.length, 2);
});

test("profile HTTP failures and other API reads are not automatically retried", async () => {
  for (const [path, response] of [
    ["profile", { status: 500, body: '{"error":"profile unavailable"}' }],
    ["profile", new TypeError("failed recovery read")],
    ["me", new TypeError("offline")],
  ]) {
    const c = client([response]);
    await assert.rejects(c.online.api(path));
    assert.equal(c.requests.length, 1);
  }
});

async function submitBothWays(module, action, protocol, expected = 1) {
  const globals = { Module: module, window: { WarzoneOnline: { action } } };
  const submit = vm.runInNewContext(
    `async (deltaProtocol) => ${bridgeBody("online_action")}`,
    globals,
  );
  const begin = vm.runInNewContext(`(deltaProtocol) => ${bridgeBody("online_begin")}`, globals);
  assert.equal(await submit(protocol), expected);
  begin(protocol);
  await new Promise(setImmediate);
  const poll = vm.runInNewContext(`() => ${bridgeBody("online_poll")}`, globals);
  assert.equal(poll(), expected);
}

test("both WASM action paths finish a failed turn even when diagnostics cannot be saved", async () => {
  const c = client(
    Array.from({ length: 4 }, () => ({ status: 200, body: '{"revision":8,"state":{}}' })),
  );
  c.module.FS.writeFile = () => {
    throw Error("MEMFS unavailable");
  };
  await submitBothWays(c.module, c.online.action, 2, -3);
  assert.deepEqual(
    c.requests.map((r) => r.method),
    ["POST", "GET", "POST", "GET"],
  );
  for (const fail of [
    () => {
      throw Error("missing action");
    },
    async () => {
      throw Error("rejected action");
    },
    async () => 0,
  ]) {
    await submitBothWays(c.module, fail, 2, -3);
  }
  await submitBothWays(c.module, async () => 1, 2);
});

test("the WASM decoder reports unconfirmed actions in the selected language", () => {
  const c = client([]);
  const strings = locale({ documentElement: {}, querySelectorAll: () => [] });
  const globals = { Module: c.module, WarzoneLocale: strings };
  const record = vm.runInNewContext(`(recovered) => ${bridgeBody("online_unconfirmed")}`, globals);
  for (const language of ["ru", "en"]) {
    strings.select(language);
    assert.equal(record(1), 1);
    assert.equal(c.files.get("/online/error.txt"), strings.text("action_lost"));
    assert.equal(record(0), 1);
    assert.equal(c.files.get("/online/error.txt"), strings.text("action_pending"));
  }
  c.module.FS.writeFile = () => {
    throw Error("MEMFS unavailable");
  };
  assert.equal(record(1), 0);
});

test("both WASM action paths negotiate the decoder version on the existing profile GET", async () => {
  const c = client([
    { status: 200, body: "{}", features: "command_id, future, delta=7" },
    { status: 200, body: "{}" },
    { status: 200, body: "{}" },
  ]);
  await c.online.api("profile?playing=true");
  await submitBothWays(c.module, c.online.action, 7);
  assert.deepEqual(
    c.requests.map((r) => r.method),
    ["GET", "POST", "POST"],
  );
  for (const { body } of c.requests.slice(1)) {
    const request = JSON.parse(body);
    assert.equal(request.delta, 7);
    assert.match(request.command_id, /^[0-9a-f]{32}$/);
  }
});

test("the new WASM bridge still calls a legacy single-argument action with Module first", async () => {
  const module = { warzoneOnline: {} };
  const calls = [];
  const action = async (target) => {
    calls.push(target);
    return 1;
  };
  await submitBothWays(module, action, 2);
  assert.deepEqual(calls, [module, module]);
});

test("an incompatible API or a pre-negotiation WASM bridge uses a full snapshot", async () => {
  for (const [features, oldBridge] of [
    ["delta=20, command_id", false],
    ["command_id", false],
    ["", false],
    ["delta=2, command_id", true],
    [undefined, true],
    [undefined, false],
  ]) {
    const c = client([
      { status: 200, body: "{}", features },
      { status: 200, body: '{"revision":8,"state":{}}' },
    ]);
    await c.online.api("profile?playing=true");
    assert.equal(await (oldBridge ? c.online.action(c.module) : c.action()), 1);
    assert.equal(c.requests.length, 2);
    assert.deepEqual(JSON.parse(c.requests[1].body), {
      revision: 7,
      operation: { ToggleAudio: "playSound" },
    });
  }
});

test("a server advertising only deltas gets one POST and no retries on a lost reply", async () => {
  const c = client([
    { status: 200, body: "{}", features: "delta=2" },
    new TypeError("lost reply"),
    { status: 200, body: '{"revision":8,"state":{}}' },
  ]);
  await c.online.api("profile?playing=true");
  assert.equal(await c.action(), -1);
  assert.deepEqual(
    c.requests.map((r) => r.method),
    ["GET", "POST", "GET"],
  );
  assert.deepEqual(JSON.parse(c.requests[1].body), {
    revision: 7,
    operation: { ToggleAudio: "playSound" },
    delta: 2,
  });
});

async function connected(
  replies,
  options,
  features = "delta=2, command_id, error=insufficient_energy",
) {
  replies.unshift({ status: 200, body: "{}", features });
  const c = client(replies, options);
  await c.online.api("profile?playing=true");
  c.requests.length = 0;
  return c;
}

test("request opts into deltas and stages the exact response until Rust acknowledges it", async () => {
  const body = '{ "protocol": 2, "from_revision": 7, "revision": 8, "delta": {} }';
  const c = await connected([{ status: 200, body }]);
  assert.equal(await c.action(), 1);
  const { command_id, ...operation } = JSON.parse(c.requests[0].body);
  assert.match(command_id, /^[0-9a-f]{32}$/);
  assert.deepEqual(operation, {
    revision: 7,
    operation: { ToggleAudio: "playSound" },
    delta: 2,
  });
  assert.equal(c.files.get("/online/profile.json"), body);
  assert.equal(c.module.warzoneOnline.revision, 7);
  assert.equal(c.module.warzoneOnline.clockOffset, 0);
  assert.equal(c.requests.length, 1);
});

test("a revision conflict fetches a snapshot", async () => {
  const snapshot = '{"revision":8,"state":{"resources":{"iron":42}}}';
  const c = await connected([
    { status: 409, body: '{"error":"stale revision"}' },
    { status: 200, body: snapshot },
  ]);
  assert.equal(await c.action(), -1);
  assert.deepEqual(
    c.requests.map((r) => r.method),
    ["POST", "GET"],
  );
  assert.equal(c.files.get("/online/recovery.json"), snapshot);
  assert.equal(c.module.warzoneOnline.revision, 7);
});

test("a lost reply retries the same command exactly once before using a snapshot", async () => {
  const snapshot = '{"revision":8,"state":{"resources":{"iron":42}}}';
  const c = await connected([
    new TypeError("lost reply"),
    new TypeError("lost retry"),
    { status: 200, body: snapshot },
  ]);
  assert.equal(await c.action(), -1);
  assert.deepEqual(
    c.requests.map((r) => r.method),
    ["POST", "POST", "GET"],
  );
  assert.equal(c.requests[0].body, c.requests[1].body);
  assert.equal(c.files.get("/online/recovery.json"), snapshot);
  assert.match(c.files.get("/online/error.txt"), /Проверь результат/);
});

test("a saved retry reply applies the original operation without a snapshot", async () => {
  const body = '{"protocol":2,"from_revision":7,"revision":8,"delta":{}}';
  const c = client([
    { status: 200, body: "{}", features: "delta=2, command_id" },
    new TypeError("lost reply"),
    { status: 200, body },
  ]);
  await c.online.api("profile?playing=true");
  assert.equal(await c.action(), 1);
  assert.deepEqual(
    c.requests.map((r) => r.method),
    ["GET", "POST", "POST"],
  );
  assert.equal(c.requests[1].body, c.requests[2].body);
  assert.equal(c.files.get("/online/profile.json"), body);
});

test("a rejected game operation keeps the replica and does not fetch or replay", async () => {
  const c = await connected([{ status: 400, body: '{"error":"occupied cell"}' }]);
  assert.equal(await c.action(), -1);
  assert.equal(c.requests.length, 1);
  assert.equal(c.files.get("/online/error.txt"), "occupied cell");
  assert.equal(c.files.has("/online/recovery.json"), false);
});

test("HTTP status governs retries when an error body cannot be decoded", async () => {
  for (const response of [
    { status: 400, body: "null" },
    { status: 422, body: "{" },
    { status: 423, bodyError: new TypeError("stream closed") },
  ]) {
    const c = await connected([response]);
    assert.equal(await c.action(), -1);
    assert.deepEqual(
      c.requests.map((r) => r.method),
      ["POST"],
    );
    assert.equal(c.diagnostics.at(-1).responseStatus, response.status);
    assert.equal(c.diagnostics.at(-1).errorType, "HTTPError");
    assert.equal(c.files.has("/online/recovery.json"), false);
  }
  const c = await connected([
    { status: 503, body: "{" },
    { status: 422, body: "null" },
    { status: 200, body: '{"revision":8,"state":{}}' },
  ]);
  assert.equal(await c.action(), -1);
  assert.deepEqual(
    c.requests.map((r) => r.method),
    ["POST", "POST", "GET"],
  );
  assert.equal(c.requests[0].body, c.requests[1].body);
});

test("an empty or non-JSON success requires recovery without resending the operation", async () => {
  const snapshot = '{"revision":7,"state":{}}';
  for (const response of [
    { status: 204 },
    { status: 200, body: "" },
    { status: 200, contentType: "text/html", body: "<html>" },
    { status: 200, contentType: "application/jsonp", body: "{}" },
  ]) {
    const c = await connected([response, { status: 200, body: snapshot }]);
    assert.equal(await c.action(), -1);
    assert.deepEqual(
      c.requests.map((r) => r.method),
      ["POST", "GET"],
    );
    assert.equal(c.files.has("/online/profile.json"), false);
    assert.equal(c.files.get("/online/recovery.json"), snapshot);
    assert.match(c.files.get("/online/error.txt"), /Проверь результат/);
  }
});

test("translated messages and reserved tokens cannot trigger recovery without a code", async () => {
  for (const features of [undefined, "delta=2, command_id", "error=insufficient_energy"]) {
    for (const text of ["Недостаточно энергии", "insufficient_energy"]) {
      const c = client([
        { status: 200, body: "{}", features },
        { status: 400, body: JSON.stringify({ error: text }) },
      ]);
      await c.online.api("profile?playing=true");
      assert.equal(await c.action(), -1);
      assert.equal(c.requests.length, 2);
      assert.equal(c.files.has("/online/recovery.json"), false);
      assert.notEqual(c.files.get("/online/error.txt"), "insufficient_energy");
    }
  }
});

test("unknown routes cannot masquerade as an energy rejection", async () => {
  for (const status of [404, 405]) {
    const c = client([{ status, body: '{"code":"insufficient_energy","error":"missing route"}' }]);
    assert.equal(await c.action(), -1);
    assert.equal(c.requests.length, 1);
    assert.equal(c.files.has("/online/recovery.json"), false);
  }
});

test("the API code controls energy recovery independently of translated copy", async () => {
  const c = await connected([
    { status: 400, body: '{"code":"insufficient_energy","error":"Out of energy"}' },
    { status: 200, body: '{"revision":8}' },
  ]);
  assert.equal(await c.action(), -2);
  assert.deepEqual(
    c.requests.map((r) => r.method),
    ["POST", "GET"],
  );
  assert.equal(c.files.get("/online/error.txt"), "Out of energy");
  const other = await connected([
    { status: 400, body: '{"code":"unrelated","error":"Недостаточно энергии"}' },
  ]);
  assert.equal(await other.action(), -1);
  assert.equal(other.requests.length, 1);
});

const legacyDeltaRejection = {
  status: 422,
  contentType: "text/plain; charset=utf-8",
  body: "Failed to deserialize the JSON body into the target type: delta: unknown field `delta`, expected `revision` or `operation` at line 1 column 68",
};

const legacyCommandRejection = {
  status: 422,
  contentType: "text/plain; charset=utf-8",
  body: "Failed to deserialize the JSON body into the target type: command_id: unknown field `command_id`, expected one of `revision`, `operation`, `delta` at line 1 column 96",
};

test("a field rejection cannot downgrade an advertised protocol", async () => {
  const modern = client([
    { status: 200, body: "{}", features: "delta=2, command_id" },
    legacyCommandRejection,
  ]);
  await modern.online.api("profile?playing=true");
  assert.equal(await modern.action(), -1);
  assert.equal(modern.requests.length, 2);
});

test("a parser refusal on retry cannot strip the command ID after a possible commit", async () => {
  for (const lost of [new TypeError("lost reply"), { status: 502, body: "{}" }]) {
    for (const rejection of [legacyCommandRejection, legacyDeltaRejection]) {
      const body = '{"revision":8,"state":{}}';
      const c = await connected([lost, rejection, { status: 200, body }]);
      assert.equal(await c.action(), -1);
      assert.deepEqual(
        c.requests.map((r) => r.method),
        ["POST", "POST", "GET"],
      );
      assert.match(JSON.parse(c.requests[0].body).command_id, /^[0-9a-f]{32}$/);
      assert.equal(c.requests[0].body, c.requests[1].body);
      assert.equal(c.files.get("/online/recovery.json"), body);
    }
  }
});

test("an API without feature negotiation gets one POST and recovery after a lost reply", async () => {
  const snapshot = '{"revision":8,"state":{}}';
  const c = client([
    { status: 200, body: "{}" },
    new TypeError("lost legacy reply after commit"),
    { status: 200, body: snapshot },
  ]);
  await c.online.api("profile?playing=true");
  assert.equal(await c.action(), -1);
  assert.deepEqual(
    c.requests.map((r) => r.method),
    ["GET", "POST", "GET"],
  );
  assert.deepEqual(JSON.parse(c.requests[1].body), {
    revision: 7,
    operation: { ToggleAudio: "playSound" },
  });
  assert.equal(c.files.get("/online/recovery.json"), snapshot);
  assert.match(c.files.get("/online/error.txt"), /Проверь результат/);
});

test("a busy profile does not retry, but a lost command followed by a busy retry needs a snapshot", async () => {
  const busy = { status: 423, body: '{"error":"Profile busy"}' };
  const first = await connected([busy]);
  assert.equal(await first.action(), -1);
  assert.equal(first.requests.length, 1);
  assert.equal(first.files.get("/online/error.txt"), "Profile busy");
  assert.equal(first.files.has("/online/recovery.json"), false);
  assert.equal(first.module.warzoneOnline.revision, 7);

  const body = '{"revision":8,"state":{}}';
  const retry = await connected([new TypeError("lost reply"), busy, { status: 200, body }]);
  assert.equal(await retry.action(), -1);
  assert.deepEqual(
    retry.requests.map((r) => r.method),
    ["POST", "POST", "GET"],
  );
  assert.equal(retry.requests[0].body, retry.requests[1].body);
  assert.equal(retry.files.get("/online/recovery.json"), body);
});

test("other 422 responses are rejections, never lost replies or legacy negotiations", async () => {
  for (const response of [
    legacyDeltaRejection,
    legacyCommandRejection,
    { ...legacyDeltaRejection, contentType: "text/html" },
    {
      ...legacyDeltaRejection,
      body: legacyDeltaRejection.body.replace("delta:", "operation.delta:"),
    },
    { ...legacyCommandRejection, body: `${legacyCommandRejection.body} after execution` },
    { status: 422, contentType: "text/plain", body: "Invalid speedup argument" },
    { status: 422, body: '{"error":"delta: unknown field `delta`"}' },
  ]) {
    const c = await connected([response]);
    assert.equal(await c.action(), -1);
    assert.equal(c.requests.length, 1);
    assert.equal(c.files.has("/online/recovery.json"), false);
    assert.doesNotMatch(c.files.get("/online/error.txt"), /Ответ на действие потерян/);
  }
});

test("a failed snapshot does not turn an uncertain command into another POST", async () => {
  const c = await connected([
    new TypeError("lost reply"),
    new TypeError("lost retry"),
    { status: 503, body: '{"error":"unavailable"}' },
  ]);
  assert.equal(await c.action(), -1);
  assert.deepEqual(
    c.requests.map((r) => r.method),
    ["POST", "POST", "GET"],
  );
  assert.equal(c.files.has("/online/recovery.json"), false);
  assert.equal(c.module.warzoneOnline.revision, 7);
});

test("transport recovery can fetch a full snapshot without invoking an action", async () => {
  const body = '{"revision":8,"state":{}}';
  const c = client([{ status: 200, body }]);
  assert.equal(await c.online.snapshot(c.module), 1);
  assert.equal(c.files.get("/online/snapshot.json"), body);
  assert.equal(c.requests[0].method, "GET");
});

test("a 204 cannot stage an empty profile as a successful recovery", async () => {
  const c = client([{ status: 204 }]);
  assert.equal(await c.online.snapshot(c.module), -1);
  assert.equal(c.files.has("/online/snapshot.json"), false);
  assert.equal(c.module.warzoneOnline.revision, 7);
});

test("a failed defence write leaves the revision available for the next presence poll", () => {
  const c = client([]);
  c.module.warzoneOnline.defence = { revision: 8, body: "{}", receivedAt: 12 };
  c.module.FS.writeFile = () => {
    throw Error("MEMFS unavailable");
  };
  assert.equal(onlineClock(c.module, clock()).refresh(), 0);
  assert.equal(c.module.warzoneOnline.revision, 7);
  assert.equal(c.module.warzoneOnline.defence, undefined);
  assert.equal(c.module.warzoneOnline.replyReceivedAt, undefined);
});

test("only draft API v2 advertises campaign batching and both versions support raids", async () => {
  for (const drafts of [null, "1", "2"]) {
    const c = client([{ status: 200, body: "{}", drafts }]);
    await c.online.api("profile?playing=true");
    assert.equal(c.online.raidDraftAvailable, !!drafts);
    assert.equal(c.online.missionDraftAvailable, drafts === "2");
  }
});

test("the loaded build is sent on every request and 204/426 reach the update handler", async () => {
  const seen = [];
  const updates = {
    build: "a".repeat(20),
    request: (send) => send(),
    start() {},
    observe(response) {
      seen.push(response.status);
    },
  };
  const c = client(
    [
      { status: 200, body: "{}" },
      { status: 204 },
      { status: 426, body: JSON.stringify({ error: "Обнови игру" }) },
    ],
    { updates },
  );
  await c.online.api("profile?playing=true");
  await c.online.api("presence", "null");
  assert.equal(await c.action(), -1);
  assert.deepEqual(seen, [200, 204, 426]);
  assert.equal(c.requests.length, 3);
  assert.ok(c.requests.every((r) => r.headers["X-Warzone-Build"] === updates.build));
  assert.equal(c.files.get("/online/error.txt"), "Обнови игру");
});

test("presence stages one newer defence snapshot without advancing the command revision", async () => {
  const time = clock();
  const c = client(
    [7, 8, 8, 8, 9, 9].map((revision) => ({
      status: 200,
      body: JSON.stringify({ revision }),
    })),
    { clock: time },
  );
  const session = c.module.warzoneOnline;
  const stop = c.online.trackPresence(() => session);
  await time.advance(25_000);
  assert.equal(session.defence, undefined);
  await time.advance(25_000);
  assert.equal(session.revision, 7);
  assert.equal(session.defence.revision, 8);
  await time.advance(25_000);
  assert.equal(c.requests.length, 4);
  const refresh = time.advance(25_000);
  session.revision = 10;
  delete session.defence;
  await refresh;
  assert.equal(session.defence, undefined);
  stop();
});

const presenceReply = (revision) => ({ status: 200, body: JSON.stringify({ revision }) });
const turnReply = (revision, fromRevision = revision - 1) => ({
  status: 200,
  body: JSON.stringify({ protocol: 2, from_revision: fromRevision, revision, delta: {} }),
});

test("a turn and a queued defence retain separate receipt times until Rust accepts each", async () => {
  const time = clock();
  const defence = '{"revision":9,"now_ms":126000}';
  const c = await connected([turnReply(8), presenceReply(9), { status: 200, body: defence }], {
    clock: time,
  });
  const server = onlineClock(c.module, time);
  const session = c.module.warzoneOnline;
  const stop = c.online.trackPresence(() => session);
  await time.advance(5000);
  assert.equal(await c.action(), 1);
  await time.advance(20_000);
  stop();
  assert.equal(server.read(), 25_000);
  server.accept(8, 105_000);
  assert.equal(server.read(), 125_000);
  await time.advance(60_000);
  assert.equal(server.refresh(), 1);
  assert.equal(c.files.get("/online/defence.json"), defence);
  await time.advance(2000);
  server.accept(9, 126_000);
  assert.equal(server.read(), 188_000);
});

test("a stale defence cannot overwrite the clock from a fresh snapshot", async () => {
  const time = clock();
  const c = client([presenceReply(8), presenceReply(8), presenceReply(9)], { clock: time });
  const server = onlineClock(c.module, time);
  const session = c.module.warzoneOnline;
  const stop = c.online.trackPresence(() => session);
  await time.advance(25_000);
  stop();
  await time.advance(5000);
  assert.equal(await c.online.snapshot(c.module), 1);
  server.accept(6, 105_000);
  server.accept(9, 130_000);
  assert.equal(server.refresh(), 0);
  server.accept(8, 125_000);
  assert.equal(session.revision, 9);
  assert.equal(server.read(), 130_000);
});

test("replaying a saved command advances revision without resetting the clock", async () => {
  const time = clock();
  let interrupt;
  const body = new Promise((_, reject) => {
    interrupt = reject;
  });
  const c = await connected([{ status: 200, body }, turnReply(8)], { clock: time });
  const server = onlineClock(c.module, time);
  c.module.warzoneOnline.clockOffset = 100_000;
  const pending = c.action();
  await new Promise(setImmediate);
  await time.advance(12_000);
  interrupt(new TypeError("lost reply"));
  assert.equal(await pending, 1);
  await time.advance(3000);
  server.accept(8, 100_000);
  assert.equal(c.module.warzoneOnline.revision, 8);
  assert.equal(server.read(), 115_000);
});

test("a recovery snapshot replaces the command timestamp only on successful acceptance", async () => {
  for (const conflict of [true, false]) {
    const time = clock();
    const c = await connected(
      [
        conflict ? { status: 409, body: "{}" } : turnReply(8),
        { status: 200, body: '{"revision":8,"now_ms":102000}' },
        { status: 503, body: "{}" },
      ],
      { clock: time },
    );
    const server = onlineClock(c.module, time);
    if (conflict) {
      await time.advance(2000);
      assert.equal(await c.action(), -1);
    } else {
      assert.equal(await c.action(), 1);
      // Rust requests a snapshot if applying the delta failed.
      await time.advance(2000);
      assert.equal(await c.online.snapshot(c.module), 1);
    }
    await time.advance(5000);
    assert.equal(server.read(), 7000);
    server.accept(8, 102_000);
    assert.equal(server.read(), 107_000);
    assert.equal(await c.online.snapshot(c.module), -1);
    assert.equal(server.read(), 107_000);
  }
});

test("accepted turns replace presence polls until 25 seconds after the last request", async () => {
  const time = clock();
  const responses = [];
  const c = await connected(responses, { clock: time });
  const session = c.module.warzoneOnline;
  const stop = c.online.trackPresence(() => session);
  const polls = () => c.requests.filter((r) => r.path === "api/pvp/presence").length;
  // Five idle minutes followed by five minutes with a committed action every 10 s.
  responses.push(...Array(12).fill(presenceReply(7)));
  await time.advance(300_000);
  assert.equal(polls(), 12);
  for (let i = 0; i < 30; i++) {
    await time.advance(10_000);
    responses.push(turnReply(session.revision + 1));
    assert.equal(await c.action(), 1);
    session.revision = JSON.parse(c.files.get("/online/profile.json")).revision;
  }
  await time.advance(24_999);
  assert.equal(polls(), 12);
  responses.push(presenceReply(38), presenceReply(38));
  await time.advance(1);
  assert.equal(polls(), 13);
  assert.equal(session.revision, 37);
  assert.equal(session.defence.revision, 38);
  stop();
  await time.advance(25_000);
  assert.equal(polls(), 13);
});

test("an unaccepted reply, passive view, failure or legacy command cannot defer presence", async () => {
  for (const [operation, replies, accept, snapshots] of [
    [{ Mission: "Skip" }, [turnReply(8)], false],
    ["PvpStatus", [turnReply(7, 7)], true],
    [{ Mission: "Skip" }, [{ status: 400, body: "{}" }], false],
    [{ Mission: "Skip" }, [presenceReply(8)], true, true],
  ]) {
    const time = clock();
    const c = await connected(
      [...replies, presenceReply(7)],
      { clock: time },
      snapshots ? "" : undefined,
    );
    const session = c.module.warzoneOnline;
    const stop = c.online.trackPresence(() => session);
    await time.advance(20_000);
    c.files.set("/online/action.json", JSON.stringify(operation));
    await c.action();
    if (accept) session.revision = JSON.parse(c.files.get("/online/profile.json")).revision;
    await time.advance(5_000);
    assert.equal(c.requests.at(-1).path, "api/pvp/presence");
    stop();
  }
});

test("returning to a visible tab and reconnecting poll immediately despite recent activity", async () => {
  const time = clock();
  const c = await connected(
    [turnReply(8), new TypeError("offline"), presenceReply(9), presenceReply(9)],
    {
      clock: time,
    },
  );
  const session = c.module.warzoneOnline;
  const stop = c.online.trackPresence(() => session);
  await time.advance(20_000);
  assert.equal(await c.action(), 1);
  session.revision = 8;
  c.document.visibilityState = "hidden";
  c.document.dispatchEvent(new Event("visibilitychange"));
  await time.advance(5_000);
  assert.equal(c.requests.length, 1);
  c.document.visibilityState = "visible";
  c.document.dispatchEvent(new Event("visibilitychange"));
  await new Promise(setImmediate);
  assert.equal(c.requests.at(-1).path, "api/pvp/presence");
  c.window.dispatchEvent(new Event("online"));
  await new Promise(setImmediate);
  assert.equal(session.defence.revision, 9);
  stop();
  c.window.dispatchEvent(new Event("online"));
  assert.equal(c.requests.length, 4);
});

test("Tab highlights the nickname on the canvas and clears it on blur", () => {
  const c = client([]);
  const name = c.element("hud-nickname");
  name.hidden = false;
  name.matches = (selector) => selector === ":focus-visible";
  name.listeners.focus();
  name.listeners.pointerleave();
  assert.equal(c.window.WarzoneNicknameHovered, true);
  name.matches = () => false;
  name.listeners.blur();
  assert.equal(c.window.WarzoneNicknameHovered, false);
});

test("the public site opens a signed-in base and otherwise offers Telegram only", async () => {
  for (const signedIn of [false, true]) {
    const c = client([{ status: signedIn ? 200 : 401, body: '{"nickname":"Player"}' }]);
    assert.equal(c.requests.length, 0);
    c.element("open-pvp").listeners.click();
    await new Promise(setImmediate);
    assert.deepEqual(
      c.requests.map((r) => r.path),
      ["api/pvp/me"],
    );
    assert.equal(c.requests[0].credentials, "same-origin");
    assert.equal(c.requests[0].headers.Authorization, undefined);
    assert.equal(c.launches.length, Number(signedIn));
    assert.equal(c.element("pvp-panel").open, !signedIn);
    assert.equal(c.element("pvp-telegram-start").hidden, signedIn);
  }
});

test("an expired Telegram launch never enters a different signed-in session", async () => {
  const c = client([{ status: 401, body: '{"error":"Expired Telegram"}' }], {
    hash: "#tgWebAppData=expired",
    search: "?gift=newyear2027",
  });
  c.element("open-pvp").listeners.click();
  await new Promise(setImmediate);
  assert.equal(c.launches.length, 0);
  assert.equal(c.requests.length, 1);
  assert.equal(c.element("pvp-status").textContent, "Expired Telegram");
});

test("a Telegram code signs in on the website without an extra registration step", async () => {
  const c = client([
    { status: 401, body: "{}" },
    { status: 200, body: '{"challenge":"proof","url":"https://t.me/warzone_login_bot"}' },
    { status: 200, body: '{"signed_in":true}' },
    { status: 200, body: '{"nickname":"Player"}' },
  ]);
  c.element("open-pvp").listeners.click();
  await new Promise(setImmediate);
  c.element("pvp-start-telegram").listeners.click();
  await new Promise(setImmediate);
  c.element("pvp-code").value = "123456";
  c.element("pvp-code-form").listeners.submit({ preventDefault() {} });
  await new Promise(setImmediate);
  assert.deepEqual(
    c.requests.map((r) => r.path),
    ["api/pvp/me", "api/pvp/telegram/start", "api/pvp/telegram/verify", "api/pvp/me"],
  );
  assert.deepEqual(JSON.parse(c.requests[2].body), { challenge: "proof", code: "123456" });
  assert.equal(c.launches.length, 1);
  assert.equal(c.element("pvp-code").value, "");
});

test("only a test API offers the seasonal gift, then stages the signed-in profile", async () => {
  const snapshot = '{"revision":8,"award":{"new_year":true}}';
  const c = client([
    { status: 200, body: "{}" },
    { status: 200, body: "{}", testSite: "1" },
    { status: 200, body: '{"queued":true}' },
    { status: 200, body: snapshot },
  ]);
  await c.online.api("profile?playing=true");
  assert.equal(c.element("test-gift").hidden, true);
  await c.online.api("profile?playing=true");
  assert.equal(c.element("test-gift").hidden, false);
  const session = c.module.warzoneOnline;
  assert.equal(await c.online.testGift(session), true);
  assert.equal(c.requests[2].path, "api/pvp/test/gift");
  assert.equal(c.requests[2].body, "{}");
  assert.equal(session.revision, 7);
  assert.equal(session.defence.body, snapshot);
});
