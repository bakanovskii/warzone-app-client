const canvas = document.querySelector("#canvas");
const statusText = document.querySelector("#status");
let game;
let running = false;
const loadingStatus = document.querySelector("#loading-status");
const downloads = { wasm: 0, data: 0 };
const assetVersions = __ASSET_VERSIONS__;
const gameFileSizes = __GAME_FILE_SIZES__;
const gameFileManifest = __GAME_FILE_MANIFEST__;
const asset = (name) => `${name}?v=${assetVersions[name]}`;
const gameAssets = window.WarzoneAssets.create({ files: gameFileManifest, urlFor: asset });
const loader = document.querySelector("#loading");
const stage = document.querySelector("#game-stage");
const phone = () =>
  matchMedia("(pointer: coarse)").matches && Math.min(innerWidth, innerHeight) <= 600;
const telegram = window.WarzoneTelegram;
const inset = (side) => telegram?.inset(side) || 0;
const stageSize = () => {
  const w = Math.max(1, innerWidth - inset("left") - inset("right"));
  const h = Math.max(1, innerHeight - inset("top") - inset("bottom"));
  const rotate =
    phone() &&
    innerHeight > innerWidth &&
    (document.body.classList.contains("launching") || document.body.classList.contains("playing"));
  return rotate ? [h, w, true] : [w, h, false];
};
const fitStage = () => {
  const [width, height, rotated] = stageSize();
  stage.classList.toggle("rotated", rotated);
  stage.style.left = `${inset("left") + (rotated ? height / 2 : 0)}px`;
  stage.style.top = `${inset("top") + (rotated ? width / 2 : 0)}px`;
  stage.style.width = `${width}px`;
  stage.style.height = `${height}px`;
};
// In portrait Safari the game surface turns, rather than asking iOS for an
// unsupported orientation lock. Convert visual touches back into stage axes.
const stagePoint = (x, y) =>
  stage.classList.contains("rotated")
    ? [y - inset("top"), innerWidth - inset("right") - x]
    : [x - inset("left"), y - inset("top")];
const canvasPoint = (x, y) => {
  if (!stage.classList.contains("rotated")) return [x, y];
  const [sx, sy] = stagePoint(x, y),
    rect = canvas.getBoundingClientRect();
  return [
    rect.left + (sx / stage.clientWidth) * rect.width,
    rect.top + (sy / stage.clientHeight) * rect.height,
  ];
};
const fitLoader = () => {
  fitStage();
  const [viewWidth, viewHeight] = stageSize();
  const aspect = viewWidth / viewHeight;
  const [layout, width, height] =
    aspect <= 1.4 ? ["ipad", 512, 384] : aspect <= 1.5 ? ["phone", 480, 320] : ["long", 568, 320];
  loader.dataset.layout = layout;
  loader.style.setProperty("--loading-scale", Math.min(viewWidth / width, viewHeight / height));
};
fitLoader();
addEventListener("resize", fitLoader);

const preferLandscape = async () => {
  if (!matchMedia("(pointer: coarse)").matches || !screen.orientation?.lock) return;
  try {
    // Installed PWAs can lock directly; normal Android tabs require fullscreen.
    if (
      !telegram &&
      !matchMedia("(display-mode: standalone)").matches &&
      !document.fullscreenElement
    ) {
      await document.documentElement.requestFullscreen?.();
    }
    await screen.orientation.lock("landscape");
  } catch {
    // iOS and unsupported browsers keep control of physical screen orientation.
  }
};
const showProgress = (label, phase, loaded, total) => {
  loadingStatus.textContent = label;
  if (phase && total) downloads[phase] = loaded / total;
  const value = downloads.wasm * 0.08 + downloads.data * 0.92;
  document.querySelector("#progress").value = value;
  document.querySelector("#percent").textContent = `${Math.floor(value * 100)}%`;
};
let scriptPromise;
const loadRuntimeScript = (url, integrity) =>
  new Promise((resolve, reject) => {
    const script = document.createElement("script");
    script.integrity = integrity;
    script.src = url;
    script.onload = resolve;
    script.onerror = () => {
      script.remove();
      reject(
        Error("Не удалось загрузить совместимую версию клиента. Обнови страницу и повтори запуск."),
      );
    };
    document.head.append(script);
  });
async function loadGameRuntime() {
  const hash = gameFileManifest["game.js"].sha256;
  const bytes = hash.match(/../g).map((pair) => Number.parseInt(pair, 16));
  const integrity = `sha256-${btoa(String.fromCharCode(...bytes))}`;
  try {
    await loadRuntimeScript(asset("game.js"), integrity);
  } catch {
    // Omit the version parameter on retry to bypass the service worker cache.
    await loadRuntimeScript(`game.js?wz-runtime-retry=${Date.now()}`, integrity);
  }
}
const loadScript = () =>
  (scriptPromise ??= loadGameRuntime().catch((error) => {
    scriptPromise = undefined;
    throw error;
  }));
