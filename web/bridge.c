#include <emscripten.h>

// Asyncify yields to the browser while IndexedDB commits BOTH state and backup.
// Rust publishes the candidate only after this returns success.
EM_ASYNC_JS(int, wz_sync_save, (), {
    return await window.WarzoneStorage.commit(Module);
});
EM_JS(void, wz_begin_save, (), {
    Module.warzoneSaveResult = 0;
    window.WarzoneStorage.commit(Module).then(result => { Module.warzoneSaveResult = result; });
});
EM_JS(int, wz_poll_save, (), {
    return Module.warzoneSaveResult || 0;
});
EM_JS(int, wz_poll_timers, (int buildings, int units, int ready), {
    if (Module.warzoneBuildingTimersHidden !== !!buildings || Module.warzoneUnitTimersHidden !== !!units) {
        Module.warzoneBuildingTimersHidden = !!buildings;
        Module.warzoneUnitTimersHidden = !!units;
        window.dispatchEvent(new Event("warzone-timers"));
    }
    if (!ready) return 0;
    return Module.warzoneTimerRequest === "Building" ? 1 : Module.warzoneTimerRequest === "Unit" ? 2 : 0;
});
EM_JS(void, wz_finish_timers, (int buildings, int units), {
    Module.warzoneBuildingTimersHidden = !!buildings;
    Module.warzoneUnitTimersHidden = !!units;
    Module.warzoneTimerRequest = null;
    window.dispatchEvent(new Event("warzone-timers"));
});
EM_JS(int, wz_map_timer_size, (int fallback_percent), {
    return window.WarzoneMapTimerSize ?? fallback_percent;
});

EM_JS(void, wz_save_recovered, (), {
    Module.warzoneRecoveredSave = true;
});

EM_ASYNC_JS(int, wz_online_action, (), {
    return await window.WarzoneOnline.action(Module);
});
EM_JS(void, wz_online_begin, (), {
    const session = Module.warzoneOnline;
    session.turn = 0;
    window.WarzoneOnline.action(Module).then(result => { session.turn = result; });
});
EM_JS(int, wz_online_poll, (), {
    return Module.warzoneOnline.turn || 0;
});
EM_JS(double, wz_online_clock, (), {
    return Module.warzoneOnline ? Date.now() + Module.warzoneOnline.clockOffset : 0;
});
EM_ASYNC_JS(int, wz_online_snapshot, (), {
    return await window.WarzoneOnline.snapshot(Module);
});
EM_JS(void, wz_online_accept, (double revision, double now_ms), {
    Module.warzoneOnline.revision = revision;
    Module.warzoneOnline.clockOffset = now_ms - Date.now();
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
EM_JS(void, wz_set_map_toolbar_hidden, (int hidden), {
    Module.canvas.parentElement.classList.toggle("map-toolbar-hidden", !!hidden);
});
EM_JS(void, wz_pointer_trace, (unsigned down, int x, int y, unsigned consumed, int panel), {
    if(Module.warzoneTrace){
        Module.warzoneTrace.push({down,x,y,consumed,panel});
        if(Module.warzoneTrace.length>32)Module.warzoneTrace.shift();
    }
});
EM_JS(void, wz_audio_play, (unsigned id, const float *data, unsigned len, float volume, unsigned kind), {
    window.WarzoneAudio?.play(id, data, len, volume, kind, HEAPF32);
});
EM_JS(void, wz_audio_music, (const unsigned char *data, unsigned len, float volume), {
    window.WarzoneAudio?.playMusic(data, len, volume, HEAPU8);
});
EM_JS(void, wz_audio_settings, (unsigned music, unsigned sound), { window.WarzoneAudio?.settings(!!music, !!sound); });
EM_JS(void, wz_audio_stop, (unsigned kind), { window.WarzoneAudio?.stop(kind); });
