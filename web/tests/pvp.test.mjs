import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";

const source = await readFile(new URL("../pvp.js", import.meta.url), "utf8");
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
        removeAttribute() {},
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
  vm.runInNewContext(source, {
    window,
    document: Object.assign(new EventTarget(), {
      baseURI: "https://game.example/",
      visibilityState: "visible",
      getElementById: element,
      querySelector: element,
    }),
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
    setInterval(callback) {
      options.interval = callback;
      return 1;
    },
    clearInterval() {},
    AbortController,
    setTimeout,
    clearTimeout,
    TypeError,
    Date,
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
  return { online: window.WarzoneOnline, requests, module, files, diagnostics, element, launches };
}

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
  const body = '{ "protocol": 1, "from_revision": 7, "revision": 8, "delta": {} }';
  const c = client([{ status: 200, body }]);
  assert.equal(await c.online.action(c.module), 1);
  const { command_id, ...operation } = JSON.parse(c.requests[0].body);
  assert.match(command_id, /^[0-9a-f]{32}$/);
  assert.deepEqual(operation, {
    revision: 7,
    operation: { ToggleAudio: "playSound" },
    delta: 1,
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
  const body = '{"protocol":1,"from_revision":7,"revision":8,"delta":{}}';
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
      { revision: 7, operation: { ToggleAudio: "playSound" }, delta: 1 },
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
  const options = {};
  const c = client(
    [7, 8, 8, 8, 9, 9].map((revision) => ({
      status: 200,
      body: JSON.stringify({ revision }),
    })),
    options,
  );
  const session = c.module.warzoneOnline;
  const stop = c.online.trackPresence(() => session);
  await options.interval();
  assert.equal(session.defence, undefined);
  await options.interval();
  assert.equal(session.revision, 7);
  assert.equal(session.defence.revision, 8);
  await options.interval();
  assert.equal(c.requests.length, 4);
  const refresh = options.interval();
  session.revision = 10;
  delete session.defence;
  await refresh;
  assert.equal(session.defence, undefined);
  stop();
});