async function downloadGameFile(name, phase) {
  showProgress("Загружаем файлы игры…", phase, 0, gameFileSizes[name]);
  return gameAssets.download(name, {
    progress: ({ loaded, total, local, retry }) => {
      const label = retry
        ? "Связь прервалась. Продолжаем загрузку…"
        : local
          ? "Читаем файлы с устройства…"
          : "Загружаем файлы игры…";
      showProgress(label, phase, loaded, total);
    },
  });
}
const size = () => {
  const [width, height] = stageSize();
  // Keep the aspect ratio and use Retina pixels, with a bounded GPU surface.
  const ratio = Math.min(devicePixelRatio || 1, 3, 3840 / width, 2160 / height);
  return [Math.max(1, Math.round(width * ratio)), Math.max(1, Math.round(height * ratio))];
};
// Only the current tab needs this marker. Never persist errors or account data.
const playMarker = "warzone.playing";
function markPlayback(value) {
  try {
    if (value) sessionStorage.setItem(playMarker, value);
    else sessionStorage.removeItem(playMarker);
  } catch {
    // Storage can be disabled. Diagnostics must never block play.
  }
}
function interruptedPlayback() {
  try {
    const last = sessionStorage.getItem(playMarker);
    markPlayback(null);
    if (!last || sessionStorage.getItem("warzone.updateResume")) return "";
    if (last === "webgl") return "Перед перезагрузкой игра потеряла связь с видеоустройством.";
    if (document.wasDiscarded) return "Браузер выгрузил страницу с игрой.";
    return "Страница открылась заново после прерывания игры.";
  } catch {
    return "";
  }
}
statusText.textContent = interruptedPlayback();
addEventListener("warzone-frame", () => markPlayback("playing"));
addEventListener("pagehide", () => markPlayback(null));
addEventListener("pageshow", ({ persisted }) => {
  if (persisted && running) markPlayback("playing");
});
canvas.addEventListener("webglcontextlost", () => {
  if (running) markPlayback("webgl");
});
canvas.addEventListener("webglcontextrestored", () => {
  if (running) markPlayback("playing");
});

const fail = (error) => {
  markPlayback(null);
  console.error(error);
  const message = String(error?.message || error);
  statusText.textContent = message.includes("уже открыта")
    ? "Игра уже открыта в другой вкладке. Закрой её, чтобы продолжить здесь."
    : running
      ? `Игра остановилась. ${message}`
      : `Не удалось запустить игру: ${message}`;
  statusText.classList.add("error");
  running = false;
  canvas.hidden = true;
  globalThis.WarzoneNicknameHovered = false;
  document.querySelector("#hud-nickname").hidden = true;
  const nickname = document.querySelector("#nickname-dialog");
  if (nickname.open) nickname.close();
  document.querySelector("#toolbar").hidden = true;
  stage.classList.remove("map-toolbar-hidden");
  document.querySelector("#loading").hidden = true;
  document.querySelector("#welcome").hidden = false;
  document.body.classList.remove("launching", "playing");
  fitLoader();
};

async function launch() {
  await window.WarzoneCache?.pause?.();
  statusText.textContent = "";
  statusText.classList.remove("error");
  document.querySelector("#welcome").hidden = true;
  document.querySelector("#loading").hidden = false;
  document.body.classList.add("launching");
  fitLoader();
  void preferLandscape();
  downloads.wasm = downloads.data = 0;
  showProgress("Загружаем профиль…");
  // Resume audio in the actual user gesture, before downloading the module.
  window.WarzoneAudio.init();
  let stopPresence;
  // Keep one live game session per origin and browser.
  const play = async () => {
    let runtimeError, stopRuntime;
    const stopped = new Promise((_, reject) => {
      stopRuntime = reject;
    });
    // Aborts can happen before factory initialization has finished.
    stopped.catch(() => {});
    // Finish the small authenticated response before large asset downloads
    // compete for the phone's connection and the profile's request deadline.
    const onlineProfile = await window.WarzoneOnline.api("profile?playing=true");
    const receivedAt = Date.now();
    const info = JSON.parse(onlineProfile);
    // Keep the server clock running while the game files download and compile.
    const clockOffset = info.now_ms - receivedAt;
    void window.WarzoneOnline.loadPlayerCode?.(info.revision);
    stopPresence = window.WarzoneOnline.trackPresence(() => game?.warzoneOnline);
    showProgress("Загружаем WASM-клиент…");
    const wasmModule = await Promise.all([
      loadScript(),
      downloadGameFile("game.wasm", "wasm"),
    ]).then(([, bytes]) => {
      showProgress("Компилируем WASM-клиент…");
      return WebAssembly.compile(bytes);
    });
    // Compilation can use substantial temporary memory. Wait before reserving
    // the large resource buffer, especially on 32-bit mobile browsers.
    const packageData = await downloadGameFile("game.data", "data");
    showProgress("Подготавливаем игру…");
    const [width, height] = size();
    canvas.width = width;
    canvas.height = height;
    const runtime = createWarzone({
      canvas,
      noInitialRun: true,
      instantiateWasm: (imports, receive) => {
        // Older Chromium limits the synchronous constructor on the main thread.
        WebAssembly.instantiate(wasmModule, imports)
          .then((instance) => receive(instance, wasmModule))
          .catch(stopRuntime);
        return {};
      },
      getPreloadedPackage: () => packageData.buffer,
      locateFile: asset,
      print: (line) => console.log(line),
      printErr: (line) => {
        console.error(line);
        if (line.startsWith("warzone-app-client: ")) {
          runtimeError = Error(line.slice("warzone-app-client: ".length));
          stopRuntime(runtimeError);
        }
      },
      setStatus: (text) => {
        const bytes = text.match(/\((\d+)\/(\d+)\)/);
        if (bytes)
          showProgress("Загружаем игровые ресурсы…", "data", Number(bytes[1]), Number(bytes[2]));
      },
      monitorRunDependencies: (left) => {
        if (!left) showProgress("Подготавливаем игру…");
      },
      onAbort: (error) => stopRuntime(Error(String(error))),
    });
    // A rejected instantiation never calls receive, so the factory could keep waiting.
    game = await Promise.race([runtime, stopped]);
    game.warzoneOnline = { revision: info.revision, clockOffset };
    game.FS.mkdirTree("/online");
    game.FS.writeFile("/online/profile.json", onlineProfile);
    document.querySelector("#welcome").hidden = true;
    canvas.hidden = false;
    running = true;
    canvas.focus();
    showProgress("Открываем карту…", "data", 1, 1);
    // A rotation can happen while the large data package is being loaded.
    const [readyWidth, readyHeight] = size();
    game.setCanvasSize(readyWidth, readyHeight);
    const exitCode = game.callMain([
      "--pack",
      "/assets",
      "--profile",
      "/online",
      "--window-size",
      `${readyWidth}x${readyHeight}`,
    ]);
    if (exitCode) throw runtimeError || Error("Игра завершилась с ошибкой.");
    // Avoid fetching/caching the large IPA package alongside initial WASM
    // compilation and MEMFS population on memory-constrained devices.
    if ("serviceWorker" in navigator && isSecureContext) {
      setTimeout(() => void registerGameCache(), 5000);
    }
    // Asyncify may return control while the Rust loop is suspended. Retain lock.
    await stopped;
  };
  try {
    if (navigator.locks) {
      // Keep the lock shared with tabs running an earlier online client.
      await navigator.locks.request("warzone-save-main", { ifAvailable: true }, async (lock) => {
        if (!lock) throw Error("Игра уже открыта в другой вкладке");
        return play();
      });
    } else {
      throw Error("Для запуска игры открой сайт в актуальном Safari, Chrome или Firefox.");
    }
  } catch (error) {
    fail(error);
  } finally {
    stopPresence?.();
  }
}
window.WarzoneLaunch = launch;

