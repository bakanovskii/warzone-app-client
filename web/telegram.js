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
