(() => {
  const get = (id) => document.getElementById(id);
  const panel = get("pvp-panel");
  const welcome = document.querySelector(".welcome-panel");
  const telegramStart = get("pvp-telegram-start");
  const telegramLink = get("pvp-telegram-link");
  const codeForm = get("pvp-code-form");
  const codeMessage = get("pvp-code-status");
  let challenge;
  let awaitingTelegramReturn = false;
  const codeInput = get("pvp-code");
  const play = get("pvp-play");
  const account = get("pvp-account");
  const nicknameForm = get("pvp-nickname-form");
  const nicknameInput = get("pvp-nickname");
  const nicknameCancel = get("pvp-nickname-cancel");
  let nickname = "";
  const message = get("pvp-status");
  let busy = false;

  async function api(path, data) {
    const profileRead = data === undefined && /^profile(?:\?|$)/.test(path);
    const startupProfile = data === undefined && path === "profile?playing=true";
    const started = Date.now();
    // Only a profile GET can be retried. An action may have committed before
    // its reply was lost, so POSTs still use snapshot recovery without replay.
    for (let attempt = 0; attempt < (startupProfile ? 2 : 1); attempt++) {
      // An independent reference for each wire attempt, available even when
      // fetch fails before response headers arrive. It contains no player data.
      const requestId =
        globalThis.crypto?.randomUUID?.().replaceAll("-", "") ||
        "x".repeat(32).replace(/x/g, () => Math.floor(Math.random() * 16).toString(16));
      let responseStatus = null;
      let serverRequestId = null;
      let failurePhase = "request";
      const resourceStarted = globalThis.performance?.now?.();
      const controller = new AbortController();
      const timeout = setTimeout(() => controller.abort(), startupProfile ? 30000 : 15000);
      try {
        const response = await fetch(`api/pvp/${path}`, {
          method: data === undefined ? "GET" : "POST",
          headers: {
            "X-Warzone-Request-Id": requestId,
            "X-Warzone-Land-Pricing": "2",
            ...(data === undefined ? {} : { "Content-Type": "application/json" }),
          },
          body: data,
          cache: "no-store",
          priority: startupProfile ? "high" : "auto",
          signal: controller.signal,
        });
        responseStatus = response.status;
        const reference = response.headers.get("X-Request-Id");
        if (/^[a-f0-9-]{32,36}$/.test(reference || "")) serverRequestId = reference;
        if (response.status === 204) return "";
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
                : "Сервер мультиплеера недоступен"),
          );
          error.status = response.status;
          error.unsupportedDelta = unsupportedDelta;
          throw error;
        }
        return body;
      } catch (error) {
        const transport = error instanceof TypeError || error.name === "AbortError";
        if (startupProfile && transport && attempt === 0) continue;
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
  async function action(module) {
    const session = module.warzoneOnline;
    try {
      const operation = JSON.parse(module.FS.readFile("/online/action.json", { encoding: "utf8" }));
      const request = { revision: session.revision, operation };
      if (!session.deltaUnsupported) request.delta = 1;
      let reply;
      try {
        reply = await api("profile/action", JSON.stringify(request));
      } catch (error) {
        if (request.delta !== 1 || !error.unsupportedDelta) throw error;
        // Axum rejected the JSON before invoking the action handler, so this
        // command could not commit. Negotiate the old format once per session.
        session.deltaUnsupported = true;
        delete request.delta;
        reply = await api("profile/action", JSON.stringify(request));
      }
      // Rust applies the delta to its separate authoritative replica and only
      // then acknowledges revision/clock. No full profile JSON rewrite in JS.
      module.FS.writeFile("/online/profile.json", reply);
      return 1;
    } catch (error) {
      // 409 means no command was committed; a lost network reply is ambiguous.
      // In either case refresh state, never replay the operation automatically.
      const energyRejected = error.status === 400 && error.message === "Недостаточно энергии";
      if (
        energyRejected ||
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
    try {
      module.FS.writeFile(path, await api("profile"));
      return 1;
    } catch {
      return -1;
    }
  }
  function trackPresence() {
    let pending = false;
    const refresh = async () => {
      if (pending || document.visibilityState !== "visible") return;
      pending = true;
      try {
        await api("presence", "null");
      } catch {
        // Let the server expire the lease if the connection stays unavailable.
      } finally {
        pending = false;
      }
    };
    const timer = setInterval(refresh, 25000);
    document.addEventListener("visibilitychange", refresh);
    window.addEventListener("online", refresh);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", refresh);
      window.removeEventListener("online", refresh);
    };
  }
  window.WarzoneOnline = { api, action, snapshot, trackPresence };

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
      status(error.message, true);
    } finally {
      busy = false;
      if (button) button.disabled = false;
    }
  }

  function view(mode) {
    awaitingTelegramReturn = false;
    telegramStart.hidden = mode !== "telegram";
    codeForm.hidden = mode !== "code";
    account.hidden = mode !== "account";
    nicknameForm.hidden = mode !== "nickname";
  }

  async function enter() {
    try {
      const profile = JSON.parse(await api("me"));
      if (!panel.hidden) {
        if (profile.needs_telegram) {
          get("pvp-link-profile").hidden = false;
          view("telegram");
          get("pvp-start-telegram").focus();
          return;
        }
        nickname = profile.nickname || "";
        get("pvp-account-name").textContent = nickname;
        nicknameCancel.hidden = !nickname;
        view(nickname ? "account" : "nickname");
        if (nickname) play.focus();
        else {
          nicknameInput.value = "";
          nicknameInput.focus();
        }
      }
    } catch (error) {
      if (!panel.hidden) {
        get("pvp-link-profile").hidden = true;
        view("telegram");
        get("pvp-start-telegram").focus();
      }
      if (error.status !== 401) throw error;
    }
  }

  get("open-pvp").addEventListener("click", () => {
    if (busy) return;
    welcome.hidden = true;
    panel.hidden = false;
    view("checking");
    get("pvp-title").focus();
    void run(async () => {
      status("Проверяем вход…");
      await enter();
      status();
    });
  });
  get("pvp-back").addEventListener("click", () => {
    panel.hidden = true;
    challenge = undefined;
    awaitingTelegramReturn = false;
    welcome.hidden = false;
    get("open-pvp").focus();
  });
  function openTelegram(button) {
    void run(async () => {
      const request = JSON.parse(await api("telegram/start", "{}"));
      if (!panel.hidden) {
        challenge = request.challenge;
        telegramLink.href = request.url;
        view("code");
        codeInput.value = "";
        telegramLink.focus();
      }
    }, button);
  }
  get("pvp-start-telegram").addEventListener("click", (event) => openTelegram(event.currentTarget));
  get("pvp-resend").addEventListener("click", (event) => openTelegram(event.currentTarget));
  telegramLink.addEventListener("click", () => {
    awaitingTelegramReturn = true;
  });
  function focusCodeAfterTelegram() {
    if (!awaitingTelegramReturn || document.visibilityState !== "visible") return;
    awaitingTelegramReturn = false;
    if (panel.hidden || codeForm.hidden || matchMedia("(pointer: coarse)").matches) return;
    if ([telegramLink, document.body].includes(document.activeElement)) {
      codeInput.focus();
    }
  }
  window.addEventListener("focus", focusCodeAfterTelegram);
  document.addEventListener("visibilitychange", focusCodeAfterTelegram);
  codeForm.addEventListener("submit", (event) => {
    event.preventDefault();
    void run(async () => {
      await api(
        "telegram/verify",
        JSON.stringify({
          challenge,
          code: codeInput.value,
        }),
      );
      challenge = undefined;
      codeInput.value = "";
      await enter();
    }, event.submitter);
  });
  nicknameForm.addEventListener("submit", (event) => {
    event.preventDefault();
    void run(async () => {
      await api("nickname", JSON.stringify({ nickname: nicknameInput.value }));
      await enter();
    }, event.submitter);
  });
  get("pvp-edit-nickname").addEventListener("click", () => {
    nicknameInput.value = nickname;
    view("nickname");
    nicknameInput.focus();
  });
  nicknameCancel.addEventListener("click", () => {
    view("account");
    get("pvp-edit-nickname").focus();
  });
  get("pvp-sign-out").addEventListener("click", () => {
    void run(async () => {
      await api("logout", "{}");
      await enter();
    });
  });
  play.addEventListener("click", () => {
    void run(() => launch(true), play);
  });
})();