const welcomeScreen = document.querySelector("#welcome");
const settingsDialog = document.querySelector("#game-settings");
document
  .querySelector("#open-settings")
  .addEventListener("click", () => settingsDialog.showModal());

for (const dialog of document.querySelectorAll(".game-dialog:not(#client-update)")) {
  let pressedOutside = false;

  function isBackdrop(event) {
    if (event.target !== dialog) return false;
    const { left, right, top, bottom } = dialog.getBoundingClientRect();
    return (
      event.clientX < left ||
      event.clientX >= right ||
      event.clientY < top ||
      event.clientY >= bottom
    );
  }

  dialog.addEventListener("pointerdown", (event) => {
    pressedOutside = event.isPrimary && event.button === 0 && isBackdrop(event);
  });
  dialog.addEventListener("pointercancel", () => {
    pressedOutside = false;
  });
  dialog.addEventListener("click", (event) => {
    if (pressedOutside && isBackdrop(event) && !dialog.querySelector(".dialog-close").disabled)
      dialog.close("backdrop");
    pressedOutside = false;
  });
  dialog.querySelector(".dialog-close").addEventListener("click", () => dialog.close("button"));
}

const menuClick = new Audio(asset("menu-click.mp3"));
menuClick.preload = "auto";
function playMenuClick() {
  const level = volume.valueAsNumber / 100;
  if (!level) return;
  menuClick.volume = level;
  menuClick.currentTime = 0;
  void menuClick.play().catch(() => {});
}
document.addEventListener(
  "click",
  (event) => {
    if (!event.isTrusted) return;
    const control = event.target.closest?.(
      'button, a[href], input[type="button"], input[type="submit"], [role="button"]',
    );
    if (control && control !== handle && !control.matches(':disabled, [aria-disabled="true"]'))
      playMenuClick();
  },
  { capture: true },
);

document.querySelector("#fullscreen").onclick = async () => {
  try {
    if (document.fullscreenElement) await document.exitFullscreen();
    else if (document.webkitFullscreenElement) await document.webkitExitFullscreen();
    else if (telegram?.toggle()) return;
    else if (document.documentElement.requestFullscreen)
      await document.documentElement.requestFullscreen();
    else document.documentElement.webkitRequestFullscreen?.();
  } catch (error) {
    console.warn("Fullscreen:", error);
  }
};
const fullscreenState = () => {
  const active = !!(
    telegram?.active ||
    document.fullscreenElement ||
    document.webkitFullscreenElement
  );
  const button = document.querySelector("#fullscreen");
  button.setAttribute("aria-pressed", String(active));
  button
    .querySelector("path")
    .setAttribute(
      "d",
      active ? "M3 8h5V3m8 0v5h5M3 16h5v5m8 0v-5h5" : "M8 3H3v5m13-5h5v5M3 16v5h5m8 0h5v-5",
    );
};
document.addEventListener("fullscreenchange", fullscreenState);
document.addEventListener("webkitfullscreenchange", fullscreenState);
const mouse = (type, x, y, buttons) => {
  // SDL's Emscripten button callback reads the cached mouse position, rather
  // than the coordinates on the down/up event. A tap has no preceding move.
  if (type !== "mousemove") mouse("mousemove", x, y, type === "mouseup" ? 1 : 0);
  canvas.dispatchEvent(
    new MouseEvent(type, {
      clientX: x,
      clientY: y,
      button: 0,
      buttons,
      bubbles: true,
      cancelable: true,
    }),
  );
};
for (const type of ["mousedown", "mouseup", "mousemove"]) {
  canvas.addEventListener(
    type,
    (event) => {
      if (!stage.classList.contains("rotated") || !event.isTrusted) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      mouse(type, ...canvasPoint(event.clientX, event.clientY), event.buttons);
    },
    true,
  );
}
// Touch taps synthesise SDL mouse events too. Keep the larger touch hit area.
canvas.addEventListener("pointerdown", (event) => {
  window.WarzoneTouchTap = event.pointerType === "touch";
});
const zoom = (amount, x = innerWidth / 2, y = innerHeight / 2) => {
  mouse("mousemove", x, y, 0);
  canvas.dispatchEvent(
    new WheelEvent("wheel", {
      clientX: x,
      clientY: y,
      deltaY: amount,
      bubbles: true,
      cancelable: true,
    }),
  );
};
document.querySelector("#zoom-in").onclick = () => zoom(-100);
document.querySelector("#zoom-out").onclick = () => zoom(100);
canvas.addEventListener(
  "wheel",
  (event) => {
    if (!stage.classList.contains("rotated") || !event.isTrusted) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    zoom(event.deltaY, ...canvasPoint(event.clientX, event.clientY));
  },
  { capture: true, passive: false },
);
let resizeFrame,
  lastRotation = stage.classList.contains("rotated");
