// The signed launch fragment remains usable by pvp.js even if the SDK is offline.
window.WarzoneTelegram = (() => {
  const launch = new URLSearchParams(location.hash.slice(1));
  if (!launch.get("tgWebAppData") && !window.Telegram?.WebApp?.initData) return null;
  let app;
  const refresh = () => window.dispatchEvent(new Event("warzone-telegram-layout"));
  const supported = () => app?.isVersionAtLeast?.("8.0") && app.requestFullscreen;
  const connect = () => {
    app = window.Telegram?.WebApp;
    if (!app) return;
    app.ready();
    app.expand();
    if (supported()) {
      for (const event of ["fullscreenChanged", "safeAreaChanged", "contentSafeAreaChanged"]) {
        app.onEvent(event, refresh);
      }
      app.onEvent("fullscreenFailed", () => {
        app.expand();
        refresh();
      });
      if (!app.isFullscreen) app.requestFullscreen();
    }
    refresh();
  };
  if (window.Telegram?.WebApp) connect();
  else {
    const script = document.createElement("script");
    script.src = "https://telegram.org/js/telegram-web-app.js?65";
    script.onload = connect;
    document.head.append(script);
  }
  return {
    get active() {
      return !!app?.isFullscreen;
    },
    toggle() {
      if (!supported()) return false;
      if (app.isFullscreen) app.exitFullscreen();
      else app.requestFullscreen();
      return true;
    },
    inset(side) {
      if (!app?.isFullscreen) return 0;
      return (app.safeAreaInset?.[side] || 0) + (app.contentSafeAreaInset?.[side] || 0);
    },
  };
})();

// Canvas button releases are handled on the next SDL frame. The browser may
// already have dropped user activation by then, particularly after a touch.
window.WarzoneOpenTelegram = (() => {
  const dialog = document.getElementById("telegram-dialog");
  const retry = document.getElementById("telegram-retry");
  const copy = document.getElementById("telegram-copy");
  const hint = document.getElementById("telegram-draft-hint");
  copy.addEventListener("click", () => copy.select());
  for (const type of ["keydown", "keypress", "keyup", "mousedown", "mouseup", "wheel"]) {
    dialog.addEventListener(type, (event) => event.stopPropagation());
  }
  return (href) => {
    if (!href.startsWith("https://t.me/")) return false;
    const app = window.WarzoneTelegram && window.Telegram?.WebApp;
    if (app?.openTelegramLink) {
      try {
        app.openTelegramLink(href);
        return true;
      } catch {
        // An unavailable host bridge can still fall back to a normal link.
      }
    }
    let tab;
    try {
      tab = window.open("about:blank", "_blank");
      if (tab && !tab.closed) {
        tab.opener = null;
        tab.location.replace(href);
        return true;
      }
    } catch {
      tab?.close();
    }
    // Keep the game open. A real anchor gives the player a fresh click, and
    // the draft can be copied if their Telegram client drops the text query.
    const draft = new URL(href).searchParams.get("text");
    retry.href = href;
    hint.hidden = !draft;
    copy.value = draft || href;
    if (!dialog.open) dialog.showModal();
    retry.focus();
    return true;
  };
})();
