import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";

const source = await readFile(new URL("../pvp.js", import.meta.url), "utf8");
const accounts = await readFile(new URL("../accounts.js", import.meta.url), "utf8");
const bridge = await readFile(new URL("../bridge.c", import.meta.url), "utf8");

function onlineClock(module, time) {
  const bind = (name, args = "") => {
    const start = bridge.indexOf(`, wz_${name}, `);
    assert.notEqual(start, -1);
    const body = bridge.slice(bridge.indexOf("{", start), bridge.indexOf("\n});", start) + 2);
    return vm.runInNewContext(`(${args}) => ${body}`, { Module: module, ...time.globals });
  };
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
        close() {
          this.open = false;
          this.listeners.close?.();
        },
      });
    return elements.get(id);
  };
  const window = new EventTarget();
  window.WarzoneUpdate = options.updates;
  window.open = options.open || (() => null);
  const launches = [];
  window.WarzoneLaunch = () => launches.push(true);
  if (options.hash) window.location = { hash: options.hash };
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
    getElementById: element,
    querySelector: element,
  });
  if (options.accountPage) {
    document.currentScript = { dataset: { bridge: "/sdk" } };
    document.createElement = () => ({});
    document.head = { append() {} };
    vm.runInNewContext(accounts, {
      document,
      window,
      location: new URL(options.accountPage),
      URL,
      URLSearchParams,
      clearTimeout,
      setTimeout,
      Date,
    });
  }
  vm.runInNewContext(source, {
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
            name === "X-Request-Id"
              ? response.requestId || null
              : name === "X-Warzone-Raid-Draft"
                ? response.drafts || null
                : response.contentType || "application/json",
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
  input.value = "bad!";
  await submit();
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
    check_existing: true,
  });
  assert.equal(c.element("pvp-panel").open, false);
  assert.deepEqual(c.launches, [true]);
  assert.equal(c.element("pvp-code-form").hidden, true);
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

test("request opts into deltas and stages the exact response until Rust acknowledges it", async () => {
  const body = '{ "protocol": 2, "from_revision": 7, "revision": 8, "delta": {} }';
  const c = client([{ status: 200, body }]);
  assert.equal(await c.online.action(c.module), 1);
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
  const c = client([
    { status: 409, body: '{"error":"stale revision"}' },
    { status: 200, body: snapshot },
  ]);
  assert.equal(await c.online.action(c.module), -1);
  assert.deepEqual(
    c.requests.map((r) => r.method),
    ["POST", "GET"],
  );
  assert.equal(c.files.get("/online/recovery.json"), snapshot);
  assert.equal(c.module.warzoneOnline.revision, 7);
});

test("a lost reply retries the same command exactly once before using a snapshot", async () => {
  const snapshot = '{"revision":8,"state":{"resources":{"iron":42}}}';
  const c = client([
    new TypeError("lost reply"),
    new TypeError("lost retry"),
    { status: 200, body: snapshot },
  ]);
  assert.equal(await c.online.action(c.module), -1);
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
  const c = client([new TypeError("lost reply"), { status: 200, body }]);
  assert.equal(await c.online.action(c.module), 1);
  assert.deepEqual(
    c.requests.map((r) => r.method),
    ["POST", "POST"],
  );
  assert.equal(c.requests[0].body, c.requests[1].body);
  assert.equal(c.files.get("/online/profile.json"), body);
});

test("a rejected game operation keeps the replica and does not fetch or replay", async () => {
  const c = client([{ status: 400, body: '{"error":"occupied cell"}' }]);
  assert.equal(await c.online.action(c.module), -1);
  assert.equal(c.requests.length, 1);
  assert.equal(c.files.get("/online/error.txt"), "occupied cell");
  assert.equal(c.files.has("/online/recovery.json"), false);
});