const resizeGame = () => {
  cancelAnimationFrame(resizeFrame);
  resizeFrame = requestAnimationFrame(() => {
    const wasRotated = lastRotation;
    fitLoader();
    lastRotation = stage.classList.contains("rotated");
    positionToolbar();
    if (!game) return;
    const [width, height] = size();
    if (canvas.width !== width || canvas.height !== height || wasRotated !== lastRotation) {
      game._wz_cancel_pointer();
      dragging = false;
      lastDistance = 0;
      game.setCanvasSize(width, height);
    }
  });
};
addEventListener("resize", resizeGame);
addEventListener("warzone-telegram-layout", () => {
  fullscreenState();
  resizeGame();
});
fullscreenState();
visualViewport?.addEventListener("resize", resizeGame);
screen.orientation?.addEventListener("change", resizeGame);

const toolbar = document.querySelector("#toolbar");
const handle = document.querySelector("#toolbar-handle");
const actions = document.querySelector("#toolbar-actions");
const tabList = actions.querySelector('[role="tablist"]');
const tabs = Array.from(tabList.querySelectorAll('[role="tab"]'));
function selectToolbarTab(selected) {
  for (const tab of tabs) {
    const active = tab === selected;
    tab.tabIndex = active ? 0 : -1;
    tab.setAttribute("aria-selected", String(active));
    document.getElementById(tab.getAttribute("aria-controls")).hidden = !active;
  }
  actions.scrollTop = 0;
  selected.focus({ preventScroll: true });
}
for (const tab of tabs) tab.addEventListener("click", () => selectToolbarTab(tab));
tabList.addEventListener("keydown", (event) => {
  const index = tabs.indexOf(event.target);
  if (index < 0) return;
  const next = {
    Home: 0,
    End: tabs.length - 1,
    ArrowLeft: (index + tabs.length - 1) % tabs.length,
    ArrowRight: (index + 1) % tabs.length,
  }[event.key];
  if (next === undefined) return;
  event.preventDefault();
  selectToolbarTab(tabs[next]);
});

function updateSlider(input, output) {
  const percent = `${input.value}%`;
  output.textContent = percent;
  input.setAttribute("aria-valuetext", percent);
  const progress =
    (input.valueAsNumber - Number(input.min)) / (Number(input.max) - Number(input.min));
  input.style.setProperty("--progress", `${progress * 100}%`);
}
const volume = document.querySelector("#game-volume");
const volumeValue = document.querySelector("#game-volume-value");
const volumeKey = "warzone-volume";
try {
  const stored = localStorage.getItem(volumeKey);
  if (stored !== null) volume.value = stored;
} catch {}
function applyVolume() {
  updateSlider(volume, volumeValue);
  window.WarzoneAudio.setVolume(volume.valueAsNumber / 100);
}
volume.addEventListener("input", applyVolume);
volume.addEventListener("change", () => {
  try {
    localStorage.setItem(volumeKey, volume.value);
  } catch {}
});
applyVolume();
const timerSize = document.querySelector("#map-timer-size");
const timerSizeValue = document.querySelector("#map-timer-size-value");
let storedTimerSize = null;
try {
  storedTimerSize = localStorage.getItem("warzone-map-timer-size");
  if (storedTimerSize !== null) timerSize.value = storedTimerSize;
} catch {}
function applyTimerSize(configured) {
  window.WarzoneMapTimerSize = configured ? timerSize.valueAsNumber : undefined;
  updateSlider(timerSize, timerSizeValue);
}
timerSize.addEventListener("input", () => applyTimerSize(true));
timerSize.addEventListener("change", () => {
  try {
    localStorage.setItem("warzone-map-timer-size", timerSize.value);
  } catch {}
});
applyTimerSize(storedTimerSize !== null);

const panelSetting = document.getElementById("top-panel-setting");
const panelSize = document.getElementById("top-panel-size");
const panelValue = document.getElementById("top-panel-value");
const panelAuto = document.getElementById("top-panel-auto");
const panelKey = "warzone-top-panel-percent";
try {
  const saved = Number(localStorage.getItem(panelKey));
  if (saved >= Number(panelSize.min) && saved <= Number(panelSize.max)) {
    panelSize.value = String(saved);
  }
} catch {}
function applyPanelSize() {
  const percent = panelSize.valueAsNumber;
  window.WarzoneTopPanelPercent = percent;
  updateSlider(panelSize, panelValue);
  panelAuto.disabled = percent === 100;
}
function savePanelSize() {
  applyPanelSize();
  try {
    if (panelAuto.disabled) localStorage.removeItem(panelKey);
    else localStorage.setItem(panelKey, panelSize.value);
  } catch {}
}
panelSize.addEventListener("input", applyPanelSize);
panelSize.addEventListener("change", savePanelSize);
panelAuto.addEventListener("click", () => {
  panelSize.value = "100";
  savePanelSize();
  panelSize.focus({ preventScroll: true });
});
applyPanelSize();

