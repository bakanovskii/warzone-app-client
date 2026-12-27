#include <emscripten.h>

EM_JS(int, wz_open_telegram, (const char *url), {
    return window.WarzoneOpenTelegram(UTF8ToString(url)) ? 1 : 0;
});

EM_JS(int, wz_poll_preferences, (int buildings, int units, int music, int sound, int ready, int english, int panel), {
    const prefs = Module.warzonePreferences;
    if (!prefs || prefs.buildings !== !!buildings || prefs.units !== !!units ||
        prefs.music !== !!music || prefs.sound !== !!sound ||
        Module.warzoneEnglish !== !!english || Module.warzoneHasTopPanel !== !!panel) {
        Module.warzoneHasTopPanel = !!panel;
        Module.warzoneEnglish = !!english;
        Module.warzonePreferences = { buildings: !!buildings, units: !!units, music: !!music, sound: !!sound };
        window.dispatchEvent(new Event("warzone-preferences"));
    }
    if (!ready) return 0;
    switch (Module.warzonePreferenceRequest) {
        case "buildings": return 1;
        case "units": return 2;
        case "music": return 3;
        case "sound": return 4;
        default: return 0;
    }
});
EM_JS(void, wz_finish_preferences, (), {
    Module.warzonePreferenceRequest = null;
    // Force a refresh on the next poll even if the request was rejected.
    Module.warzonePreferences = null;
});
EM_JS(int, wz_map_timer_size, (int fallback_percent), {
    return window.WarzoneMapTimerSize ?? fallback_percent;
});
EM_JS(int, wz_top_panel_percent, (), {
    return window.WarzoneTopPanelPercent ?? 100;
});
EM_JS(int, wz_winter, (), {
    return window.WarzoneWinter() ? 1 : 0;
});
EM_JS(int, wz_new_interface, (), {
    return window.WarzoneNewInterface === false ? 0 : 1;
});
EM_JS(int, wz_touch_tap, (), {
    return window.WarzoneTouchTap ? 1 : 0;
});
EM_JS(int, wz_death_camera, (), {
    return window.WarzoneDeathCamera === false ? 0 : 1;
});
EM_JS(int, wz_show_wounded_health, (), {
    return window.WarzoneShowWoundedHealth ? 1 : 0;
});
EM_JS(int, wz_pvp_deselect_unit, (), {
    return window.WarzonePvpDeselectUnit ? 1 : 0;
});

EM_ASYNC_JS(int, wz_online_action, (unsigned deltaProtocol), {
    try {
        return (await window.WarzoneOnline.action(Module, deltaProtocol)) || -3;
    } catch { return -3; }
});
EM_JS(void, wz_online_begin, (unsigned deltaProtocol), {
    const session = Module.warzoneOnline;
    session.turn = 0;
    // A bridge failure must release the input queue even if MEMFS is unavailable.
    (async () => {
        try {
            session.turn = (await window.WarzoneOnline.action(Module, deltaProtocol)) || -3;
        } catch { session.turn = -3; }
    })();
});
EM_JS(int, wz_online_poll, (), {
    return Module.warzoneOnline.turn || 0;
});
EM_JS(int, wz_deployment_draft_available, (int raid), {
    const api = window.WarzoneOnline;
    return (raid ? api?.raidDraftAvailable : api?.missionDraftAvailable) ? 1 : 0;
});
EM_JS(int, wz_restore_raid_draft, (const char *id), {
    try {
        const key = window.WarzoneOnline?.profile?.baseCode;
        if (!key) return 0;
        const draft = JSON.parse(sessionStorage.getItem("warzone.raidDraft"));
        if (!draft || draft.account !== key || draft.raid !== UTF8ToString(id) ||
            draft.revision !== Module.warzoneOnline?.revision) return 0;
        Module.FS.writeFile("/online/raid-draft.json", draft.edits);
        return 1;
    } catch { return 0; }
});
EM_JS(void, wz_save_raid_draft, (const char *id, const char *edits), {
    try {
        const key = window.WarzoneOnline?.profile?.baseCode;
        if (!id) {
            sessionStorage.removeItem("warzone.raidDraft");
        } else if (key) {
            sessionStorage.setItem("warzone.raidDraft", JSON.stringify({
                account: key, raid: UTF8ToString(id), edits: UTF8ToString(edits),
                revision: Module.warzoneOnline?.revision,
            }));
        }
    } catch {}
});
EM_JS(void, wz_pvp_frame, (double elapsed, int draft), {
    const now = performance.now();
    const name = draft ? "warzone:raid-draft-to-frame" : "warzone:pvp-turn-to-frame";
    performance.clearMeasures(name);
    performance.measure(name, { start: Math.max(0, now - elapsed), end: now });
    const ready = Module.warzoneReplyReady;
    if (!draft && Number.isFinite(ready)) {
        performance.clearMeasures("warzone:pvp-reply-to-frame");
        performance.measure("warzone:pvp-reply-to-frame", { start: ready, end: now });
    }
});
EM_JS(double, wz_online_clock, (), {
    return Module.warzoneOnline ? Date.now() + Module.warzoneOnline.clockOffset : 0;
});
EM_JS(int, wz_defence_refresh, (), {
    const session = Module.warzoneOnline;
    if (!session?.defence) return 0;
    const pending = session.defence;
    delete session.defence;
    if (pending.revision <= session.revision) return 0;
    // Keep the accepted revision unchanged. The next presence poll will
    // re-fetch this snapshot if the virtual filesystem could not stage it.
    try { Module.FS.writeFile("/online/defence.json", pending.body); }
    catch { return 0; }
    session.replyReceivedAt = pending.receivedAt;
    return 1;
});
EM_ASYNC_JS(int, wz_online_snapshot, (), {
    try {
        return await window.WarzoneOnline.snapshot(Module);
    } catch { return -3; }
});
EM_JS(int, wz_online_unconfirmed, (int recovered), {
    try {
        const key = recovered ? "action_lost" : "action_pending";
        Module.FS.writeFile("/online/error.txt", WarzoneLocale.text(key));
        return 1;
    } catch { return 0; }
});
EM_JS(void, wz_online_accept, (double revision, double now_ms), {
    const session = Module.warzoneOnline;
    if (revision < session.revision) return;
    const receivedAt = session.replyReceivedAt;
    delete session.replyReceivedAt;
    session.revision = revision;
    if (receivedAt !== undefined) session.clockOffset = now_ms - receivedAt;
});

