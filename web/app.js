const canvas = document.querySelector("#canvas");
const statusText = document.querySelector("#status");
let game,
  running = false,
  importedSave;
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
const stageSize = () => {
  const rotate =
    phone() &&
    innerHeight > innerWidth &&
    (document.body.classList.contains("launching") || document.body.classList.contains("playing"));
  return rotate ? [innerHeight, innerWidth] : [innerWidth, innerHeight];
};
const fitStage = () => {
  const [width, height] = stageSize();
  stage.classList.toggle("rotated", width !== innerWidth);
  stage.style.width = `${width}px`;
  stage.style.height = `${height}px`;
};
// In portrait Safari the game surface turns, rather than asking iOS for an
// unsupported orientation lock. Convert visual touches back into stage axes.
const stagePoint = (x, y) => (stage.classList.contains("rotated") ? [y, innerWidth - x] : [x, y]);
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
    if (!matchMedia("(display-mode: standalone)").matches && !document.fullscreenElement) {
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
const loadScript = () =>
  (scriptPromise ||= new Promise((resolve, reject) => {
    const script = document.createElement("script");
    script.src = asset("game.js");
    script.onload = resolve;
    script.onerror = () => reject(Error("Не удалось загрузить клиент"));
    document.head.append(script);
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
const fail = (error) => {
  console.error(error);
  const message = String(error?.message || error);
  statusText.textContent = message.includes("уже открыта")
    ? "Игра уже открыта в другой вкладке. Закрой её, чтобы продолжить здесь."
    : `Не удалось запустить игру: ${message}`;
  statusText.classList.add("error");
  const rescue = document.querySelector("#rescue-save");
  rescue.hidden = true;
  try {
    // Even a failed disk commit can leave a useful complete copy in memory.
    rescue.hidden = !game?.FS?.readFile("/saves/main/state.json").length;
  } catch {
    // A missing main file must never be synthesized just to enable export.
  }
  running = false;
  canvas.hidden = true;
  document.querySelector("#toolbar").hidden = true;
  stage.classList.remove("map-toolbar-hidden");
  document.querySelector("#start").disabled = false;
  document.querySelector("#restore").disabled = false;
  document.querySelector("#loading").hidden = true;
  document.querySelector("#welcome").hidden = false;
  document.body.classList.remove("launching", "playing");
  fitLoader();
};

async function launch(online = false) {
  await window.WarzoneCache?.pause?.();
  statusText.textContent = "";
  statusText.classList.remove("error");
  document.querySelector("#rescue-save").hidden = true;
  document.querySelector("#start").disabled = true;
  document.querySelector("#restore").disabled = true;
  document.querySelector("#welcome").hidden = true;
  document.querySelector("#loading").hidden = false;
  document.body.classList.add("launching");
  fitLoader();
  void preferLandscape();
  downloads.wasm = downloads.data = 0;
  showProgress(online ? "Загружаем профиль…" : "Загружаем WASM-клиент…");
  // Resume audio in the actual user gesture, before downloading the module.
  window.WarzoneAudio.init();
  void window.WarzoneStorage.requestPersistence();
  let stopPresence;
  // One live writer per origin; a second tab must not overwrite a running game.
  const play = async () => {
    let runtimeError, stopRuntime;
    const stopped = new Promise((_, reject) => {
      stopRuntime = reject;
    });
    // Aborts can happen before factory initialization has finished.
    stopped.catch(() => {});
    // Finish the small authenticated response before large asset downloads
    // compete for the phone's connection and the profile's request deadline.
    const onlineProfile = online ? await window.WarzoneOnline.api("profile?playing=true") : null;
    if (online) stopPresence = window.WarzoneOnline.trackPresence();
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
    // Runtime initialization must finish before accessing the filesystem. A
    // failed read rejects launch and releases its lock; no run dependency hangs.
    if (online) {
      const info = JSON.parse(onlineProfile);
      game.warzoneOnline = { revision: info.revision, clockOffset: info.now_ms - Date.now() };
      game.FS.mkdirTree("/online");
      game.FS.writeFile("/online/profile.json", onlineProfile);
    } else {
      game.FS.mkdirTree("/saves");
      game.FS.mount(game.IDBFS, {}, "/saves");
      window.WarzoneStorage.configure(game);
      await window.WarzoneStorage.populate(game);
    }
    if (!online && importedSave) {
      const restore = importedSave;
      importedSave = undefined;
      game.FS.writeFile("/tmp/import.json", restore);
      if (game._wz_validate_import() !== 0)
        throw Error("Сохранение повреждено или относится к другой версии карты");
      const target = "/saves/main/state.json";
      try {
        game.FS.writeFile("/saves/main/import-before.json", game.FS.readFile(target));
      } catch (_) {}
      game.FS.writeFile(target, restore);
      // The import is a new checkpoint; keep the previous profile separately,
      // rather than letting an unrelated old backup undo the explicit import.
      game.FS.writeFile("/saves/main/state.bak", restore);
      game.FS.writeFile("/saves/main/state.checkpoint.bak", restore);
      await new Promise((resolve, reject) =>
        game.FS.syncfs(false, (error) => (error ? reject(error) : resolve())),
      );
    }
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
      online ? "/online" : "/saves/main",
      "--window-size",
      `${readyWidth}x${readyHeight}`,
    ]);
    if (exitCode)
      throw runtimeError || Error("Игра завершилась с ошибкой. Сохранение не сброшено.");
    // Avoid fetching/caching the large IPA package alongside initial WASM
    // compilation and MEMFS population on memory-constrained devices.
    if ("serviceWorker" in navigator && isSecureContext) {
      setTimeout(() => void installOfflineCache(), 5000);
    }
    // Asyncify may return control while the Rust loop is suspended. Retain lock.
    await stopped;
  };
  try {
    if (navigator.locks) {
      await navigator.locks.request("warzone-save-main", { ifAvailable: true }, async (lock) => {
        if (!lock) throw Error("Игра уже открыта в другой вкладке");
        return play();
      });
    } else {
      throw Error(
        "Этот браузер не поддерживает безопасное сохранение. Открой игру в актуальном Safari, Chrome или Firefox.",
      );
    }
  } catch (error) {
    if (online) {
      document.querySelector("#pvp-panel").hidden = true;
      document.querySelector(".welcome-panel").hidden = false;
    }
    fail(error);
  } finally {
    stopPresence?.();
  }
}
document.querySelector("#open-help").addEventListener("click", () => {
  document.querySelector("#game-help").showModal();
});
document.querySelector("#start").addEventListener("click", () => void launch());
document.querySelector("#restore").onclick = () => document.querySelector("#save-file").click();
document.querySelector("#save-file").onchange = async (event) => {
  const file = event.target.files[0];
  if (!file) return;
  try {
    if (file.size > 16 * 1024 * 1024) throw Error("Сохранение слишком большое");
    const text = await file.text(),
      parsed = JSON.parse(text);
    if (!/^warzone-desktop-save-v[1-9]$/.test(parsed.format) || !parsed.state || !parsed.sha256)
      throw Error("Неверный формат сохранения");
    importedSave = new TextEncoder().encode(text);
    statusText.classList.remove("error");
    statusText.textContent = `Выбрано сохранение: ${file.name}. Нажми «Одиночная игра».`;
  } catch (error) {
    statusText.textContent = error.message;
    statusText.classList.add("error");
  }
};
document.querySelector("#export").onclick = () => {
  try {
    const bytes = game.FS.readFile("/saves/main/state.json");
    const url = URL.createObjectURL(new Blob([bytes], { type: "application/json" }));
    const link = document.createElement("a");
    link.href = url;
    link.download = "warzone-save.json";
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 5000);
  } catch (error) {
    alert(`Не удалось скачать сохранение: ${error.message}`);
  }
};
document.querySelector("#rescue-save").onclick = () => document.querySelector("#export").click();
document.querySelector("#fullscreen").onclick = async () => {
  try {
    if (document.fullscreenElement) await document.exitFullscreen();
    else if (document.webkitFullscreenElement) await document.webkitExitFullscreen();
    else if (document.documentElement.requestFullscreen)
      await document.documentElement.requestFullscreen();
    else document.documentElement.webkitRequestFullscreen?.();
  } catch (error) {
    console.warn("Fullscreen:", error);
  }
};
const fullscreenState = () => {
  const active = !!(document.fullscreenElement || document.webkitFullscreenElement);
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
visualViewport?.addEventListener("resize", resizeGame);
screen.orientation?.addEventListener("change", resizeGame);

const toolbar = document.querySelector("#toolbar");
const handle = document.querySelector("#toolbar-handle");
const actions = document.querySelector("#toolbar-actions");
const volume = document.querySelector("#game-volume");
const volumeValue = document.querySelector("#game-volume-value");
const volumeKey = "warzone-volume";
try {
  const stored = localStorage.getItem(volumeKey);
  if (stored !== null) volume.value = stored;
} catch {}
function applyVolume() {
  const percent = `${volume.value}%`;
  volumeValue.value = percent;
  volume.setAttribute("aria-valuetext", percent);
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
  timerSizeValue.textContent = `${timerSize.value}%`;
  timerSize.setAttribute("aria-valuetext", timerSizeValue.textContent);
}
timerSize.addEventListener("input", () => applyTimerSize(true));
timerSize.addEventListener("change", () => {
  try {
    localStorage.setItem("warzone-map-timer-size", timerSize.value);
  } catch {}
});
applyTimerSize(storedTimerSize !== null);
const timerSwitches = [
  ["building-timers", "Building"],
  ["unit-timers", "Unit"],
];
function updateTimerSwitches() {
  for (const [id, kind] of timerSwitches) {
    const button = document.getElementById(id);
    const hidden = game?.[`warzone${kind}TimersHidden`];
    button.setAttribute("aria-checked", String(!hidden));
    button.setAttribute(
      "aria-disabled",
      String(typeof hidden !== "boolean" || !!game?.warzoneTimerRequest),
    );
    document.getElementById(`${id}-state`).textContent = hidden ? "Выкл." : "Вкл.";
  }
}
window.addEventListener("warzone-timers", updateTimerSwitches);
for (const [id, kind] of timerSwitches) {
  document.getElementById(id).addEventListener("click", (event) => {
    if (event.currentTarget.getAttribute("aria-disabled") === "true") return;
    game.warzoneTimerRequest = kind;
    updateTimerSwitches();
  });
}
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
  const defaultX = game?.warzoneOnline ? 0.72 : 1;
  const x = left + travelX * fraction(toolbarPrefs.x, defaultX);
  const y = top + travelY * fraction(toolbarPrefs.y, Math.min(1, 72 / Math.max(1, travelY)));
  toolbar.style.left = `${x}px`;
  toolbar.style.top = `${y}px`;
  if (toolbarCollapsed) return;

  const spacing = 6;
  const roomBelow = bottom - y - height - spacing;
  const roomAbove = y - top - spacing;
  actions.style.maxWidth = `${Math.max(0, right - left)}px`;
  const openBelow = roomBelow >= actions.scrollHeight + 2 || roomBelow >= roomAbove;
  actions.style.maxHeight = `${Math.max(0, openBelow ? roomBelow : roomAbove)}px`;
  const menuX = Math.max(
    left,
    Math.min(x + width - actions.offsetWidth, right - actions.offsetWidth),
  );
  actions.style.left = `${menuX - x}px`;
  actions.style.top = `${openBelow ? height + spacing : -actions.offsetHeight - spacing}px`;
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
  document.querySelector("#export").hidden = !!game?.warzoneOnline;
  updateTimerSwitches();
  document.body.classList.remove("launching");
  document.body.classList.add("playing");
  fitLoader();
  positionToolbar();
  if (game?.warzoneRecoveredSave) {
    game.warzoneRecoveredSave = false;
    setTimeout(() => {
      alert(
        "Сохранение восстановлено из резервной копии. Последние действия могли не сохраниться.",
      );
    }, 0);
  }
});
const offlineLabel = document.querySelector("#offline-status");
function offlineMessage(text, ready = false) {
  offlineLabel.textContent = text;
  offlineLabel.classList.toggle("is-ready", ready);
}
async function offlineState() {
  if (!isSecureContext || !("serviceWorker" in navigator)) {
    offlineMessage("Для офлайн-режима и установки нужен HTTPS или localhost.");
    return;
  }
  const registration = await navigator.serviceWorker.getRegistration();
  registration?.active?.postMessage({ type: "offline-status" });
}
async function installOfflineCache() {
  try {
    const registration = await navigator.serviceWorker.register("sw.js");
    // A previously active worker is not reinstalled when the script is
    // unchanged. Explicitly repair evicted/missing cache entries in that case.
    if (!registration.installing && !registration.waiting)
      registration.active?.postMessage({ type: "offline-prepare" });
    await offlineState();
  } catch (error) {
    offlineMessage("Не удалось подготовить офлайн-режим. Прогресс игры сохраняется отдельно.");
    console.error(error);
  }
}
if ("serviceWorker" in navigator) {
  navigator.serviceWorker.addEventListener("message", ({ data }) => {
    if (data?.type === "offline-ready") offlineMessage("Офлайн режим готов", true);
    if (data?.type === "offline-progress")
      offlineMessage(`Готовим офлайн-режим: ${data.done} из ${data.total} файлов.`);
    if (data?.type === "offline-error")
      offlineMessage(
        "Ресурсы для офлайн-режима загружены не полностью. Нужен повторный запуск с интернетом.",
      );
  });
  offlineState().catch(console.error);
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
document.querySelector("#open-cache").onclick = () => cacheDialog.showModal();
document.querySelector("#cache-bundle").href =
  `warzone-cache.wzcache?v=${assetVersions["game.data"]}${assetVersions["game.wasm"]}${assetVersions["game.js"]}`;
cacheDialog.addEventListener("close", () => cacheTask?.abort());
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
    await window.WarzoneStorage.requestPersistence();
    const run = () => work(controller.signal);
    const result = navigator.locks
      ? await navigator.locks.request("warzone-game-files", { signal: controller.signal }, run)
      : await run();
    controller.signal.throwIfAborted();
    cacheStatus.textContent = result;
    cachePrepare.textContent = "Проверить кэш";
    void installOfflineCache();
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
addEventListener("beforeinstallprompt", (event) => {
  event.preventDefault();
  installPrompt = event;
  document.querySelector("#install").hidden = false;
});
document.querySelector("#install").onclick = async () => {
  if (!installPrompt) return;
  await installPrompt.prompt();
  const choice = await installPrompt.userChoice;
  installPrompt = null;
  if (choice.outcome === "accepted") navigator.storage?.persist?.().catch(console.error);
  document.querySelector("#install").hidden = true;
};