function updateSwitch(button, enabled) {
  const title = button.querySelector("[data-en]");
  const label = button.querySelector('[aria-hidden="true"]');
  title.dataset.ru ??= title.textContent;
  button.setAttribute("aria-checked", String(enabled));
  if (game?.warzoneEnglish) {
    title.textContent = title.dataset.en;
    label.textContent = enabled ? "On" : "Off";
  } else {
    title.textContent = title.dataset.ru;
    label.textContent = enabled ? "Вкл." : "Выкл.";
  }
}
function bindLocalSwitch(id, key, apply, seasonEnd) {
  const button = document.getElementById(id);
  const defaultOn = button.getAttribute("aria-checked") === "true";
  let storageKey, enabled;
  const render = () => {
    apply?.(enabled);
    updateSwitch(button, enabled);
  };
  const read = () => {
    // At season end start off, keeping a separate preference for manual reactivation.
    const ended = seasonEnd && Date.now() + (game?.warzoneOnline?.clockOffset ?? 0) >= seasonEnd;
    const current = ended ? `${key}-offseason` : key;
    if (current !== storageKey) {
      storageKey = current;
      enabled = !ended && defaultOn;
      try {
        const stored = localStorage.getItem(storageKey);
        if (stored === "1" || stored === "0") enabled = stored === "1";
      } catch {}
      render();
    }
    return enabled;
  };
  window.addEventListener("warzone-preferences", () => updateSwitch(button, read()));
  button.addEventListener("click", () => {
    enabled = !read();
    render();
    try {
      localStorage.setItem(storageKey, enabled ? "1" : "0");
    } catch {}
  });
  read();
  return read;
}
bindLocalSwitch("new-interface", "warzone-new-interface", (enabled) => {
  window.WarzoneNewInterface = enabled;
});
window.WarzoneWinter = bindLocalSwitch(
  "winter-base",
  "warzone-winter-base",
  null,
  Date.parse("2027-03-01T00:00:00+03:00"),
);
bindLocalSwitch("idle-markers", "warzone-idle-markers", (enabled) => {
  window.WarzoneIdleMarkers = enabled;
});
bindLocalSwitch("death-camera", "warzone-death-camera", (enabled) => {
  window.WarzoneDeathCamera = enabled;
});
bindLocalSwitch("wounded-health", "warzone-show-wounded-health", (enabled) => {
  window.WarzoneShowWoundedHealth = enabled;
});
bindLocalSwitch("pvp-deselect-unit", "warzone-pvp-deselect-unit", (enabled) => {
  window.WarzonePvpDeselectUnit = enabled;
});
const profileSwitches = [
  ["building-timers", "buildings"],
  ["unit-timers", "units"],
  ["play-music", "music"],
  ["play-sound", "sound"],
];
function updatePanelSetting() {
  panelSetting.hidden = !game?.warzoneHasTopPanel;
}
function updateProfileSwitches() {
  window.WarzoneWinter();
  updatePanelSetting();
  const english = game?.warzoneEnglish;
  const rename = english ? "Change nickname" : "Изменить ник";
  document.getElementById("hud-nickname").setAttribute("aria-label", rename);
  document.getElementById("nickname-dialog").lang = english ? "en" : "ru";
  document.getElementById("nickname-title").textContent = rename;
  document
    .getElementById("nickname-close")
    .setAttribute("aria-label", english ? "Close" : "Закрыть");
  document.getElementById("nickname-hint").textContent = english
    ? "2 to 18 characters"
    : "От 2 до 18 символов";
  document.getElementById("friends-nickname-cancel").textContent = english ? "Cancel" : "Отмена";
  document.getElementById("friends-nickname-save").textContent = english ? "Save" : "Сохранить";
  const label = english ? "Map settings" : "Настройки карты";
  toolbar.lang = english ? "en" : "ru";
  toolbar.setAttribute("aria-label", english ? "Game controls" : "Управление игрой");
  handle.setAttribute("aria-label", label);
  handle.title = `${label} — ${english ? "drag to move" : "потяни, чтобы переместить"}`;
  tabList.setAttribute("aria-label", label);
  panelAuto.title = english ? "Restore automatic size" : "Вернуть авторазмер";
  for (const title of actions.querySelectorAll("[data-toolbar-en]")) {
    title.dataset.ru ??= title.textContent;
    title.textContent = english ? title.dataset.toolbarEn : title.dataset.ru;
  }
  for (const [id, kind] of profileSwitches) {
    const button = document.getElementById(id);
    const enabled = game?.warzonePreferences?.[kind];
    updateSwitch(button, enabled ?? true);
    button.setAttribute(
      "aria-disabled",
      String(typeof enabled !== "boolean" || !!game?.warzonePreferenceRequest),
    );
  }
}
window.addEventListener("warzone-preferences", updateProfileSwitches);
for (const [id, kind] of profileSwitches) {
  document.getElementById(id).addEventListener("click", (event) => {
    if (event.currentTarget.getAttribute("aria-disabled") === "true") return;
    game.warzonePreferenceRequest = kind;
    updateProfileSwitches();
  });
}
const giftButton = document.getElementById("test-gift");
giftButton.addEventListener("click", async () => {
  if (giftButton.disabled || giftButton.hidden || !game?.warzoneOnline) return;
  const result = document.getElementById("test-gift-result");
  giftButton.disabled = true;
  result.hidden = true;
  try {
    if (await window.WarzoneOnline.testGift(game.warzoneOnline)) {
      openToolbar(false);
    } else {
      result.textContent = game.warzoneEnglish
        ? "Gift queued. Return to your base to collect it."
        : "Подарок в очереди. Вернись на базу, чтобы его получить.";
      result.hidden = false;
    }
  } catch {
    result.textContent = game.warzoneEnglish
      ? "Could not confirm the gift. Try again."
      : "Не удалось подтвердить выдачу. Попробуй ещё раз.";
    result.hidden = false;
  } finally {
    giftButton.disabled = false;
  }
});
const safeArea = document.querySelector("#stage-safe-area");
let toolbarPrefs = {};
try {
  toolbarPrefs = JSON.parse(localStorage.getItem("warzone-toolbar") || "{}");
} catch {}
if (!toolbarPrefs || typeof toolbarPrefs !== "object") toolbarPrefs = {};
let toolbarCollapsed = true;
const toolbarBounds = () => {
  const css = getComputedStyle(safeArea);
  const inset = (name) => parseFloat(css[name]) || 8;
  return {
    left: inset("left"),
    top: inset("top"),
    right: stage.clientWidth - inset("right"),
    bottom: stage.clientHeight - inset("bottom"),
  };
};
window.addEventListener("warzone-toolbar-layout", positionToolbar);
function positionToolbar() {
  actions.hidden = toolbarCollapsed;
  handle.setAttribute("aria-expanded", String(!toolbarCollapsed));
  if (toolbar.hidden) return;
  const { left, top, right, bottom } = toolbarBounds();
  const width = handle.offsetWidth;
  const height = handle.offsetHeight;
  const travelX = Math.max(0, right - left - width);
  const travelY = Math.max(0, bottom - top - height);
  const fraction = (n, fallback) => (Number.isFinite(n) ? Math.min(1, Math.max(0, n)) : fallback);
  const defaultX = game?.warzoneHasTopPanel ? 0.935 : game?.warzoneOnline ? 0.72 : 1;
  // Rust supplies the actual width of the raid loot panel as a fraction
  // of the canvas. A manually positioned handle always keeps its anchor.
  const inset = (game?.warzoneLootInset || 0) * stage.clientWidth;
  const autoX = Math.min(defaultX, Math.max(0, 1 - inset / Math.max(1, travelX)));
  const x = left + travelX * fraction(toolbarPrefs.x, autoX);
  const panelBottom = panelSetting.hidden
    ? 72
    : Math.max(
        72,
        Math.min(
          stage.clientWidth / 760,
          1.5 * Math.max(1, window.WarzoneTopPanelPercent / 100),
          stage.clientHeight / 320,
        ) * 64,
      );
  const y =
    top + travelY * fraction(toolbarPrefs.y, Math.min(1, panelBottom / Math.max(1, travelY)));
  toolbar.style.left = `${x}px`;
  toolbar.style.top = `${y}px`;
  if (toolbarCollapsed) return;

  const spacing = 6;
  const roomBelow = bottom - y - height - spacing;
  const roomAbove = y - top - spacing;
  const roomLeft = x - left - spacing;
  const roomRight = right - x - width - spacing;
  const sideRoom = Math.max(roomLeft, roomRight);
  // Keep the tabs and the drag handle stationary when the active panel changes.
  const beside = bottom - top < 470 && sideRoom >= 240;
  actions.style.maxWidth = `${Math.max(0, beside ? sideRoom : right - left)}px`;
  if (beside) {
    actions.style.maxHeight = `${bottom - top}px`;
    actions.style.left = `${roomLeft >= roomRight ? -actions.offsetWidth - spacing : width + spacing}px`;
    actions.style.top = `${top - y}px`;
    actions.style.bottom = "auto";
    return;
  }
  const openBelow = roomBelow >= roomAbove;
  actions.style.maxHeight = `${Math.max(0, openBelow ? roomBelow : roomAbove)}px`;
  const menuX = Math.max(
    left,
    Math.min(x + width - actions.offsetWidth, right - actions.offsetWidth),
  );
  actions.style.left = `${menuX - x}px`;
  actions.style.top = openBelow ? `${height + spacing}px` : "auto";
  actions.style.bottom = openBelow ? "auto" : `${height + spacing}px`;
}
const saveToolbar = () => {
  toolbarPrefs.collapsed = toolbarCollapsed;
  try {
    localStorage.setItem("warzone-toolbar", JSON.stringify(toolbarPrefs));
  } catch {}
};
let toolbarDrag,
  toolbarMoved = false;
