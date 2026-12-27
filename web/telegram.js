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
  const copyButton = document.getElementById("telegram-copy-button");
  const hint = document.getElementById("telegram-draft-hint");
  copy.addEventListener("click", () => copy.select());
  copyButton.addEventListener("click", async () => {
    const text = copy.value;
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      // Some mobile WebViews deny clipboard access even on a direct tap.
      if (!dialog.open || copy.value !== text) return;
      copy.focus();
      copy.select();
      copyButton.textContent = WarzoneLocale.text("telegram_copy_manual");
      return;
    }
    if (dialog.open && copy.value === text)
      copyButton.textContent = WarzoneLocale.text("telegram_copied");
  });
  for (const type of ["keydown", "keypress", "keyup", "mousedown", "mouseup", "wheel"]) {
    dialog.addEventListener(type, (event) => event.stopPropagation());
  }
  function openInTelegram(href) {
    const app = window.WarzoneTelegram && window.Telegram?.WebApp;
    if (!app?.openTelegramLink) return false;
    try {
      return app.openTelegramLink(href) !== false;
    } catch {
      return false;
    }
  }
  retry.addEventListener("click", (event) => {
    if (openInTelegram(retry.href)) event.preventDefault();
  });
  function openTab(href) {
    let tab;
    try {
      tab = window.open("about:blank", "_blank");
      if (tab && !tab.closed) {
        tab.opener = null;
        tab.location.replace(href);
        return true;
      }
    } catch {
      try {
        tab?.close();
      } catch {
        // A sandboxed WebView can also refuse access to the blank tab.
      }
    }
    return false;
  }
  let lastInvite;
  return (href) => {
    if (!href.startsWith("https://t.me/")) return false;
    const draft = new URL(href).searchParams.get("text");
    // Neither Telegram nor a browser can confirm insertion of a draft. If
    // the player retries the same invitation, offer the exact command too.
    const retryInvite = draft && lastInvite === href;
    lastInvite = undefined;
    if (!retryInvite && (openInTelegram(href) || openTab(href))) {
      if (draft) lastInvite = href;
      return true;
    }
    retry.href = href;
    hint.hidden = !draft;
    copy.value = draft || href;
    copyButton.textContent = WarzoneLocale.text("telegram_copy");
    if (!dialog.open) dialog.showModal();
    retry.focus();
    return true;
  };
})();
