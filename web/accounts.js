// VK WebApp launch and linking share one dialog. No bearer, ticket, launch
// proof or linking code is persisted, passed to the game or put in a URL.
window.WarzoneAccounts = (() => {
  const byId = (id) => document.getElementById(id);
  const el = (id) => byId(`account-${id}`);
  const dialog = el("dialog");
  const group = byId("manage-accounts");
  const input = el("code");
  const next = el("next");
  const alt = el("alt");
  const openVk = el("open-vk");
  const rawQuery = location.search;
  const launch = new URLSearchParams(rawQuery);
  const embedded = launch.has("vk_app_id") || launch.has("vk_user_id");
  const bridge = document.currentScript.dataset.bridge;
  let api, login, signed, choice, link, me, launchResult, timer;
  let pending,
    primary,
    secondary,
    generation = 0;
  let busy = false;
  const en = () => byId("nickname-dialog").lang === "en";
  const t = (ru, english) => (en() ? english : ru);
  const close = () => dialog.close();
  const post = (path, body = {}) => api(path, JSON.stringify(body)).then(JSON.parse);
  const get = (path) => api(path).then(JSON.parse);
  const reopen = "Закрой игру и открой её заново из ВКонтакте.";
  if (embedded) {
    // Bridge reads the platform and launch parameters during initialization.
    const sdk = document.createElement("script");
    sdk.src = bridge;
    sdk.onload = () => {
      window.vkBridge?.send("VKWebAppInit").catch(() => {});
      scrub();
    };
    sdk.onerror = scrub;
    document.head.append(sdk);
  }
  function scrub() {
    const url = new URL(location.href);
    for (const key of launch.keys()) {
      if (key === "sign" || key.startsWith("vk_")) url.searchParams.delete(key);
    }
    // Never fall back to another person's browser cookie on a reload.
    url.searchParams.set("from", "vk");
    history.replaceState(history.state, "", url);
  }

  function message(text = "") {
    el("message").textContent = text;
    el("message").hidden = !text;
    el("message").classList.toggle("error", !!text);
  }
  async function vkUrl() {
    try {
      const config = await get("vk/config");
      if (config.enabled && /^[1-9]\d*$/.test(config.app_id)) {
        return `https://vk.com/app${config.app_id}`;
      }
    } catch {
      // Telegram login and manual VK linking must still work without the link.
    }
    return null;
  }
  function screen(title, heading, description, main, other, key = "") {
    clearTimeout(timer);
    pending = undefined;
    el("title").textContent = title;
    el("heading").textContent = heading;
    el("description").textContent = description;
    el("key").hidden = !key;
    el("key").textContent = key;
    openVk.hidden = true;
    openVk.removeAttribute("href");
    el("telegram").hidden = true;
    el("telegram").removeAttribute("href");
    input.hidden = true;
    input.value = "";
    message();
    next.textContent = main?.[0] || "";
    next.hidden = !main;
    primary = main?.[1];
    alt.textContent = other?.[0] || "";
    alt.hidden = !other;
    secondary = other?.[1];
    if (!dialog.open) dialog.showModal();
    el("title").focus();
  }
  function form(isTelegram) {
    input.hidden = false;
    input.maxLength = isTelegram ? 6 : 11;
    input.inputMode = isTelegram ? "numeric" : "text";
    input.placeholder = isTelegram ? "000000" : "XXXXX-XXXXX";
    input.focus();
  }
  async function run(task) {
    if (busy || !task) return;
    clearTimeout(timer);
    const id = generation;
    busy = next.disabled = alt.disabled = true;
    try {
      await task(() => dialog.open && generation === id);
    } catch (error) {
      if (generation === id && dialog.open) {
        message(error.message);
        // Normal polling needs no button. Offer a retry only after a failure.
        if (task === pending || task === signIn) {
          primary = task;
          next.textContent = t("Повторить", "Retry");
          next.hidden = false;
        }
      }
    } finally {
      if (generation === id) busy = next.disabled = alt.disabled = false;
    }
  }
  el("form").addEventListener("submit", (event) => {
    event.preventDefault();
    void run(primary);
  });
  alt.addEventListener("click", () => void run(secondary));
  for (const type of ["keydown", "keypress", "keyup", "mousedown", "mouseup", "wheel"]) {
    dialog.addEventListener(type, (event) => event.stopPropagation());
  }
  dialog.addEventListener("close", () => {
    generation++;
    busy = next.disabled = alt.disabled = false;
    clearTimeout(timer);
    input.value = el("key").textContent = "";
    pending = primary = secondary = undefined;
    if (link) {
      link = undefined;
      void post("vk/link/cancel").catch(() => {});
    }
  });
  const done = () => [t("Готово", "Done"), close];
  const current = embedded ? "vk" : "tg";
  const methods = { tg: "Telegram", vk: "ВКонтакте" };
  let refreshed = 0;
  function profile(data) {
    me = data;
    refreshed = Date.now();
    render();
  }
  function render() {
    if (!me) return;
    group.hidden = !(me.telegram_linked || me.vk_linked);
    for (const id of ["tg", "vk"]) {
      const connected = id === "tg" ? me.telegram_linked : me.vk_linked;
      const state = el(`${id}-state`);
      const action = el(`${id}-action`);
      const active = id === current;
      const disabled = id === "vk" && !me.vk_enabled && !connected;
      state.classList.toggle("linked", !!connected);
      state.textContent = active
        ? t("Текущий вход", "Current login")
        : connected
          ? t("Привязан", "Linked")
          : disabled
            ? t("Пока недоступен", "Unavailable")
            : t("Не привязан", "Not linked");
      action.hidden = active || disabled;
      action.textContent = connected ? t("Отвязать", "Unlink") : t("Привязать", "Link");
      action.setAttribute("aria-label", `${action.textContent} ${methods[id]}`);
    }
    const other = methods[current === "tg" ? "vk" : "tg"];
    el("hint").textContent =
      me.telegram_linked && me.vk_linked && me.vk_enabled
        ? t(
            `Чтобы отвязать ${methods[current]}, войди через ${other}.`,
            `Sign in using ${other} to unlink ${methods[current]}.`,
          )
        : t("Нужен хотя бы один способ входа.", "Keep at least one sign-in method.");
  }
  async function refresh(force = false) {
    if (!me || (!force && Date.now() - refreshed < 60000)) return;
    const before = me;
    refreshed = Date.now();
    try {
      const updated = await get("me");
      if (before === me && updated.base_code === me.base_code) profile(updated);
    } catch {
      // Keep the last known state. The API validates the exact pair on unlink.
      refreshed = 0;
    }
  }
  function manage(id) {
    if (!me || busy || dialog.open || id === current) return;
    const connected = id === "tg" ? me.telegram_linked : me.vk_linked;
    if (connected) {
      const binding = me.binding;
      screen(
        t("Отвязать?", "Unlink?"),
        methods[id],
        t(
          `Вход через ${methods[current]} и весь прогресс сохранятся. Сеансы через ${methods[id]} завершатся.`,
          `Keep your progress and sign in with ${methods[current]}. Sessions using ${methods[id]} will end.`,
        ),
        [
          t("Отвязать", "Unlink"),
          async (active) => {
            try {
              if (!binding) throw Error(t("Обнови настройки.", "Refresh settings."));
              await post("vk/link/remove", { provider: id, binding });
              profile({
                ...me,
                telegram_linked: current === "tg",
                vk_linked: current === "vk",
                binding: null,
              });
              if (active()) close();
            } catch (error) {
              void refresh(true);
              throw error;
            }
          },
        ],
        [t("Отмена", "Cancel"), close],
      );
      alt.focus();
    } else if (me.vk_enabled) {
      const task = id === "vk" ? start : startTelegram;
      screen(
        methods[id],
        t("Получаем код…", "Getting a code…"),
        "",
        [t("Повторить", "Retry"), task],
        cancellation(),
      );
      void run(task);
    }
  }
  for (const id of ["tg", "vk"]) el(`${id}-action`).addEventListener("click", () => manage(id));
  async function accept(result, active) {
    if (result.state !== "signed_in" || !result.token) throw Error(reopen);
    signed = result;
    choice = undefined;
    const play = await login(result.token);
    if (!active()) return;
    dialog.close();
    play();
  }
  function choose() {
    if (choice?.state === "pending") return waiting();
    if (!choice) {
      screen("ВКонтакте", "Время входа истекло", reopen, done());
      return;
    }
    screen(
      "Вход в игру",
      "Уже есть база в Telegram?",
      "Введи код с базы. Он в настройках на вкладке «Экран» → ВКонтакте → «Привязать».",
      [
        "Открыть мою базу",
        async (active) => {
          const code = input.value.toUpperCase().replace(/[-\s]/g, "");
          if (!/^[0-9A-F]{10}$/.test(code)) throw Error("Проверь код из десяти символов.");
          const data = await post("vk/claim", { ticket: choice.ticket, code });
          choice = { ...choice, ...data };
          if (active()) waiting();
        },
      ],
      [
        "Создать отдельную базу",
        async (active) => {
          if (input.value.trim()) throw Error("Чтобы создать отдельную базу, очисти поле кода.");
          await accept(await post("vk/create", { ticket: choice.ticket }), active);
        },
      ],
    );
    form(false);
  }
  function waiting() {
    screen(
      "Подтверждение",
      choice.nickname || choice.base_code,
      `Вернись на свою базу и подтверди VK ID ${choice.vk_id}.`,
    );
    schedule(poll);
  }
  function schedule(task) {
    message();
    pending = task;
    primary = undefined;
    next.hidden = true;
    timer = setTimeout(() => {
      if (document.hidden) schedule(task);
      else void run(task);
    }, 3000);
  }
  async function poll(active) {
    const result = await post("vk/poll", { ticket: choice.ticket });
    if (result.state !== "signed_in") {
      if (active()) schedule(poll);
      return;
    }
    // Linking should not load a second game while the original base is open.
    // Keep the new session in memory, even if the user closed the prompt.
    if (!result.token) throw Error(reopen);
    signed = result;
    choice = undefined;
    if (active()) screen("ВКонтакте", "База привязана", "", ["Играть", signIn]);
  }
  function open() {
    if (dialog.open) return;
    if (choice) return choose();
    screen("ВКонтакте", "Проверяем вход…", "");
    void run(signIn);
  }
  async function signIn(active) {
    if (signed) return accept(signed, active);
    if (!embedded) throw Error(reopen);
    const data = await launchResult;
    if (data?.error) throw data.error;
    if (data.state === "signed_in") return accept(data, active);
    choice = data;
    if (active()) choose();
  }
  function cancellation() {
    return [t("Отменить привязку", "Cancel linking"), close];
  }
  async function start(active) {
    const data = await post("vk/link/start");
    if (!active()) {
      void post("vk/link/cancel").catch(() => {});
      return;
    }
    link = data;
    const key = link.code.replace(/^(.{5})/, "$1-");
    screen(
      t("ВКонтакте", "VK"),
      t("Код на 5 минут", "5-minute code"),
      t(
        "Введи код в игре ВК и вернись сюда. Никому его не сообщай.",
        "Enter this code in the VK game and return here. Never share it.",
      ),
      null,
      null,
      key,
    );
    // Keep the one-time code on this screen, never in the app launch URL.
    schedule(check);
    void vkUrl().then((url) => {
      if (!url || !active() || link !== data || pending !== check) return;
      openVk.textContent = t("Открыть игру в ВК", "Open game in VK");
      openVk.href = url;
      openVk.hidden = false;
    });
  }
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden && dialog.open && pending) void run(pending);
  });
  async function check(active) {
    const data = await get("vk/link/status");
    if (!active()) return;
    if (data.state === "waiting") return schedule(check);
    if (data.state === "linked") return linked();
    if (data.state !== "confirm") {
      link = undefined;
      screen(t("ВКонтакте", "VK"), t("Код истёк", "Code expired"), "", [
        t("Новый код", "New code"),
        start,
      ]);
      return;
    }
    screen(
      t("Подтверждение", "Confirm"),
      `VK ID ${data.vk_id}`,
      t(
        "Если ID в окне ВК другой, отмени привязку.",
        "Check the ID shown in VK. If you did not request this, cancel.",
      ),
      [
        t("Это мой аккаунт", "Link this account"),
        async (valid) => {
          await post("vk/link/confirm", { code: link.code, vk_id: data.vk_id });
          if (valid()) linked();
        },
      ],
      cancellation(),
    );
  }
  function linked() {
    link = undefined;
    profile({ ...me, vk_linked: true, telegram_linked: true });
    close();
    void refresh(true);
  }
  async function startTelegram(active) {
    const data = await post("telegram/start");
    if (!active()) return;
    const url = new URL(data.url);
    if (url.origin !== "https://t.me") throw Error("Telegram");
    screen(
      "Telegram",
      t("Получить код", "Get a code"),
      t("Нажми «Старт» у бота и введи код здесь.", "Start the bot and enter the code here."),
      [
        t("Подтвердить", "Confirm"),
        async (valid) => {
          if (!/^\d{6}$/.test(input.value))
            throw Error(t("Введи шесть цифр.", "Enter six digits."));
          await post("telegram/verify", { challenge: data.challenge, code: input.value });
          if (valid()) linked();
        },
      ],
      cancellation(),
    );
    el("telegram").href = url.href;
    el("telegram").hidden = false;
    el("telegram").textContent = t("Открыть Telegram", "Open Telegram");
    form(true);
  }
  return {
    embedded: embedded || launch.get("from") === "vk",
    profile,
    render,
    refresh,
    open,
    connect(request, authenticate) {
      api = request;
      login = authenticate;
      if (embedded) {
        launchResult = post("vk/launch", { launch_params: rawQuery }).catch((error) => ({ error }));
      }
    },
    async entry() {
      const url = await vkUrl();
      if (!url) return;
      const anchor = byId("open-vk");
      anchor.href = url;
      anchor.hidden = false;
    },
  };
})();
