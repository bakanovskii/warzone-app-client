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
  let vkSession = "";
  const vk = window.WarzoneAccounts;

  function newRequestId() {
    return (
      globalThis.crypto?.randomUUID?.().replaceAll("-", "") ||
      "x".repeat(32).replace(/x/g, () => Math.floor(Math.random() * 16).toString(16))
    );
  }

  const updates = window.WarzoneUpdate;
  async function api(path, data, retryCommand = false) {
    return (await fetchReply(path, data, retryCommand)).body;
  }
  function fetchReply(path, data, retryCommand = false) {
    const send = () => sendRequest(path, data, retryCommand);
    return updates
      ? updates.request(send, path === "profile/action" || path === "nickname")
      : send();
  }

  async function sendRequest(path, data, retryCommand) {
    const profileRead = data === undefined && /^profile(?:\?|$)/.test(path);
    const startupProfile = data === undefined && path === "profile?playing=true";
    const started = Date.now();
    const attempts = startupProfile || retryCommand ? 2 : 1;
    for (let attempt = 0; attempt < attempts; attempt++) {
      if (attempt && updates?.blocked)
        throw Object.assign(Error("Обнови игру, чтобы продолжить."), { status: 426 });
      const requestId = newRequestId();
      let responseStatus = null;
      let serverRequestId = null;
      let failurePhase = "request";
      const resourceStarted = globalThis.performance?.now?.();
      const controller = new AbortController();
      const timeout = setTimeout(() => controller.abort(), startupProfile ? 30000 : 15000);
      try {
        const response = await fetch(`api/pvp/${path}`, {
          credentials: vk?.embedded ? "omit" : "same-origin",
          method: data === undefined ? "GET" : "POST",
          headers: {
            ...(vkSession ? { Authorization: `Bearer ${vkSession}` } : {}),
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
        if (response.status === 204) return { body: "" };
        failurePhase = "body";
        const body = await response.text();
        failurePhase = "response";
        if (!response.ok || !response.headers.get("Content-Type")?.includes("application/json")) {
          const result = response.headers.get("Content-Type")?.includes("application/json")
            ? JSON.parse(body)
            : {};
          const unsupportedDelta =
            response.status === 422 &&
            body.startsWith("Failed to deserialize the JSON body into the target type:") &&
            body.includes("delta: unknown field `delta`");
          const error = Error(
            result.error ||
              (response.status === 422
                ? "Сервер отклонил формат действия. Обнови страницу; если ошибка повторяется, нужно обновить API."
                : "Сервер игры недоступен"),
          );
          error.status = response.status;
          // A busy first attempt did not commit. A busy retry tells us
          // nothing about the previous attempt whose reply was lost.
          error.busyAfterRetry = response.status === 423 && retryCommand && attempt > 0;
          error.unsupportedDelta = unsupportedDelta;
          error.unsupportedCommandId =
            response.status === 422 &&
            body.startsWith("Failed to deserialize the JSON body into the target type:") &&
            body.includes("command_id: unknown field `command_id`");
          throw error;
        }
        if (startupProfile) {
          const drafts = response.headers.get("X-Warzone-Raid-Draft");
          window.WarzoneOnline.raidDraftAvailable = drafts === "1" || drafts === "2";
          window.WarzoneOnline.missionDraftAvailable = drafts === "2";
        }
        // A retried command may replay a saved response with the original now_ms.
        // Accept its revision without using it to resynchronise the clock.
        return { body, receivedAt: retryCommand && attempt ? undefined : Date.now() };
      } catch (error) {
        const transport = error instanceof TypeError || error.name === "AbortError";
        if (attempt + 1 < attempts && (transport || (retryCommand && error.status >= 500)))
          continue;
        const failure = transport
          ? Error(
              error.name === "AbortError"
                ? "Истекло время ожидания ответа сервера. Попробуй ещё раз."
                : "Соединение с сервером прервалось. Попробуй ещё раз.",
            )
          : error;
        if (profileRead) failure.message = `Не удалось загрузить профиль: ${failure.message}`;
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
  async function action(module) {
    const session = module.warzoneOnline;
    const started = Date.now();
    lastCommand.delete(session);
    delete session.replyReceivedAt;
    try {
      const operation = JSON.parse(module.FS.readFile("/online/action.json", { encoding: "utf8" }));
      const request = { revision: session.revision, operation };
      if (!session.deltaUnsupported) {
        request.delta = 2;
        if (!session.commandIdUnsupported) request.command_id = newRequestId();
      }
      let reply;
      for (;;) {
        try {
          reply = await fetchReply("profile/action", JSON.stringify(request), !!request.command_id);
          break;
        } catch (error) {
          if (request.command_id && error.unsupportedCommandId) {
            session.commandIdUnsupported = true;
            delete request.command_id;
          } else if (request.delta === 2 && error.unsupportedDelta) {
            session.deltaUnsupported = true;
            delete request.delta;
            delete request.command_id;
          } else {
            throw error;
          }
        }
      }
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
      const energyRejected = error.status === 400 && error.message === "Недостаточно энергии";
      if (
        energyRejected ||
        error.busyAfterRetry ||
        !error.status ||
        error.status === 408 ||
        error.status === 409 ||
        error.status >= 500
      ) {
        try {
          const recovered = await snapshot(module, "/online/recovery.json");
          if (recovered === 1 && !energyRejected) {
            error.message =
              error.status === 409
                ? "Профиль обновлён с сервера. Повтори действие."
                : "Ответ на действие потерян. Состояние восстановлено с сервера. Проверь результат.";
          } else if (recovered !== 1 && error.status !== 409 && !energyRejected) {
            error.message =
              "Нет подтверждения действия. Проверь состояние базы после восстановления связи.";
          }
        } catch {}
      }
      module.FS.writeFile("/online/error.txt", error.message);
      return -1;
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
        const { body, receivedAt } = await fetchReply("profile");
        const fresh = JSON.parse(body);
        if (session === getSession() && fresh.revision > session.revision) {
          session.defence = { revision: fresh.revision, body, receivedAt };
        }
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
  window.WarzoneOnline = { api, action, snapshot, trackPresence, loadPlayerCode, profile: player };

  // Telegram puts its signed launch data in the fragment. Reading it also
  // works when the external Web App SDK is unavailable.
  const launchHash = window.location?.hash;
  const telegramLaunch = launchHash && new URLSearchParams(launchHash.slice(1)).get("tgWebAppData");
  const initData = window.Telegram?.WebApp?.initData || telegramLaunch;
  const miniAppLogin = (linkLegacy = false, check = true) =>
    api(
      "telegram/mini-app",
      JSON.stringify({ init_data: initData, link_legacy: linkLegacy, check_existing: check }),
    ).then(JSON.parse);
  const telegramLogin =
    initData && !vk?.embedded
      ? miniAppLogin().then(
          (data) => ({ data }),
          (error) => ({ error }),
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
    get("pvp-new-telegram").hidden = mode !== "register";
    codeForm.hidden = mode !== "code";
    title.textContent = mode === "code" ? "Код из Telegram" : "Вход в игру";
    status();
  }

  function play(profile) {
    player.baseCode = profile.base_code || "";
    player.nickname = profile.nickname || "";
    vk?.profile(profile);
    void window.WarzoneLaunch();
  }
  vk?.connect(api, async (token) => {
    vkSession = token;
    const profile = JSON.parse(await api("me"));
    return () => play(profile);
  });
  async function enter() {
    try {
      const profile = JSON.parse(await api("me"));
      if (!panel.open) return;
      needsTelegram = profile.needs_telegram;
      if (!needsTelegram) {
        panel.close();
        play(profile);
        return;
      }
    } catch (error) {
      if (!panel.open) return;
      needsTelegram = false;
      get("pvp-link-profile").hidden = true;
      view("telegram");
      if (!initData && error.status === 401) void vk?.entry();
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
    if (vk?.embedded) {
      vk.open();
      return;
    }
    get("open-vk").hidden = true;
    view("checking");
    panel.returnValue = "";
    panel.showModal();
    title.focus();
    void run(async () => {
      status("Проверяем вход…");
      const { error: loginError, data } = (await telegramLogin) || {};
      if (!panel.open) return;
      if (data?.state === "choose" && !telegramVerified) {
        view("register");
        return;
      }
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
            const result = await miniAppLogin(needsTelegram);
            if (result.state === "choose") view("register");
            else await enter();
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
  let telegramVerified = false;
  async function finishTelegram(check = true) {
    const fromCode = !!challenge;
    let data;
    try {
      data = fromCode
        ? JSON.parse(
            await api(
              "telegram/verify",
              JSON.stringify({ challenge, code: codeInput.value, check_existing: check }),
            ),
          )
        : await miniAppLogin(false, check);
    } catch (error) {
      if (error.status !== 400 || !fromCode) throw error;
      if (!codeForm.hidden) {
        codeInput.setAttribute("aria-invalid", "true");
        codeInput.focus();
      }
      throw Error(`${error.message}. Если код истёк, начни вход заново.`);
    }
    if (!panel.open) return;
    if (data.state === "choose") {
      const retry = !get("pvp-new-telegram").hidden;
      view("register");
      if (retry) status("Telegram пока не привязан. Подключи его на базе во ВКонтакте.");
      return;
    }
    telegramVerified = true;
    challenge = undefined;
    codeInput.value = "";
    await enter();
  }
  get("pvp-check-telegram").addEventListener(
    "click",
    (event) => void run(() => finishTelegram(), event.currentTarget),
  );
  get("pvp-create-telegram").addEventListener(
    "click",
    (event) => void run(() => finishTelegram(false), event.currentTarget),
  );
  codeForm.addEventListener("submit", (event) => {
    event.preventDefault();
    void run(() => finishTelegram(), event.submitter);
  });
  const nicknameHud = get("hud-nickname");
  const nicknameDialog = get("nickname-dialog");
  const nicknameForm = get("friends-nickname-form");
  const nicknameInput = get("friends-nickname-input");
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
      length < 2 ||
      length > 18 ||
      !/^[\p{L}\p{N} _-]+$/u.test(nickname) ||
      !/[\p{L}\p{N}]/u.test(nickname)
    ) {
      setNicknameError(
        nicknameDialog.lang === "en"
          ? "Use 2–18 letters, digits, spaces, hyphens or underscores."
          : "Введи от 2 до 18 букв, цифр, пробелов, дефисов или подчёркиваний.",
      );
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
})();
