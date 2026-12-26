// The page carries its own immutable ID. Reading the latest ID at startup would
// incorrectly let an old, cached WASM runtime identify itself as the new one.
window.WarzoneUpdate = (() => {
  const build = document.querySelector('meta[name="warzone-build"]').content;
  const valid = (value) => /^[a-f0-9]{20}$/.test(value || "");
  const get = (id) => document.getElementById(id);
  const dialog = get("client-update");
  const picker = get("update-picker");
  const confirm = get("update-confirm");
  const later = get("update-later");
  const description = get("update-description");
  const resumeKey = "warzone.updateResume";
  let test = ["localhost", "127.0.0.1", "[::1]"].includes(location.hostname);
  let required = false;
  let preview = false;
  let checking = false;
  let target = "";
  let dismissed = "";
  let timer;
  const pending = new Set();

  function stopCountdown() {
    clearInterval(timer);
    get("update-clock").hidden = true;
  }
  function dismiss() {
    if (required || checking) return;
    if (!preview) dismissed = target;
    preview = false;
    stopCountdown();
    dialog.close();
  }
  dialog.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      event.preventDefault();
      dismiss();
    }
  });
  // Browser back gestures can deliver a non-cancelable close request.
  dialog.addEventListener("close", () => {
    if ((required || checking) && !dialog.open) dialog.showModal();
  });
  dialog.addEventListener("cancel", (event) => {
    event.preventDefault();
    dismiss();
  });
  // SDL also listens outside the canvas. A modal keypress must not issue a
  // command or close another panel underneath it.
  for (const modal of [dialog, picker]) {
    for (const type of [
      "keydown",
      "keypress",
      "keyup",
      "pointerdown",
      "pointerup",
      "mousedown",
      "mouseup",
      "wheel",
    ]) {
      modal.addEventListener(type, (event) => event.stopPropagation());
    }
  }
  later.addEventListener("click", dismiss);
  confirm.addEventListener("click", () => {
    if (preview) dismiss();
    else void refresh(false);
  });

  function show(mode, demo = false) {
    stopCountdown();
    preview = demo;
    dialog.setAttribute("closedby", required ? "none" : "closerequest");
    const countdown = mode === "required";
    const failed = mode === "retry";
    get("update-title").textContent = failed ? "Не удалось обновить игру" : "Доступно обновление!";
    confirm.textContent = failed ? "Повторить" : "Обновить сейчас";
    confirm.disabled = false;
    later.hidden = demo ? mode !== "soft" : required;
    if (failed) {
      description.textContent =
        "Новая версия пока не загрузилась. Проверь соединение и попробуй ещё раз.";
    } else if (!countdown) {
      description.textContent =
        "Обнови игру сейчас или продолжай играть. Новая версия загрузится при следующем запуске.";
    } else {
      const deadline = Date.now() + 5000;
      const tick = () => {
        const n = Math.max(0, Math.ceil((deadline - Date.now()) / 1000));
        if (n) {
          const unit = n === 5 ? "секунд" : n === 1 ? "секунду" : "секунды";
          description.textContent = `Страница перезагрузится через ${n} ${unit}. Вход в игру сохранится.`;
        }
        get("update-seconds").textContent = String(n);
        get("update-ring").style.strokeDashoffset = String(5 - n);
        if (!n) {
          if (preview) dismiss();
          else void refresh(true);
        }
      };
      get("update-clock").hidden = false;
      tick();
      timer = setInterval(tick, 200);
    }
    if (picker.open) picker.close();
    if (!dialog.open) dialog.showModal();
    get("update-title").focus();
  }

  async function refresh(automatic) {
    if (checking) return;
    checking = true;
    stopCountdown();
    confirm.disabled = true;
    later.hidden = true;
    description.textContent = "Загружаем новую версию…";
    // Let in-flight commands finish. Never resend a purchase or a battle turn
    // because of an update. The new page will fetch the authoritative profile.
    await Promise.allSettled([...pending]);
    const controller = new AbortController();
    const timeout = setTimeout(() => controller.abort(), 8000);
    try {
      const probe = await fetch("version.json", { cache: "no-store", signal: controller.signal });
      if (!probe.ok) throw Error();
      const manifest = await probe.json();
      if (!valid(manifest.build) || manifest.build === build) throw Error();
      // A newer release may supersede this one while the network is down.
      if (automatic && manifest.build !== target) throw Error();
      target = manifest.build;
      try {
        sessionStorage.setItem(resumeKey, JSON.stringify({ from: build, to: target }));
      } catch {
        // With storage disabled only an explicit click may navigate.
        if (automatic) throw Error();
      }
      location.reload();
    } catch {
      checking = false;
      show("retry");
    } finally {
      clearTimeout(timeout);
    }
  }

  function enablePreview() {
    test = true;
    for (const button of document.querySelectorAll("[data-update-preview]")) button.hidden = false;
  }
  function demo(mode) {
    if (!test || required || checking || dialog.open) return;
    if (["required", "soft", "retry"].includes(mode)) show(mode, true);
    else if (!picker.open) {
      picker.showModal();
      get("update-picker-title").focus();
    }
  }
  for (const button of document.querySelectorAll("[data-update-preview]")) {
    button.addEventListener("click", () => demo());
  }
  for (const button of picker.querySelectorAll("[data-preview-mode]")) {
    button.addEventListener("click", () => demo(button.dataset.previewMode));
  }

  function start() {
    if (test) enablePreview();
    // Only resume a game that actually requested a refresh in this tab.
    let resume;
    try {
      const stored = sessionStorage.getItem(resumeKey);
      sessionStorage.removeItem(resumeKey);
      resume = JSON.parse(stored);
    } catch {
      // Private browsing may disable storage.
    }
    if (valid(resume?.from) && valid(resume?.to)) {
      if (build === resume.to) get("open-pvp").click();
      else {
        // A stale worker or a partially published release must not loop.
        required = true;
        target = resume.to;
        show("retry");
      }
      return;
    }
    const mode = new URLSearchParams(location.search).get("update");
    if (mode && test) demo(mode);
  }

  function observe(response) {
    if (!test && response.headers.get("X-Warzone-Test") === "1") enablePreview();
    const latest = response.headers.get("X-Warzone-Build");
    if (!valid(latest) || latest === build) return;
    if (response.status === 426) {
      target = latest;
      if (required) return;
      required = true;
      if (!checking) show("required");
    } else if (response.ok && !required && !checking && latest !== dismissed) {
      if (!dialog.open || preview) {
        target = latest;
        show("soft");
      }
    }
  }

  async function request(send, write) {
    if (required || checking) {
      throw Object.assign(Error("Обнови игру, чтобы продолжить."), { status: 426 });
    }
    const promise = send();
    if (write) pending.add(promise);
    try {
      return await promise;
    } finally {
      pending.delete(promise);
    }
  }
  return {
    build,
    start,
    observe,
    request,
    get testSite() {
      return test;
    },
    get blocked() {
      return required || checking;
    },
  };
})();
