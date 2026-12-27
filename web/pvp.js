(() => {
  const get = (id) => document.getElementById(id);
  const panel = get("pvp-panel");
  const title = get("pvp-title");
  const openTelegram = get("pvp-start-telegram");
  const telegramStart = get("pvp-telegram-start");
  const telegramLink = get("pvp-telegram-link");
  const codeForm = get("pvp-code-form");
  const codeMessage = get("pvp-code-status");
  let challenge;
  let awaitingTelegramReturn = false;
  const codeInput = get("pvp-code");
  let needsTelegram = false;
  const message = get("pvp-status");
  let busy = false;

  function newRequestId() {
    return (
      globalThis.crypto?.randomUUID?.().replaceAll("-", "") ||
      "x".repeat(32).replace(/x/g, () => Math.floor(Math.random() * 16).toString(16))
    );
  }

  const updates = window.WarzoneUpdate;
  const energyCode = "insufficient_energy";
  // Only opt into fields advertised for this session. With no header, send
  // a single snapshot command. A validation error never negotiates a retry.
  let profileFeatures = new Set();

  async function api(path, data) {
    return (await fetchReply(path, data)).body;
  }
  function fetchReply(path, data, retryCommand = false) {
    const send = () => sendRequest(path, data, retryCommand);
    return updates
      ? updates.request(
          send,
          path === "profile/action" ||
            path === "nickname" ||
            path === "test/gift" ||
            path === "gift",
        )
      : send();
  }

  // Error text is optional. A truncated proxy response must not make an HTTP
  // rejection look like a network failure or change the command retry policy.
  function responseError(status, body) {
    let result;
    if (body) {
      try {
        result = JSON.parse(body);
      } catch {}
    }
    const message = typeof result?.error === "string" && result.error;
    const error = Error(
      message ||
        (status === 422 ? WarzoneLocale.text("api_format") : WarzoneLocale.text("api_unavailable")),
    );
    error.status = status;
    error.code = result?.code;
    return error;
  }

  async function sendRequest(path, data, retryCommand) {
    const profileRead = data === undefined && /^profile(?:\?|$)/.test(path);
    const needsProfile = profileRead || path === "profile/action";
    const startupProfile = data === undefined && path === "profile?playing=true";
    const started = Date.now();
    const attempts = startupProfile || retryCommand ? 2 : 1;
    for (let attempt = 0; attempt < attempts; attempt++) {
      if (attempt && updates?.blocked)
        throw Object.assign(Error(WarzoneLocale.text("update_required")), { status: 426 });
      const requestId = newRequestId();
      let responseStatus = null;
      let serverRequestId = null;
      let failurePhase = "request";
      const resourceStarted = globalThis.performance?.now?.();
      const controller = new AbortController();
      const timeout = setTimeout(() => controller.abort(), startupProfile ? 30000 : 15000);
      try {
        const response = await fetch(`api/pvp/${path}`, {
          credentials: "same-origin",
          method: data === undefined ? "GET" : "POST",
          headers: {
            "X-Warzone-Request-Id": requestId,
            "X-Warzone-Land-Pricing": "2",
            "X-Warzone-Build": updates?.build || "",
            ...(data === undefined ? {} : { "Content-Type": "application/json" }),
          },
          body: data,
          cache: "no-store",
          priority: startupProfile ? "high" : "auto",
          signal: controller.signal,
        });
        responseStatus = response.status;
        updates?.observe(response);
        const reference = response.headers.get("X-Request-Id");
        if (/^[a-f0-9-]{32,36}$/.test(reference || "")) serverRequestId = reference;
        if (response.status === 204 && !needsProfile) return { body: "" };
        failurePhase = "body";
        const body = response.status === 204 ? "" : await response.text();
        failurePhase = "response";
        const json =
          response.headers.get("Content-Type")?.split(";")[0].trim().toLowerCase() ===
          "application/json";
        if (!response.ok || !json || (needsProfile && (response.status !== 200 || !body)))
          throw responseError(response.status, !response.ok && json ? body : "");
        if (startupProfile) {
          const features = response.headers.get("X-Warzone-Profile-Features");
          profileFeatures = new Set((features || "").split(",").map((s) => s.trim()));
          get("test-gift").hidden = response.headers.get("X-Warzone-Test") !== "1";
          const drafts = response.headers.get("X-Warzone-Raid-Draft");
          window.WarzoneOnline.raidDraftAvailable = drafts === "1" || drafts === "2";
          window.WarzoneOnline.missionDraftAvailable = drafts === "2";
        }
        // A retried command may replay a saved response with the original now_ms.
        // Accept its revision without using it to resynchronise the clock.
        return { body, receivedAt: retryCommand && attempt ? undefined : Date.now() };
      } catch (cause) {
        const error =
          failurePhase === "body" && responseStatus >= 400 ? responseError(responseStatus) : cause;
        const transport =
          failurePhase !== "response" &&
          (error instanceof TypeError || error.name === "AbortError");
        if (attempt + 1 < attempts && (transport || (retryCommand && error.status >= 500)))
          continue;
        const failure = transport
          ? Error(
              error.name === "AbortError"
                ? WarzoneLocale.text("api_timeout")
                : WarzoneLocale.text("api_disconnected"),
            )
          : error;
        // A refusal of a retry says nothing about the first attempt.
        failure.uncertainRetry = retryCommand && attempt > 0;
        if (profileRead)
          failure.message = WarzoneLocale.text("profile_error", { message: failure.message });
        // Preserve useful diagnostics without logging cookies, identity or body.
        failure.apiPath = path.split("?")[0];
        failure.requestMethod = data === undefined ? "GET" : "POST";
        failure.elapsedMs = Date.now() - started;
        failure.requestId = requestId;
        failure.serverRequestId = serverRequestId;
        failure.responseStatus = responseStatus;
        failure.failurePhase = failurePhase;
        failure.errorType =
          error.name === "AbortError"
            ? "AbortError"
            : error instanceof TypeError
              ? "TypeError"
              : error.status
                ? "HTTPError"
                : "ResponseError";
        failure.occurredAt = new Date().toISOString();
        // Performance entries may be absent for failed/suspended requests.
        // Never collect URLs, query strings, headers, bodies or raw errors.
        let connectionProtocol = "unknown";
        try {
          const url = new URL(`api/pvp/${path}`, document.baseURI).href;
          const entry = globalThis.performance
            ?.getEntriesByName(url, "resource")
            .filter((entry) => entry.startTime >= resourceStarted)
            .at(-1);
          if (["h2", "h3", "http/1.1"].includes(entry?.nextHopProtocol))
            connectionProtocol = entry.nextHopProtocol;
        } catch {}
        failure.connectionProtocol = connectionProtocol;
        if (!(failure.apiPath === "me" && failure.status === 401)) {
          const diagnostic = Object.fromEntries(
            [
              "apiPath",
              "requestMethod",
              "elapsedMs",
              "requestId",
              "serverRequestId",
              "responseStatus",
              "failurePhase",
              "errorType",
              "occurredAt",
              "connectionProtocol",
            ].map((key) => [key, failure[key]]),
          );
          window.WarzoneOnline.lastFailure = diagnostic;
          globalThis.console?.warn("Warzone API failure", diagnostic);
        }
        throw failure;
      } finally {
        clearTimeout(timeout);
      }
    }
  }
  const presenceInterval = 25_000;
  const lastCommand = new WeakMap();
  async function action(module, deltaProtocol) {
    const session = module.warzoneOnline;
    const started = Date.now();
    lastCommand.delete(session);
    delete session.replyReceivedAt;
    try {
      const operation = JSON.parse(module.FS.readFile("/online/action.json", { encoding: "utf8" }));
      const request = { revision: session.revision, operation };
      // Older WASM bridges pass no protocol. Their snapshot reader still works.
      if (
        Number.isSafeInteger(deltaProtocol) &&
        deltaProtocol > 0 &&
        profileFeatures.has(`delta=${deltaProtocol}`)
      ) {
        request.delta = deltaProtocol;
        if (profileFeatures.has("command_id")) request.command_id = newRequestId();
      }
      const reply = await fetchReply(
        "profile/action",
        JSON.stringify(request),
        !!request.command_id,
      );
      if (operation === "FriendsList" && !player.baseCode)
        player.baseCode = JSON.parse(reply.body).friends?.own_code || "";
      // Rust applies the delta to its separate authoritative replica and only
      // then acknowledges revision/clock. No full profile JSON rewrite in JS.
      module.warzoneReplyReady = globalThis.performance?.now?.();
      module.FS.writeFile("/online/profile.json", reply.body);
      session.replyReceivedAt = reply.receivedAt;
      // Only a committed change advances the replica by one. The timer checks
      // Rust's acknowledgement instead of decoding this potentially large reply.
      if (request.command_id) lastCommand.set(session, { started, revision: request.revision + 1 });
      return 1;
    } catch (error) {
      // A stale revision or a connection that stayed down after retry needs a snapshot.
      const energyRejected = error.status === 400 && error.code === energyCode;
      if (
        energyRejected ||
        error.uncertainRetry ||
        !error.status ||
        (error.status >= 200 && error.status < 300) ||
        error.status === 408 ||
        error.status === 409 ||
        error.status >= 500
      ) {
        try {
          const recovered = await snapshot(module, "/online/recovery.json");
          if (recovered === 1 && !energyRejected) {
            error.message =
              error.status === 409
                ? WarzoneLocale.text("profile_updated")
                : WarzoneLocale.text("action_lost");
          } else if (recovered !== 1 && error.status !== 409 && !energyRejected) {
            error.message = WarzoneLocale.text("action_pending");
          }
        } catch {}
      }
      // Never let untyped server text impersonate the Rust recovery token.
      const display =
        error.message === energyCode ? WarzoneLocale.text("api_format") : error.message;
      try {
        module.FS.writeFile("/online/error.txt", display);
      } catch {
        // -3 asks Rust to show its fallback without reading an old diagnostic.
        return energyRejected ? -2 : -3;
      }
      return energyRejected ? -2 : -1;
    }
  }
  async function snapshot(module, path = "/online/snapshot.json") {
    delete module.warzoneOnline.replyReceivedAt;
    try {
      const { body, receivedAt } = await fetchReply("profile");
      module.FS.writeFile(path, body);
      module.warzoneOnline.replyReceivedAt = receivedAt;
      return 1;
    } catch {
      return -1;
    }
  }
  // Rust consumes the newest full snapshot on the idle home map, after
  // any pending action. Never advance the local revision from this request.
  async function stageProfile(session) {
    const { body, receivedAt } = await fetchReply("profile");
    const fresh = JSON.parse(body);
    if (fresh.revision > Math.max(session.revision, session.defence?.revision ?? 0)) {
      session.defence = { revision: fresh.revision, body, receivedAt };
    }
    return fresh;
  }
  async function testGift(session) {
    await api("test/gift", "{}");
    const fresh = await stageProfile(session);
    return fresh.award?.new_year === true;
  }
  function trackPresence(getSession = () => null) {
    let pending = false;
    const refresh = async () => {
      if (pending || document.visibilityState !== "visible") return;
      pending = true;
      try {
        const reply = await api("presence", "null");
        const session = getSession();
        if (!reply || !session) return;
        const { revision } = JSON.parse(reply);
        if (!(revision > Math.max(session.revision, session.defence?.revision ?? 0))) return;
        // Don't change the command revision until Rust accepts this snapshot.
        await stageProfile(session);
      } catch {
        // Let the server expire the lease if the connection stays unavailable.
      } finally {
        pending = false;
      }
    };
    // A committed action also renews presence and checks the profile revision.
    // Count from dispatch, even on a retry. Passive reads, failures and legacy
    // clients keep polling. Returning to the tab or reconnecting always polls.
    const tick = () => {
      const session = getSession();
      const command = lastCommand.get(session);
      if (command && command.revision === session.revision) {
        const age = Date.now() - command.started;
        if (age >= 0 && age < presenceInterval) {
          timer = setTimeout(tick, presenceInterval - age);
          return;
        }
      }
      timer = setTimeout(tick, presenceInterval);
      return refresh();
    };
    let timer = setTimeout(tick, presenceInterval);
    document.addEventListener("visibilitychange", refresh);
    window.addEventListener("online", refresh);
    return () => {
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", refresh);
      window.removeEventListener("online", refresh);
    };
  }
  const player = { nickname: "", baseCode: "" };
  async function loadPlayerCode(revision) {
    if (player.baseCode) return;
    try {
      // Older API builds expose the same base code in the read-only friends list.
      const reply = await api(
        "profile/action",
        JSON.stringify({ revision, operation: "FriendsList" }),
      );
      player.baseCode = JSON.parse(reply).friends?.own_code || "";
    } catch {
      // FriendsList can fill the code when the player next opens the list.
    }
  }
  window.WarzoneOnline = {
    api,
    action,
    snapshot,
    trackPresence,
    loadPlayerCode,
    testGift,
    profile: player,
  };

  // Telegram puts its signed launch data in the fragment. Reading it also
  // works when the external Web App SDK is unavailable.
  const launchHash = window.location?.hash;
  const telegramLaunch = launchHash && new URLSearchParams(launchHash.slice(1)).get("tgWebAppData");
  const initData = window.Telegram?.WebApp?.initData || telegramLaunch;
  // A Mini App can only claim through its signed launch. The website keeps its
  // pending link in this tab's URL through login, retries and required updates.
  const links = new URLSearchParams(window.location?.search).getAll("gift");
  let webGift =
    !initData && links.length === 1 && /^[a-zA-Z0-9_-]{1,512}$/.test(links[0]) ? links[0] : null;
  async function miniAppLogin(linkLegacy = false) {
    const reply = await api(
      "telegram/mini-app",
      JSON.stringify({ init_data: initData, link_legacy: linkLegacy }),
    );
    giftStatus(reply);
  }
  function giftStatus(reply) {
    // Older servers only returned the status of the original 2027 offer.
    const {
      new_year_gift: gift,
      new_year_min_level: level = 10,
      new_year_banknotes: amount = 100,
    } = JSON.parse(reply || "{}");
    // The award dialog appears in the game when the server delivers the gift.
    let reason;
    if (gift === "level") {
      reason = WarzoneLocale.text("gift_level", { level });
    } else if (gift === "expired") {
      reason = WarzoneLocale.text("gift_expired");
    } else if (gift === "received") {
      reason = WarzoneLocale.count("gift_received", amount);
    }
    if (reason) showGiftStatus(reason);
    return gift;
  }
  function showGiftStatus(reason) {
    const note = document.getElementById("gift-status");
    note.textContent = reason;
    note.hidden = false;
    setTimeout(() => {
      note.hidden = true;
    }, 7000);
  }
  async function claimWebGift(profile) {
    const reply = await api(
      "gift",
      JSON.stringify({ gift: webGift, base_code: profile.base_code }),
    );
    const outcome = giftStatus(reply);
    webGift = null;
    try {
      const url = new URL(window.location.href);
      url.searchParams.delete("gift");
      window.history.replaceState(window.history.state, "", url);
    } catch {
      // Some embedded browsers disable history changes. The claim is idempotent.
    }
    // Links often open in a second tab. Avoid starting another WASM runtime.
    // A profile read settles the reservation on the base, then the playing tab
    // picks up its revision on focus. Combat keeps the reservation pending.
    const locks = await window.navigator?.locks?.query?.().catch(() => null);
    if (!locks?.held?.some((lock) => lock.name === "warzone-save-main")) return false;
    if (outcome === "queued") {
      showGiftStatus(WarzoneLocale.text("gift_queued"));
      // Delivery will retry on the next base load even if this read fails.
      void api("profile").catch(() => {});
    }
    return true;
  }
  const telegramLogin = initData
    ? miniAppLogin().then(
        () => null,
        (error) => error,
      )
    : Promise.resolve(null);

  function status(text = "", error = false) {
    const activeMessage = codeForm.hidden ? message : codeMessage;
    for (const element of [message, codeMessage]) {
      element.textContent = element === activeMessage ? text : "";
      element.classList.toggle("error", element === activeMessage && error);
    }
  }

  async function run(task, button) {
    if (busy) return;
    busy = true;
    if (button) button.disabled = true;
    status();
    try {
      await task();
    } catch (error) {
      if (panel.open) status(error.message, true);
    } finally {
      busy = false;
      if (button) button.disabled = false;
    }
  }

  function view(mode) {
    awaitingTelegramReturn = false;
    telegramStart.hidden = mode !== "telegram";
    codeForm.hidden = mode !== "code";
    title.textContent =
      mode === "code" ? WarzoneLocale.text("telegram_code") : WarzoneLocale.text("login_title");
    status();
  }

  function play(profile) {
    player.baseCode = profile.base_code || "";
    player.nickname = profile.nickname || "";
    void window.WarzoneLaunch();
  }

  async function enter() {
    try {
      const profile = JSON.parse(await api("me"));
      if (!panel.open) return;
      needsTelegram = profile.needs_telegram;
      if (!needsTelegram) {
        if (webGift) {
          const alreadyPlaying = await claimWebGift(profile);
          if (!panel.open) return;
          if (alreadyPlaying) {
            panel.close();
            return;
          }
        }
        panel.close();
        play(profile);
        return;
      }
    } catch (error) {
      if (!panel.open) return;
      if (error.apiPath === "gift" && error.status !== 401) {
        panel.close();
        if (error.status !== 426) showGiftStatus(WarzoneLocale.text("gift_error"));
        return;
      }
      needsTelegram = false;
      get("pvp-link-profile").hidden = true;
      view("telegram");
      openTelegram.focus();
      if (error.status !== 401) throw error;
      return;
    }
    get("pvp-link-profile").hidden = !needsTelegram;
    view("telegram");
    openTelegram.focus();
  }

  get("open-pvp").addEventListener("click", () => {
    if (busy) return;
    window.WarzoneAudio?.init();
    view("checking");
    panel.returnValue = "";
    panel.showModal();
    title.focus();
    void run(async () => {
      status(WarzoneLocale.text("checking_login"));
      const loginError = await telegramLogin;
      if (!panel.open) return;
      if (loginError) {
        // A failed Telegram launch must not pick up a different browser session.
        needsTelegram = loginError.status === 409;
        get("pvp-link-profile").hidden = !needsTelegram;
        view("telegram");
        status(loginError.message, true);
        openTelegram.focus();
        return;
      }
      await enter();
    });
  });
  panel.addEventListener("close", () => {
    challenge = undefined;
    codeInput.value = "";
    awaitingTelegramReturn = false;
  });
  openTelegram.addEventListener("click", () => {
    if (busy) return;
    // Open the tab during the click, before the challenge request loses user activation.
    const tab = initData ? null : window.open("about:blank", "_blank");
    if (tab) tab.opener = null;
    void run(async () => {
      let handedOff = false;
      try {
        if (initData) {
          try {
            await miniAppLogin(needsTelegram);
            await enter();
            return;
          } catch (error) {
            if (![401, 404, 503].includes(error.status)) throw error;
          }
        }
        const { challenge: proof, url } = JSON.parse(await api("telegram/start", "{}"));
        if (!panel.open) return;
        challenge = proof;
        telegramLink.href = url;
        telegramLink.hidden = !!tab && !tab.closed;
        codeInput.value = "";
        codeInput.removeAttribute("aria-invalid");
        view("code");
        if (telegramLink.hidden) {
          title.focus();
          awaitingTelegramReturn = true;
          tab.location.replace(url);
          handedOff = true;
        } else {
          telegramLink.focus();
        }
      } finally {
        if (!handedOff) tab?.close();
      }
    }, openTelegram);
  });
  telegramLink.addEventListener("click", () => {
    awaitingTelegramReturn = true;
  });
  function focusCodeAfterTelegram() {
    if (!awaitingTelegramReturn || document.visibilityState !== "visible") return;
    awaitingTelegramReturn = false;
    if (!panel.open || codeForm.hidden || matchMedia("(pointer: coarse)").matches) return;
    if ([title, telegramLink, document.body].includes(document.activeElement)) codeInput.focus();
  }
  window.addEventListener("focus", focusCodeAfterTelegram);
  document.addEventListener("visibilitychange", focusCodeAfterTelegram);
  codeInput.addEventListener("input", () => {
    codeInput.removeAttribute("aria-invalid");
    status();
  });
  codeForm.addEventListener("submit", (event) => {
    event.preventDefault();
    void run(async () => {
      try {
        await api("telegram/verify", JSON.stringify({ challenge, code: codeInput.value }));
      } catch (error) {
        if (error.status !== 400) throw error;
        codeInput.setAttribute("aria-invalid", "true");
        codeInput.focus();
        throw Error(WarzoneLocale.text("code_expired", { message: error.message }));
      }
      if (!panel.open) return;
      challenge = undefined;
      codeInput.value = "";
      await enter();
    }, event.submitter);
  });
  const nicknameHud = get("hud-nickname");
  const nicknameDialog = get("nickname-dialog");
  const nicknameForm = get("friends-nickname-form");
  const nicknameInput = get("friends-nickname-input");
  const maxCharacters = Number(nicknameInput.dataset.maxCharacters);
  // HTML counts UTF-16 code units. Check the actual code points after trimming.
  nicknameInput.maxLength = maxCharacters * 2;
  const nicknameSave = get("friends-nickname-save");
  const nicknameCancel = get("friends-nickname-cancel");
  const nicknameError = get("friends-nickname-error");
  let savingNickname = false;

  function setNicknameError(message = "") {
    nicknameError.textContent = message;
    nicknameError.hidden = !message;
  }

  function editNickname() {
    if (savingNickname || nicknameDialog.open) return;
    nicknameInput.value = player.nickname;
    setNicknameError();
    nicknameDialog.showModal();
    nicknameInput.focus();
    nicknameInput.select();
  }
  nicknameHud.addEventListener("click", editNickname);
  // The caption is drawn on the canvas. Highlight the letters for Tab as well.
  let overName = false;
  function highlightName() {
    window.WarzoneNicknameHovered =
      !nicknameHud.hidden && (overName || nicknameHud.matches(":focus-visible"));
  }
  nicknameHud.addEventListener("pointerenter", (event) => {
    overName = event.pointerType === "mouse";
    highlightName();
  });
  nicknameHud.addEventListener("pointerleave", () => {
    overName = false;
    highlightName();
  });
  nicknameHud.addEventListener("focus", highlightName);
  nicknameHud.addEventListener("blur", highlightName);
  nicknameCancel.addEventListener("click", () => nicknameDialog.close());
  nicknameDialog.addEventListener("cancel", (event) => {
    if (savingNickname) event.preventDefault();
  });
  // SDL listens outside the canvas too. Editing must never trigger map shortcuts.
  for (const target of [nicknameDialog, nicknameHud]) {
    for (const type of ["keydown", "keypress", "keyup", "mousedown", "mouseup", "wheel"]) {
      target.addEventListener(type, (event) => event.stopPropagation());
    }
  }
  nicknameInput.addEventListener("input", () => setNicknameError());
  nicknameForm.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (savingNickname || !nicknameDialog.open) return;
    const nickname = nicknameInput.value.trim();
    const length = Array.from(nickname).length;
    if (
      length < nicknameInput.minLength ||
      length > maxCharacters ||
      !/^[\p{Alphabetic}\p{N} _-]+$/u.test(nickname) ||
      !/[\p{Alphabetic}\p{N}]/u.test(nickname)
    ) {
      setNicknameError(WarzoneLocale.text("nickname_invalid"));
      nicknameInput.focus();
      return;
    }
    savingNickname = true;
    const controls = [nicknameInput, nicknameSave, nicknameCancel, get("nickname-close")];
    for (const control of controls) control.disabled = true;
    setNicknameError();
    try {
      const updated = JSON.parse(await api("nickname", JSON.stringify({ nickname })));
      player.nickname = updated.nickname;
      nicknameDialog.close();
    } catch (error) {
      if (nicknameDialog.open) setNicknameError(error.message);
    } finally {
      savingNickname = false;
      for (const control of controls) control.disabled = false;
      if (nicknameDialog.open) nicknameInput.focus();
    }
  });
  updates?.start();
  if (webGift) {
    const start = () => {
      if (webGift && !busy && !updates?.blocked) get("open-pvp").click();
    };
    if (document.prerendering)
      document.addEventListener("prerenderingchange", start, { once: true });
    else start();
  }
})();