EM_JS(unsigned, wz_random, (), {
    return crypto.getRandomValues(new Uint32Array(1))[0];
});

// SDL_RenderPresent cannot wait for browser vsync. Yield once per real display
// frame so WebGL command buffers cannot grow faster than the GPU consumes them.
EM_ASYNC_JS(void, wz_next_frame, (), {
    const now=performance.now();
    if(Module.warzoneFrameStart){
        const times=Module.warzoneFrameTimes ||= [];
        times.push(now-Module.warzoneFrameStart);
        if(times.length>180)times.shift();
    }
    if (!Module.warzoneFirstFrame) {
        Module.warzoneFirstFrame = true;
        window.dispatchEvent(new Event('warzone-frame'));
    }
    await new Promise(resolve => requestAnimationFrame(resolve));
    Module.warzoneFrameStart=performance.now();
});

EM_JS(double, wz_audio_clock, (), { return window.WarzoneAudio?.time() || 0; });
EM_JS(int, wz_background_capture, (), { return Module.warzoneBackgroundCapture ? 1 : 0; });
EM_JS(int, wz_phone_view, (), {
    return matchMedia("(pointer: coarse)").matches && Math.min(innerWidth, innerHeight) <= 600;
});
EM_JS(double, wz_display_density, (), {
    return Math.min(Module.canvas.width / Math.max(1, Module.canvas.clientWidth),
                    Module.canvas.height / Math.max(1, Module.canvas.clientHeight));
});
// Each dimension is below 65536 (the shell caps the buffer at 3840x2160).
EM_JS(unsigned, wz_canvas_size, (), {
    return (Module.canvas.width << 16) | Module.canvas.height;
});
EM_JS(void, wz_viewport, (unsigned ww, unsigned wh, unsigned rw, unsigned rh), {
    Module.warzoneViewport={window:[ww,wh],output:[rw,rh]};
});
EM_JS(void, wz_set_map_toolbar, (int hidden, double rightInset), {
    Module.canvas.parentElement.classList.toggle("map-toolbar-hidden", !!hidden);
    Module.warzoneLootInset = rightInset;
    window.dispatchEvent(new Event("warzone-toolbar-layout"));
});
EM_JS(unsigned, wz_hud_nickname, (unsigned char *buffer, unsigned capacity), {
    const name = window.WarzoneOnline?.profile?.nickname;
    if (typeof name !== "string" || !name.trim()) return 0;
    return stringToUTF8(name, buffer, capacity);
});
EM_JS(unsigned, wz_player_code, (unsigned char *buffer), {
    const code = window.WarzoneOnline?.profile?.baseCode;
    if (!/^[0-9a-f]{12}$/.test(code || "")) return 0;
    for (let i = 0; i < 12; i++) HEAPU8[buffer + i] = code.charCodeAt(i);
    return 12;
});
EM_JS(int, wz_idle_markers, (), {
    return window.WarzoneIdleMarkers === false ? 0 : 1;
});
EM_JS(int, wz_nickname_hovered, (), {
    return window.WarzoneNicknameHovered ? 1 : 0;
});
EM_JS(void, wz_nickname_rect, (double x, double y, double w, double h), {
    const name = document.getElementById("hud-nickname");
    if (w > 0) {
        name.style.left = `${x * 100}%`;
        name.style.top = `${y * 100}%`;
        name.style.width = `${w * 100}%`;
        name.style.height = `${h * 100}%`;
    } else {
        window.WarzoneNicknameHovered = false;
    }
    name.hidden = w <= 0;
});
EM_JS(void, wz_pointer_trace, (unsigned down, int x, int y, unsigned consumed, int panel), {
    if(Module.warzoneTrace){
        Module.warzoneTrace.push({down,x,y,consumed,panel});
        if(Module.warzoneTrace.length>32)Module.warzoneTrace.shift();
    }
});
EM_JS(void, wz_audio_play, (unsigned id, const float *data, unsigned len, float volume, unsigned kind, unsigned restart, unsigned fanfare), {
    window.WarzoneAudio?.play(id, data, len, volume, kind, HEAPF32, !!restart, !!fanfare);
});
EM_JS(void, wz_audio_music, (const unsigned char *data, unsigned len, float volume), {
    window.WarzoneAudio?.playMusic(data, len, volume, HEAPU8);
});
EM_JS(void, wz_audio_settings, (unsigned music, unsigned sound), { window.WarzoneAudio?.settings(!!music, !!sound); });
EM_JS(void, wz_audio_stop, (unsigned kind), { window.WarzoneAudio?.stop(kind); });