handle.addEventListener("pointerdown", (event) => {
  if (!event.isPrimary || event.button !== 0) return;
  toolbarMoved = false;
  toolbarDrag = {
    pointerId: event.pointerId,
    point: stagePoint(event.clientX, event.clientY),
    x: toolbar.offsetLeft,
    y: toolbar.offsetTop,
  };
  handle.setPointerCapture(event.pointerId);
});
handle.addEventListener("pointermove", (event) => {
  if (toolbarDrag?.pointerId !== event.pointerId) return;
  const point = stagePoint(event.clientX, event.clientY);
  const dx = point[0] - toolbarDrag.point[0],
    dy = point[1] - toolbarDrag.point[1];
  if (!toolbarMoved && Math.hypot(dx, dy) < 6) return;
  toolbarMoved = true;
  const { left, top, right, bottom } = toolbarBounds();
  const lastX = Math.max(left, right - handle.offsetWidth);
  const lastY = Math.max(top, bottom - handle.offsetHeight);
  const x = Math.min(lastX, Math.max(left, toolbarDrag.x + dx));
  const y = Math.min(lastY, Math.max(top, toolbarDrag.y + dy));
  toolbarPrefs.x = (x - left) / Math.max(1, lastX - left);
  toolbarPrefs.y = (y - top) / Math.max(1, lastY - top);
  positionToolbar();
});
for (const type of ["pointerup", "pointercancel", "lostpointercapture"])
  handle.addEventListener(type, (event) => {
    if (toolbarDrag?.pointerId !== event.pointerId) return;
    if (toolbarMoved) saveToolbar();
    toolbarDrag = null;
  });