test("an energy rejection refreshes the authoritative energy without replaying the action", async () => {
  const body = '{"revision":8,"state":{"systems":{"preferences":{"energyTime":1234}}}}';
  const c = client([
    { status: 400, body: '{"error":"Недостаточно энергии"}' },
    { status: 200, body },
  ]);
  assert.equal(await c.online.action(c.module), -1);
  assert.deepEqual(
    c.requests.map((r) => r.method),
    ["POST", "GET"],
  );
  assert.equal(c.files.get("/online/recovery.json"), body);
  assert.equal(c.files.get("/online/error.txt"), "Недостаточно энергии");
});

const legacyDeltaRejection = {
  status: 422,
  contentType: "text/plain; charset=utf-8",
  body: "Failed to deserialize the JSON body into the target type: delta: unknown field `delta`, expected `revision` or `operation` at line 1 column 68",
};

test("an explicit old-API delta rejection negotiates legacy requests once per session", async () => {
  const body = '{"revision":8,"state":{}}';
  const c = client([legacyDeltaRejection, { status: 200, body }, { status: 200, body }]);
  assert.equal(await c.online.action(c.module), 1);
  assert.equal(c.files.get("/online/profile.json"), body);
  assert.equal(c.files.has("/online/recovery.json"), false);
  assert.equal(c.module.warzoneOnline.revision, 7);
  assert.equal(await c.online.action(c.module), 1);
  assert.deepEqual(
    c.requests.map((r) => {
      const body = JSON.parse(r.body);
      delete body.command_id;
      return body;
    }),
    [
      { revision: 7, operation: { ToggleAudio: "playSound" }, delta: 2 },
      { revision: 7, operation: { ToggleAudio: "playSound" } },
      { revision: 7, operation: { ToggleAudio: "playSound" } },
    ],
  );
});

test("losing a legacy reply after negotiation refreshes state without a third POST", async () => {
  const snapshot = '{"revision":8,"state":{}}';
  const c = client([
    legacyDeltaRejection,
    new TypeError("lost legacy reply after commit"),
    { status: 200, body: snapshot },
  ]);
  assert.equal(await c.online.action(c.module), -1);
  assert.deepEqual(
    c.requests.map((r) => r.method),
    ["POST", "POST", "GET"],
  );
  assert.equal(c.files.get("/online/recovery.json"), snapshot);
  assert.match(c.files.get("/online/error.txt"), /Проверь результат/);
});

test("a busy profile does not retry, but a lost command followed by a busy retry needs a snapshot", async () => {
  const busy = { status: 423, body: '{"error":"Profile busy"}' };
  const first = client([busy]);
  assert.equal(await first.online.action(first.module), -1);
  assert.equal(first.requests.length, 1);
  assert.equal(first.files.get("/online/error.txt"), "Profile busy");
  assert.equal(first.files.has("/online/recovery.json"), false);
  assert.equal(first.module.warzoneOnline.revision, 7);

  const body = '{"revision":8,"state":{}}';
  const retry = client([new TypeError("lost reply"), busy, { status: 200, body }]);
  assert.equal(await retry.online.action(retry.module), -1);
  assert.deepEqual(
    retry.requests.map((r) => r.method),
    ["POST", "POST", "GET"],
  );
  assert.equal(retry.requests[0].body, retry.requests[1].body);
  assert.equal(retry.files.get("/online/recovery.json"), body);
});

test("other 422 responses are rejections, never lost replies or legacy negotiations", async () => {
  for (const response of [
    { status: 422, contentType: "text/plain", body: "Invalid speedup argument" },
    { status: 422, body: '{"error":"delta: unknown field `delta`"}' },
  ]) {
    const c = client([response]);
    assert.equal(await c.online.action(c.module), -1);
    assert.equal(c.requests.length, 1);
    assert.equal(c.files.has("/online/recovery.json"), false);
    assert.doesNotMatch(c.files.get("/online/error.txt"), /Ответ на действие потерян/);
  }
});