function openToolbar(open) {
  toolbarCollapsed = !open;
  positionToolbar();
  saveToolbar();
}
handle.addEventListener("click", (event) => {
  if (toolbarMoved && event.detail !== 0) {
    toolbarMoved = false;
    return;
  }
  toolbarMoved = false;
  if (event.isTrusted) playMenuClick();
  openToolbar(toolbarCollapsed);
});
document.addEventListener(
  "pointerdown",
  (event) => {
    if (!toolbarCollapsed && !toolbar.contains(event.target)) openToolbar(false);
  },
  true,
);
toolbar.addEventListener("keydown", (event) => {
  if (event.key !== "Escape" || toolbarCollapsed) return;
  event.preventDefault();
  event.stopPropagation();
  openToolbar(false);
  handle.focus();
});
// Keep toolbar input out of the game controls.
for (const type of [
  "keydown",
  "keypress",
  "keyup",
  "mousedown",
  "mouseup",
  "mousemove",
  "pointerdown",
  "pointerup",
  "pointermove",
  "touchstart",
  "touchmove",
  "touchend",
  "wheel",
])
  toolbar.addEventListener(type, (event) => event.stopPropagation());
// A single finger taps/drags; two fingers zoom. Cancel captures before pinch,
// preventing an accidental placement, purchase or selection on the first finger.
let lastDistance = 0,
  dragging = false;
const gap = (list) =>
  Math.hypot(list[0].clientX - list[1].clientX, list[0].clientY - list[1].clientY);
for (const name of ["touchstart", "touchmove", "touchend", "touchcancel"]) {
  canvas.addEventListener(
    name,
    (event) => {
      event.preventDefault();
      event.stopImmediatePropagation();
      if (!running) return;
      const touches = event.touches;
      if (touches.length >= 2) {
        if (dragging) {
          game._wz_cancel_pointer();
          const p = touches[0];
          mouse("mouseup", ...canvasPoint(p.clientX, p.clientY), 0);
          dragging = false;
        }
        const distance = gap(touches);
        if (lastDistance && name === "touchmove")
          zoom(
            -Math.log(distance / lastDistance) * 500,
            ...canvasPoint(
              (touches[0].clientX + touches[1].clientX) / 2,
              (touches[0].clientY + touches[1].clientY) / 2,
            ),
          );
        lastDistance = distance;
        return;
      }
      if (lastDistance) {
        lastDistance = 0;
        return;
      }
      if (touches.length === 1) {
        const p = touches[0];
        if (name === "touchstart") {
          window.WarzoneTouchTap = true;
          dragging = true;
          mouse("mousedown", ...canvasPoint(p.clientX, p.clientY), 1);
        } else if (name === "touchmove" && dragging)
          mouse("mousemove", ...canvasPoint(p.clientX, p.clientY), 1);
      } else if (dragging) {
        const p = event.changedTouches[0];
        if (name === "touchcancel") game._wz_cancel_pointer();
        mouse("mouseup", ...canvasPoint(p.clientX, p.clientY), 0);
        dragging = false;
      }
    },
    { capture: true, passive: false },
  );
}
addEventListener("warzone-frame", () => {
  document.querySelector("#loading").hidden = true;
  document.querySelector("#toolbar").hidden = false;
  updateProfileSwitches();
  document.body.classList.remove("launching");
  document.body.classList.add("playing");
  fitLoader();
  positionToolbar();
});
const resourceLabel = document.querySelector("#resource-status");
function resourceMessage(text, ready = false) {
  resourceLabel.textContent = text;
  resourceLabel.classList.toggle("is-ready", ready);
}
async function resourceState() {
  if (!isSecureContext || !("serviceWorker" in navigator)) {
    resourceMessage("Для сохранения файлов и установки нужен HTTPS или localhost.");
    return;
  }
  const registration = await navigator.serviceWorker.getRegistration();
  registration?.active?.postMessage({ type: "offline-status" });
}
async function registerGameCache() {
  try {
    const registration = await navigator.serviceWorker.register("sw.js");
    // A previously active worker is not reinstalled when the script is
    // unchanged. Explicitly repair evicted/missing cache entries in that case.
    if (!registration.installing && !registration.waiting)
      registration.active?.postMessage({ type: "offline-prepare" });
    await resourceState();
  } catch (error) {
    resourceMessage("Не удалось сохранить файлы игры.");
    console.error(error);
  }
}
if ("serviceWorker" in navigator) {
  navigator.serviceWorker.addEventListener("message", ({ data }) => {
    if (data?.type === "offline-ready") resourceMessage("Файлы игры сохранены", true);
    if (data?.type === "offline-progress")
      resourceMessage(`Сохраняем файлы игры: ${data.done} из ${data.total} файлов.`);
    if (data?.type === "offline-error") resourceMessage("Файлы игры сохранены не полностью.");
  });
  resourceState().catch(console.error);
}
const cacheDialog = document.querySelector("#cache-dialog");
const cacheStatus = document.querySelector("#cache-status");
const cacheProgress = document.querySelector("#cache-progress");
const cachePrepare = document.querySelector("#cache-prepare");
const cacheImport = document.querySelector("#cache-import");
const cachePause = document.querySelector("#cache-pause");
let cacheTask;
let cacheJob = Promise.resolve();
window.WarzoneCache = {
  pause: async () => {
    cacheTask?.abort();
    await cacheJob;
  },
};
const cacheWork = (work) => {
  if (cacheTask) return cacheJob;
  cacheJob = manageCache(work);
  return cacheJob;
};
const openCache = document.querySelector("#open-cache");
openCache.onclick = () => {
  settingsDialog.close();
  cacheDialog.returnValue = "";
  cacheDialog.showModal();
};
document.querySelector("#cache-bundle").href =
  `warzone-cache.wzcache?v=${assetVersions["game.data"]}${assetVersions["game.wasm"]}${assetVersions["game.js"]}`;
cacheDialog.addEventListener("close", () => {
  cacheTask?.abort();
  if (welcomeScreen.hidden) return;
  if (cacheDialog.returnValue === "backdrop") {
    document.querySelector("#open-settings").focus();
    return;
  }
  settingsDialog.showModal();
  openCache.focus();
});
cachePause.onclick = () => cacheTask?.abort();
const cacheMeter = ({ loaded, total }) => {
  cacheProgress.value = loaded / total;
  const mb = (n) => (n / 1048576).toFixed(1);
  cacheStatus.textContent = `${mb(loaded)} из ${mb(total)} МиБ · ${Math.floor((loaded / total) * 100)}%`;
};
async function manageCache(work) {
  if (cacheTask) return;
  const controller = new AbortController();
  cacheTask = controller;
  cachePrepare.disabled = cacheImport.disabled = true;
  cachePause.hidden = false;
  cacheProgress.hidden = false;
  cacheProgress.value = 0;
  cacheStatus.classList.remove("error");
  cacheStatus.textContent = "Подготавливаем файлы…";
  try {
    try {
      if (navigator.storage?.persist && !(await navigator.storage.persisted()))
        await navigator.storage.persist();
    } catch (error) {
      console.warn("Warzone persistent storage:", error);
    }
    const run = () => work(controller.signal);
    const result = navigator.locks
      ? await navigator.locks.request("warzone-game-files", { signal: controller.signal }, run)
      : await run();
    controller.signal.throwIfAborted();
    cacheStatus.textContent = result;
    cachePrepare.textContent = "Проверить кэш";
    void registerGameCache();
  } catch (error) {
    if (controller.signal.aborted) {
      cacheStatus.textContent = "Загрузка приостановлена. Готовые части сохранены.";
    } else {
      cacheStatus.textContent = String(error?.message || error);
      cacheStatus.classList.add("error");
    }
    cachePrepare.textContent = "Продолжить загрузку";
  } finally {
    cacheTask = null;
    cachePrepare.disabled = cacheImport.disabled = false;
    cachePause.hidden = true;
  }
}
cachePrepare.onclick = () =>
  cacheWork(async (signal) => {
    const total = Object.values(gameFileManifest).reduce((sum, file) => sum + file.size, 0);
    let previous = 0;
    for (const [name, file] of Object.entries(gameFileManifest)) {
      await gameAssets.download(name, {
        bytes: false,
        signal,
        progress: ({ loaded, retry }) => {
          cacheMeter({ loaded: previous + loaded, total });
          if (retry) cacheStatus.textContent += " · повторяем после обрыва";
        },
      });
      previous += file.size;
    }
    return "Файлы сохранены на устройстве. Можно запускать игру.";
  });
cacheImport.onclick = () => document.querySelector("#cache-file").click();
document.querySelector("#cache-file").onchange = (event) => {
  const file = event.target.files[0];
  event.target.value = "";
  if (!file) return;
  void cacheWork(async (signal) => {
    const result = await gameAssets.importFile(file, { signal, progress: cacheMeter });
    return result.skipped
      ? "Подходящие файлы импортированы. Обновления загрузятся при запуске игры."
      : "Кэш импортирован. Можно запускать игру.";
  });
};
let installPrompt;
const installButton = document.querySelector("#install");
const installStatus = document.querySelector("#install-status");
installButton.hidden = matchMedia("(display-mode: standalone)").matches || navigator.standalone;
addEventListener("beforeinstallprompt", (event) => {
  event.preventDefault();
  installPrompt = event;
  installButton.hidden = false;
  installStatus.textContent = "";
});
addEventListener("appinstalled", () => {
  installPrompt = null;
  installButton.hidden = true;
  installStatus.textContent = "Игра установлена.";
});
installButton.onclick = async () => {
  if (!installPrompt) {
    installStatus.textContent =
      "В меню браузера выбери «Установить приложение» или «На экран Домой», если там есть такой пункт.";
    return;
  }
  const prompt = installPrompt;
  installPrompt = null;
  installButton.disabled = true;
  try {
    await prompt.prompt();
    const choice = await prompt.userChoice;
    if (choice.outcome === "accepted") {
      installStatus.textContent = "Игра установлена.";
      installButton.hidden = true;
      navigator.storage?.persist?.().catch(console.error);
    }
  } catch {
    installStatus.textContent = "Не удалось открыть установку. Попробуй через меню браузера.";
  } finally {
    installButton.disabled = false;
  }
};