test("a failed snapshot does not turn an uncertain command into another POST", async () => {
  const c = client([
    new TypeError("lost reply"),
    new TypeError("lost retry"),
    { status: 503, body: '{"error":"unavailable"}' },
  ]);
  assert.equal(await c.online.action(c.module), -1);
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
  assert.equal(await c.online.action(c.module), -1);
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
  const c = client([turnReply(8), presenceReply(9), { status: 200, body: defence }], {
    clock: time,
  });
  const server = onlineClock(c.module, time);
  const session = c.module.warzoneOnline;
  const stop = c.online.trackPresence(() => session);
  await time.advance(5000);
  assert.equal(await c.online.action(c.module), 1);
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
  const c = client([{ status: 200, body }, turnReply(8)], { clock: time });
  const server = onlineClock(c.module, time);
  c.module.warzoneOnline.clockOffset = 100_000;
  const pending = c.online.action(c.module);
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
    const c = client(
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
      assert.equal(await c.online.action(c.module), -1);
    } else {
      assert.equal(await c.online.action(c.module), 1);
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
  const c = client(responses, { clock: time });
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
    assert.equal(await c.online.action(c.module), 1);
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
  for (const [operation, replies, accept] of [
    [{ Mission: "Skip" }, [turnReply(8)], false],
    ["PvpStatus", [turnReply(7, 7)], true],
    [{ Mission: "Skip" }, [{ status: 400, body: "{}" }], false],
    [{ Mission: "Skip" }, [legacyDeltaRejection, presenceReply(8)], true],
  ]) {
    const time = clock();
    const c = client([...replies, presenceReply(7)], { clock: time });
    const session = c.module.warzoneOnline;
    const stop = c.online.trackPresence(() => session);
    await time.advance(20_000);
    c.files.set("/online/action.json", JSON.stringify(operation));
    await c.online.action(c.module);
    if (accept) session.revision = JSON.parse(c.files.get("/online/profile.json")).revision;
    await time.advance(5_000);
    assert.equal(c.requests.at(-1).path, "api/pvp/presence");
    stop();
  }
});

test("returning to a visible tab and reconnecting poll immediately despite recent activity", async () => {
  const time = clock();
  const c = client([turnReply(8), new TypeError("offline"), presenceReply(9), presenceReply(9)], {
    clock: time,
  });
  const session = c.module.warzoneOnline;
  const stop = c.online.trackPresence(() => session);
  await time.advance(20_000);
  assert.equal(await c.online.action(c.module), 1);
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

const launchPage = "https://game.example/?vk_app_id=1&vk_user_id=2&sign=demo";
const ok = (data) => ({ status: 200, body: JSON.stringify(data) });
const tick = () => new Promise(setImmediate);
const advance = async (c) => {
  c.element("account-form").listeners.submit({ preventDefault() {} });
  await tick();
};

test("a VK launch never forwards a browser cookie, creates a base implicitly or accepts just a link code", async () => {
  const c = client(
    [
      ok({ state: "choose", ticket: "test", vk_id: "2" }),
      ok({ state: "pending", nickname: "Test" }),
      ok({ state: "signed_in", token: "vk_example" }),
      ok({ nickname: "Test", vk_enabled: true, vk_linked: true, telegram_linked: true }),
    ],
    { accountPage: launchPage },
  );
  c.element("open-pvp").listeners.click();
  await tick();
  assert.equal(c.requests.length, 1);
  assert.equal(c.requests[0].path, "api/pvp/vk/launch");
  assert.equal(c.element("account-code").hidden, false);
  c.element("account-code").value = "aa123-4B567";
  await advance(c);
  assert.equal(c.requests[1].path, "api/pvp/vk/claim");
  assert.equal(JSON.parse(c.requests[1].body).code, "AA1234B567");
  assert.equal(c.launches.length, 0);
  assert.equal(c.element("account-next").hidden, true);
  c.document.dispatchEvent(new Event("visibilitychange"));
  await tick();
  assert.equal(c.launches.length, 0);
  assert.equal(c.requests.length, 3);
  assert.equal(c.element("account-heading").textContent, "База привязана");
  assert.equal(c.element("account-next").textContent, "Играть");
  await advance(c);
  assert.deepEqual(
    c.requests.map((x) => x.path.split("/").at(-1)),
    ["launch", "claim", "poll", "me"],
  );
  assert.ok(c.requests.every((x) => x.credentials === "omit"));
  assert.equal(c.requests.at(-1).headers.Authorization, "Bearer vk_example");
  assert.equal(c.launches.length, 1);
  assert.equal(c.element("account-code").value, "");
  assert.equal(c.element("manage-accounts").hidden, false);
});

test("cancel the code on the issuing device and confirm the exact VK account", async () => {
  const c = client(
    [
      ok({ code: "AABBCCDDEE" }),
      ok({ enabled: true, app_id: "321" }),
      ok({ state: "idle" }),
      ok({ code: "EE000EE000" }),
      ok({ enabled: true, app_id: "321" }),
      ok({ state: "confirm", vk_id: "31" }),
      ok({ state: "linked" }),
      ok({ telegram_linked: true, vk_linked: true, vk_enabled: true, binding: "verified" }),
    ],
    { accountPage: "https://game.example/" },
  );
  c.window.WarzoneAccounts.profile({ telegram_linked: true, vk_enabled: true });
  const open = () => c.element("account-vk-action").listeners.click();
  open();
  await tick();
  assert.equal(c.element("account-key").textContent, "AABBC-CDDEE");
  const openVk = c.element("account-open-vk");
  assert.equal(openVk.hidden, false);
  assert.equal(openVk.href, "https://vk.com/app321");
  assert.equal(c.element("account-next").hidden, true);
  assert.equal(c.element("account-alt").hidden, true);
  c.element("account-dialog").close();
  await tick();
  assert.equal(c.requests[2].path, "api/pvp/vk/link/cancel");
  open();
  await tick();
  c.document.dispatchEvent(new Event("visibilitychange"));
  await tick();
  assert.equal(openVk.hidden, true);
  assert.equal(c.element("account-heading").textContent, "VK ID 31");
  await advance(c);
  assert.equal(c.requests[6].path, "api/pvp/vk/link/confirm");
  assert.deepEqual(JSON.parse(c.requests[6].body), { vk_id: "31", code: "EE000EE000" });
  assert.equal(c.element("account-dialog").open, false);
  assert.equal(c.requests.length, 8);
  assert.equal(c.element("account-vk-action").textContent, "Отвязать");
});

test("a missing or invalid VK link leaves the manual code and status check available", async () => {
  for (const config of [ok({ enabled: true, app_id: "1?code=leak" }), new Error("offline")]) {
    const c = client([ok({ code: "AABBCCDDEE" }), config, ok({ state: "idle" })], {
      accountPage: "https://game.example/",
    });
    c.window.WarzoneAccounts.profile({ telegram_linked: true, vk_enabled: true });
    c.element("account-vk-action").listeners.click();
    await tick();
    assert.equal(c.element("account-open-vk").hidden, true);
    assert.equal(c.element("account-key").textContent, "AABBC-CDDEE");
    c.document.dispatchEvent(new Event("visibilitychange"));
    await tick();
    assert.equal(c.element("account-heading").textContent, "Код истёк");
    assert.equal(c.element("account-key").hidden, true);
    c.element("account-dialog").close();
  }
});

test("linking only offers a manual retry if automatic status checks fail", async () => {
  const c = client(
    [
      ok({ code: "AABBCCDDEE" }),
      ok({ enabled: true, app_id: "321" }),
      new Error("offline"),
      ok({ state: "waiting" }),
      ok({ state: "linked" }),
      ok({ vk_enabled: true, vk_linked: true, telegram_linked: true }),
    ],
    { accountPage: "https://game.example/" },
  );
  c.window.WarzoneAccounts.profile({ telegram_linked: true, vk_enabled: true });
  c.element("account-vk-action").listeners.click();
  await tick();
  c.document.dispatchEvent(new Event("visibilitychange"));
  await tick();
  assert.equal(c.element("account-next").hidden, false);
  assert.equal(c.element("account-next").textContent, "Повторить");
  await advance(c);
  assert.equal(c.element("account-next").hidden, true);
  assert.equal(c.element("account-message").hidden, true);
  c.document.dispatchEvent(new Event("visibilitychange"));
  await tick();
  assert.equal(c.element("account-dialog").open, false);
  assert.equal(c.element("account-vk-action").textContent, "Отвязать");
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

test("an invalid VK launch never falls back to the Telegram player", async () => {
  const c = client([{ status: 401, body: JSON.stringify({ error: "Expired" }) }], {
    accountPage: launchPage,
  });
  c.element("open-pvp").listeners.click();
  await tick();
  assert.equal(c.launches.length, 0);
  assert.equal(c.requests.length, 1);
  assert.equal(c.element("account-message").textContent, "Expired");
});

test("a new VK base requires explicit creation with an empty link code", async () => {
  const c = client(
    [
      ok({ state: "choose", ticket: "test" }),
      ok({ state: "signed_in", token: "vk_new" }),
      ok({ nickname: null, vk_enabled: true, vk_linked: true }),
    ],
    { accountPage: launchPage },
  );
  c.element("open-pvp").listeners.click();
  await tick();
  c.element("account-code").value = "ABCDE-ABCDE";
  c.element("account-alt").listeners.click();
  await tick();
  assert.equal(c.requests.length, 1);
  c.element("account-code").value = "";
  c.element("account-alt").listeners.click();
  await tick();
  assert.equal(c.requests[1].path, "api/pvp/vk/create");
  assert.equal(c.launches.length, 1);
});

test("the public site only offers VK after Play for a signed-out user with a configured provider", async () => {
  for (const [config, expectButton] of [
    [ok({ enabled: true, app_id: "321" }), true],
    [ok({ enabled: false, app_id: null }), false],
    [ok({ enabled: true, app_id: "invalid" }), false],
    [new TypeError("disconnected"), false],
  ]) {
    const c = client([{ status: 401, body: "{}" }, config], {
      accountPage: "https://game.example/",
    });
    assert.equal(c.requests.length, 0);
    c.element("open-pvp").listeners.click();
    await tick();
    assert.deepEqual(
      c.requests.map((r) => r.path),
      ["api/pvp/me", "api/pvp/vk/config"],
    );
    assert.equal(c.element("pvp-telegram-start").hidden, false);
    assert.equal(c.element("open-vk").hidden, !expectButton);
    if (expectButton) assert.equal(c.element("open-vk").href, "https://vk.com/app321");
  }
});

test("signed browser and VK sessions open their own bases without a choice of provider", async () => {
  for (const embedded of [false, true]) {
    const c = client(
      [
        ...(embedded ? [ok({ state: "signed_in", token: "browser_test" })] : []),
        ok({ nickname: "Commander", vk_enabled: true, telegram_linked: true, vk_linked: true }),
      ],
      { accountPage: embedded ? launchPage : "https://game.example/" },
    );
    c.element("open-pvp").listeners.click();
    await tick();
    assert.equal(c.launches.length, 1);
    assert.equal(c.element("pvp-panel").open, false);
    assert.equal(c.element("open-vk").hidden, true);
    assert.equal(c.requests.at(-1).path, "api/pvp/me");
    assert.equal(c.requests.length, embedded ? 2 : 1);
  }
});

test("an expired Telegram launch never enters a different signed-in session or offers VK", async () => {
  const c = client(
    [{ status: 401, body: '{"error":"Expired Telegram"}' }, ok({ nickname: "Different player" })],
    { accountPage: "https://game.example/", hash: "#tgWebAppData=expired" },
  );
  c.element("open-pvp").listeners.click();
  await tick();
  assert.equal(c.launches.length, 0);
  assert.equal(c.requests.length, 1);
  assert.equal(c.element("open-vk").hidden, true);
  assert.equal(c.element("pvp-status").textContent, "Expired Telegram");
});

test("settings preserve the active login and only unlink the displayed pair after confirmation", async () => {
  for (const embedded of [false, true]) {
    const c = client(
      [
        ...(embedded ? [ok({ state: "signed_in", token: "vk_example" })] : []),
        ok({ state: "unlinked" }),
      ],
      { accountPage: embedded ? launchPage : "https://game.example/" },
    );
    const active = embedded ? "vk" : "tg";
    const removable = embedded ? "tg" : "vk";
    c.window.WarzoneAccounts.profile({
      telegram_linked: true,
      vk_linked: true,
      vk_enabled: true,
      binding: "pair-one",
      nickname: "Commander",
    });
    assert.equal(c.element(`account-${active}-action`).hidden, true);
    const other = c.element(`account-${removable}-action`);
    assert.equal(other.textContent, "Отвязать");
    other.listeners.click();
    assert.equal(c.element("account-dialog").open, true);
    c.element("account-alt").listeners.click();
    await tick();
    assert.equal(c.requests.length, Number(embedded));
    other.listeners.click();
    await advance(c);
    assert.equal(c.requests.at(-1).path, "api/pvp/vk/link/remove");
    assert.deepEqual(JSON.parse(c.requests.at(-1).body), {
      provider: removable,
      binding: "pair-one",
    });
    assert.equal(other.textContent, "Привязать");
    assert.equal(c.element("account-dialog").open, false);
    assert.equal(c.element(`account-${active}-state`).textContent, "Текущий вход");
  }
});

test("a fresh Telegram launch can open an existing VK base without auto-creating one", async () => {
  const c = client(
    [
      ok({ state: "choose" }),
      ok({ signed_in: true }),
      ok({ nickname: "Linked", vk_enabled: true, vk_linked: true, telegram_linked: true }),
    ],
    { accountPage: "https://game.example/", hash: "#tgWebAppData=test" },
  );
  c.element("open-pvp").listeners.click();
  await tick();
  assert.equal(c.element("pvp-new-telegram").hidden, false);
  assert.equal(c.launches.length, 0);
  c.element("pvp-check-telegram").listeners.click({});
  await tick();
  assert.equal(c.launches.length, 1);
  assert.ok(c.requests.slice(0, 2).every((r) => JSON.parse(r.body).check_existing === true));
});

test("a browser login requiring Telegram registration keeps its code until an explicit decision", async () => {
  const c = client([
    { status: 401, body: "{}" },
    ok({ challenge: "demo", url: "https://t.me/warzone_login_bot" }),
    ok({ state: "choose" }),
    ok({ signed_in: true }),
    ok({ nickname: null, telegram_linked: true }),
  ]);
  c.element("open-pvp").listeners.click();
  await tick();
  c.element("pvp-start-telegram").listeners.click();
  await tick();
  c.element("pvp-code").value = "123456";
  c.element("pvp-code-form").listeners.submit({ preventDefault() {} });
  await tick();
  assert.equal(c.element("pvp-new-telegram").hidden, false);
  assert.equal(c.launches.length, 0);
  c.element("pvp-create-telegram").listeners.click({});
  await tick();
  assert.equal(c.launches.length, 1);
  assert.deepEqual(JSON.parse(c.requests.at(-2).body), {
    challenge: "demo",
    code: "123456",
    check_existing: false,
  });
  assert.equal(c.element("pvp-code").value, "");
});
