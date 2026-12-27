//! Emscripten host hooks. The native build does not link JavaScript.
#[cfg(target_os = "emscripten")]
unsafe extern "C" {
    fn wz_online_action(delta_protocol: u32) -> i32;
    fn wz_online_begin(delta_protocol: u32);
    fn wz_online_poll() -> i32;
    fn wz_deployment_draft_available(raid: i32) -> i32;
    fn wz_restore_raid_draft(id: *const std::ffi::c_char) -> i32;
    fn wz_save_raid_draft(id: *const std::ffi::c_char, edits: *const std::ffi::c_char);
    fn wz_pvp_frame(elapsed: f64, draft: i32);
    fn wz_online_clock() -> f64;
    fn wz_online_snapshot() -> i32;
    fn wz_online_unconfirmed(recovered: i32) -> i32;
    fn wz_defence_refresh() -> i32;
    fn wz_online_accept(revision: f64, now_ms: f64);
    fn wz_random() -> u32;
    fn wz_next_frame();
    fn wz_viewport(ww: u32, wh: u32, rw: u32, rh: u32);
    fn wz_set_map_toolbar(hidden: i32, right_inset: f64);
    #[cfg(ok_hud_preview)]
    fn wz_hud_nickname(buffer: *mut u8, capacity: usize) -> usize;
    fn wz_player_code(buffer: *mut u8) -> usize;
    fn wz_open_telegram(url: *const std::ffi::c_char) -> i32;
    fn wz_nickname_hovered() -> i32;
    fn wz_winter() -> i32;
    fn wz_idle_markers() -> i32;
    fn wz_nickname_rect(x: f64, y: f64, w: f64, h: f64);
    fn wz_pointer_trace(down: u32, x: i32, y: i32, consumed: u32, panel: i32);
    fn wz_background_capture() -> i32;
    fn wz_phone_view() -> i32;
    fn wz_display_density() -> f64;
    fn wz_canvas_size() -> u32;
    fn wz_poll_preferences(
        buildings: i32,
        units: i32,
        music: i32,
        sound: i32,
        ready: i32,
        english: i32,
        panel: i32,
    ) -> i32;
    fn wz_top_panel_percent() -> i32;
    fn wz_finish_preferences();
    fn wz_map_timer_size(fallback_percent: i32) -> i32;
    fn wz_new_interface() -> i32;
    fn wz_touch_tap() -> i32;
    fn wz_death_camera() -> i32;
    fn wz_show_wounded_health() -> i32;
    fn wz_pvp_deselect_unit() -> i32;
}

/// SDL on Emscripten returns success even if the browser blocks the popup.
/// The web shell can hand off to the Mini App host or offer a direct link.
#[cfg(feature = "ui")]
pub fn open_telegram(url: &str) -> bool {
    #[cfg(target_os = "emscripten")]
    return std::ffi::CString::new(url)
        .is_ok_and(|url| unsafe { wz_open_telegram(url.as_ptr()) != 0 });
    #[cfg(not(target_os = "emscripten"))]
    sdl2::url::open_url(url).is_ok()
}

pub fn hud_nickname() -> Option<String> {
    #[cfg(all(target_os = "emscripten", ok_hud_preview))]
    {
        let mut buffer = [0; 192];
        let len = unsafe { wz_hud_nickname(buffer.as_mut_ptr(), buffer.len()) }.min(buffer.len());
        return (len > 0).then(|| String::from_utf8_lossy(&buffer[..len]).into_owned());
    }
    #[cfg(not(all(target_os = "emscripten", ok_hud_preview)))]
    None
}

pub fn nickname_hovered() -> bool {
    #[cfg(target_os = "emscripten")]
    return unsafe { wz_nickname_hovered() } != 0;
    #[cfg(not(target_os = "emscripten"))]
    false
}

/// Local test-site appearance only. Never written to the profile.
pub fn winter() -> bool {
    #[cfg(target_os = "emscripten")]
    return unsafe { wz_winter() } != 0;
    #[cfg(not(target_os = "emscripten"))]
    false
}

pub fn idle_markers() -> bool {
    #[cfg(target_os = "emscripten")]
    return unsafe { wz_idle_markers() } != 0;
    #[cfg(not(target_os = "emscripten"))]
    true
}

/// Only changes targeting shapes and the fire perimeter in combat.
pub fn new_battle_markers() -> bool {
    #[cfg(target_os = "emscripten")]
    return unsafe { wz_new_interface() } != 0;
    #[cfg(not(target_os = "emscripten"))]
    true
}

pub fn touch_tap() -> bool {
    #[cfg(target_os = "emscripten")]
    return unsafe { wz_touch_tap() } != 0;
    #[cfg(not(target_os = "emscripten"))]
    false
}

pub fn death_camera() -> bool {
    #[cfg(target_os = "emscripten")]
    return unsafe { wz_death_camera() } != 0;
    #[cfg(not(target_os = "emscripten"))]
    true
}

pub fn show_wounded_health() -> bool {
    #[cfg(target_os = "emscripten")]
    return unsafe { wz_show_wounded_health() } != 0;
    #[cfg(not(target_os = "emscripten"))]
    false
}

pub fn pvp_deselect_unit() -> bool {
    #[cfg(target_os = "emscripten")]
    return unsafe { wz_pvp_deselect_unit() } != 0;
    #[cfg(not(target_os = "emscripten"))]
    false
}

pub fn map_timer_scale() -> f64 {
    timer_scale(100)
}

pub(crate) fn top_panel_scale() -> f64 {
    #[cfg(target_os = "emscripten")]
    return f64::from(unsafe { wz_top_panel_percent() }.clamp(75, 130)) / 100.;
    #[cfg(not(target_os = "emscripten"))]
    1.
}

pub(crate) fn unit_timer_scale() -> f64 {
    timer_scale(75)
}

fn timer_scale(fallback_percent: i32) -> f64 {
    #[cfg(target_os = "emscripten")]
    {
        f64::from(unsafe { wz_map_timer_size(fallback_percent) }.clamp(60, 150)) / 100.
    }
    #[cfg(not(target_os = "emscripten"))]
    {
        f64::from(fallback_percent) / 100.
    }
}

#[cfg(target_os = "emscripten")]
pub fn poll_preferences(
    state: &crate::production::State,
    ready: bool,
) -> Option<crate::online::Operation> {
    use crate::online::Operation;
    let buildings = state.building_timers_hidden();
    let units = state.unit_timers_hidden();
    let request = unsafe {
        wz_poll_preferences(
            (!buildings).into(),
            (!units).into(),
            state.audio_enabled("playMusic").into(),
            state.audio_enabled("playSound").into(),
            ready.into(),
            (state.language_id() == 0).into(),
            cfg!(ok_hud_preview).into(),
        )
    };
    match request {
        1 => Some(Operation::SetBuildingTimersHidden(!buildings)),
        2 => Some(Operation::SetUnitTimersHidden(!units)),
        3 => Some(Operation::ToggleAudio("playMusic".into())),
        4 => Some(Operation::ToggleAudio("playSound".into())),
        _ => None,
    }
}

#[cfg(target_os = "emscripten")]
pub fn finish_preferences() {
    unsafe { wz_finish_preferences() }
}

#[cfg(target_os = "emscripten")]
pub fn drawing_size() -> (u32, u32) {
    let packed = unsafe { wz_canvas_size() };
    (packed >> 16, packed & 0xffff)
}
#[cfg(target_os = "emscripten")]
static DISPLAY_DENSITY: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(1f32.to_bits());

pub fn display_density() -> f64 {
    #[cfg(target_os = "emscripten")]
    return f32::from_bits(DISPLAY_DENSITY.load(std::sync::atomic::Ordering::Relaxed)) as f64;
    #[cfg(not(target_os = "emscripten"))]
    1.
}

/// Read layout once per frame, rather than crossing into JS for every HUD label.
pub fn update_display_density() {
    #[cfg(target_os = "emscripten")]
    {
        let density = unsafe { wz_display_density() };
        if density.is_finite() && density > 0. {
            DISPLAY_DENSITY.store(
                (density as f32).to_bits(),
                std::sync::atomic::Ordering::Relaxed,
            );
        }
    }
}

/// Save files retain device-independent zoom in the original 0.12..2 range;
/// drawing-buffer density must never be baked into camera state.
pub fn base_opening_zoom(saved: f64) -> f64 {
    #[cfg(target_os = "emscripten")]
    if unsafe { wz_phone_view() } != 0 {
        return saved.min(0.52);
    }
    saved
}

pub fn zoom_factor() -> f64 {
    display_density()
}
/// Diagnostic recording uses the real world renderer without interface layers.
/// It never changes the scene, simulation, profile or save admission.
pub fn background_capture() -> bool {
    #[cfg(target_os = "emscripten")]
    return unsafe { wz_background_capture() != 0 };
    #[cfg(not(target_os = "emscripten"))]
    false
}

#[cfg(all(target_os = "emscripten", feature = "ui"))]
pub fn trace_pointer(event: &sdl2::event::Event, consumed: bool, panel: i32) {
    use sdl2::event::Event;
    let (down, x, y) = match *event {
        Event::MouseButtonDown { x, y, .. } => (1, x, y),
        Event::MouseButtonUp { x, y, .. } => (0, x, y),
        _ => return,
    };
    unsafe {
        wz_pointer_trace(down, x, y, consumed.into(), panel);
    }
}
#[cfg(target_os = "emscripten")]
pub fn viewport(window: (u32, u32), output: (u32, u32)) {
    unsafe {
        wz_viewport(window.0, window.1, output.0, output.1);
    }
}

#[cfg(target_os = "emscripten")]
pub fn set_map_toolbar(hidden: bool, right_inset: f64) {
    unsafe { wz_set_map_toolbar(hidden.into(), right_inset) };
}

#[cfg(target_os = "emscripten")]
pub fn player_code() -> String {
    let mut buffer = [0; 12];
    let len = unsafe { wz_player_code(buffer.as_mut_ptr()) }.min(buffer.len());
    if len == 0 {
        return "—".into();
    }
    String::from_utf8_lossy(&buffer[..len]).into_owned()
}

#[cfg(target_os = "emscripten")]
pub fn set_nickname_rect(rect: Option<[f64; 4]>, output: (u32, u32)) {
    let [x, y, w, h] = rect.unwrap_or_default();
    let width = f64::from(output.0.max(1));
    let height = f64::from(output.1.max(1));
    unsafe { wz_nickname_rect(x / width, y / height, w / width, h / height) };
}

pub fn server_time_ms() -> Option<i64> {
    #[cfg(target_os = "emscripten")]
    {
        let ms = unsafe { wz_online_clock() } as i64;
        (ms > 0).then_some(ms)
    }
    #[cfg(not(target_os = "emscripten"))]
    None
}

pub fn online_action(
    operation: &crate::online::Operation,
) -> Result<crate::online::Update, String> {
    #[cfg(target_os = "emscripten")]
    {
        write_operation(operation)?;
        read_reply(unsafe { wz_online_action(crate::online_delta::PROTOCOL) })
            .map(|reply| reply.update)
    }
    #[cfg(not(target_os = "emscripten"))]
    {
        let _ = operation;
        Err(msg!(browser.open_online_profiles_in_the_web_client, ru).into())
    }
}

pub fn begin_online_turn(operation: &crate::online::Operation) -> Result<(), String> {
    #[cfg(target_os = "emscripten")]
    {
        write_operation(operation)?;
        unsafe { wz_online_begin(crate::online_delta::PROTOCOL) };
        Ok(())
    }
    #[cfg(not(target_os = "emscripten"))]
    {
        let _ = operation;
        Err(msg!(browser.open_online_profiles_in_the_web_client, ru).into())
    }
}

pub struct OnlineReply {
    pub update: crate::online::Update,
    pub incremental: bool,
}

pub fn deployment_draft_available(session: &crate::mission::Session) -> bool {
    #[cfg(target_os = "emscripten")]
    return unsafe {
        wz_deployment_draft_available((session.battle.mission == crate::online::RAID).into()) != 0
    };
    #[cfg(not(target_os = "emscripten"))]
    {
        let _ = session;
        false
    }
}

pub fn restore_deployment_draft(id: &str) -> Vec<crate::mission::Deployment> {
    #[cfg(target_os = "emscripten")]
    {
        if let Ok(id) = std::ffi::CString::new(id)
            && unsafe { wz_restore_raid_draft(id.as_ptr()) } == 1
            && let Ok(raw) = std::fs::read("/online/raid-draft.json")
            && let Ok(edits) = serde_json::from_slice::<Vec<crate::mission::Deployment>>(&raw)
            && edits.len() <= crate::mission::MAX_DEPLOYMENT_EDITS
        {
            return edits;
        }
    }
    #[cfg(not(target_os = "emscripten"))]
    let _ = id;
    Vec::new()
}

pub fn save_deployment_draft(id: Option<&str>, edits: &[crate::mission::Deployment]) {
    #[cfg(target_os = "emscripten")]
    {
        if let Some(id) = id.filter(|_| !edits.is_empty()) {
            if let Ok(id) = std::ffi::CString::new(id)
                && let Ok(raw) = serde_json::to_string(edits)
                && let Ok(raw) = std::ffi::CString::new(raw)
            {
                unsafe { wz_save_raid_draft(id.as_ptr(), raw.as_ptr()) };
            }
        } else {
            unsafe { wz_save_raid_draft(std::ptr::null(), std::ptr::null()) };
        }
    }
    #[cfg(not(target_os = "emscripten"))]
    let _ = (id, edits);
}

pub fn pvp_frame(elapsed: f64, draft: bool) {
    #[cfg(target_os = "emscripten")]
    unsafe {
        wz_pvp_frame(elapsed, draft.into());
    }
    #[cfg(not(target_os = "emscripten"))]
    let _ = (elapsed, draft);
}

pub fn poll_online_turn() -> Option<Result<OnlineReply, String>> {
    #[cfg(target_os = "emscripten")]
    {
        let code = unsafe { wz_online_poll() };
        (code != 0).then(|| read_reply(code))
    }
    #[cfg(not(target_os = "emscripten"))]
    None
}

#[cfg(target_os = "emscripten")]
fn write_operation(operation: &crate::online::Operation) -> Result<(), String> {
    std::fs::write(
        "/online/action.json",
        serde_json::to_vec(operation).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}

static AWARD: std::sync::Mutex<Option<crate::online::LeagueNotice>> = std::sync::Mutex::new(None);

#[cfg(target_os = "emscripten")]
pub(crate) fn offer_award(award: Option<crate::online::LeagueNotice>) {
    if let Some(award) = award {
        *AWARD.lock().unwrap() = Some(award);
    }
}

pub fn take_award() -> Option<crate::online::LeagueNotice> {
    AWARD.lock().unwrap().take()
}

static ONLINE_REPLICA: std::sync::Mutex<Option<crate::online_delta::Replica>> =
    std::sync::Mutex::new(None);
static ONLINE_RECOVERY: std::sync::Mutex<Option<crate::online::Update>> =
    std::sync::Mutex::new(None);

pub fn initialize_online(state: &crate::production::State, revision: u64) {
    *ONLINE_REPLICA.lock().unwrap() = Some(crate::online_delta::Replica {
        revision,
        state: state.clone(),
    });
}

/// Consume a presence snapshot only between actions on the idle home map.
pub fn take_defence_refresh() -> Option<crate::online::Update> {
    #[cfg(target_os = "emscripten")]
    {
        if unsafe { wz_defence_refresh() } != 1 {
            return None;
        }
        let path = "/online/defence.json";
        let bytes = std::fs::read(path).ok()?;
        let _ = std::fs::remove_file(path);
        let fresh: crate::online::Update = serde_json::from_slice(&bytes).ok()?;
        if fresh.revision <= ONLINE_REPLICA.lock().unwrap().as_ref()?.revision {
            return None;
        }
        let mut update =
            accept_reply(crate::online_delta::Reply::Snapshot(Box::new(fresh))).ok()?;
        offer_award(update.award.take());
        Some(update)
    }
    #[cfg(not(target_os = "emscripten"))]
    None
}

pub fn take_online_recovery() -> Option<crate::online::Update> {
    let update = ONLINE_RECOVERY.lock().unwrap().take()?;
    // A newer successful request can overtake recovery; never roll it back.
    let current = ONLINE_REPLICA.lock().unwrap();
    current
        .as_ref()
        .is_some_and(|r| r.revision == update.revision)
        .then_some(update)
}

#[cfg(target_os = "emscripten")]
fn accept_reply(reply: crate::online_delta::Reply) -> Result<crate::online::Update, String> {
    let mut replica = ONLINE_REPLICA.lock().unwrap();
    let update = replica
        .as_mut()
        .ok_or(msg!(browser.missing_original_online_profile, ru))?
        .receive(reply)?;
    unsafe {
        wz_online_accept(update.revision as f64, update.now_ms as f64);
    }
    Ok(update)
}

#[cfg(target_os = "emscripten")]
fn action_error(recorded: bool) -> String {
    if recorded && let Ok(message) = std::fs::read_to_string("/online/error.txt") {
        return message;
    }
    msg!(browser.game_server_unavailable, ru).into()
}

#[cfg(target_os = "emscripten")]
fn unconfirmed(recovered: bool) -> String {
    action_error(unsafe { wz_online_unconfirmed(recovered.into()) } == 1)
}

#[cfg(target_os = "emscripten")]
fn queue_recovery(mut update: crate::online::Update, reason: &str) {
    offer_award(update.award.take());
    // The battle UI uses the reason to preserve the refill dialog.
    update.message = reason.to_owned();
    *ONLINE_RECOVERY.lock().unwrap() = Some(update);
}

#[cfg(target_os = "emscripten")]
fn read_reply(code: i32) -> Result<OnlineReply, String> {
    use crate::online_delta::{Recovery, Reply};
    if code != 1 {
        // The bridge keeps the server's display text separate from the recovery code.
        let error = if code == -2 {
            crate::systems::INSUFFICIENT_ENERGY.to_owned()
        } else {
            action_error(code == -1)
        };
        if let Ok(bytes) = std::fs::read("/online/recovery.json") {
            let _ = std::fs::remove_file("/online/recovery.json");
            if let Ok(reply) = serde_json::from_slice::<crate::online::Update>(&bytes)
                && let Ok(update) = accept_reply(Reply::Snapshot(Box::new(reply)))
            {
                queue_recovery(update, &error);
            } else if code != -2 {
                // A downloaded but unusable GET did not restore the replica.
                return Err(unconfirmed(false));
            }
        }
        return Err(error);
    }
    let bytes = std::fs::read("/online/profile.json").ok();
    let decode = || serde_json::from_slice::<Reply>(bytes.as_deref()?).ok();
    let result = decode().and_then(|reply| {
        let incremental = matches!(reply, Reply::Delta(_));
        accept_reply(reply).ok().map(|update| (update, incremental))
    });
    let (mut update, incremental) = match result {
        Some(reply) => reply,
        None => {
            // The POST may already be durable. Recover state without replaying
            // it, and do not clear a deployment draft on an unconfirmed Start.
            let previous = ONLINE_REPLICA
                .lock()
                .unwrap()
                .as_ref()
                .ok_or(msg!(browser.missing_original_online_profile, ru))?
                .revision;
            if unsafe { wz_online_snapshot() } != 1 {
                return Err(unconfirmed(false));
            }
            let snapshot = std::fs::read("/online/snapshot.json")
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .ok_or_else(|| unconfirmed(false))?;
            let recovered = match Recovery::from_snapshot(previous, decode(), snapshot) {
                Recovery::Confirmed(update) => update,
                Recovery::Unconfirmed(snapshot) => {
                    let update = accept_reply(Reply::Snapshot(Box::new(snapshot)))?;
                    let reason = unconfirmed(true);
                    queue_recovery(update, &reason);
                    return Err(reason);
                }
            };
            (accept_reply(Reply::Snapshot(Box::new(recovered)))?, false)
        }
    };
    offer_award(update.award.take());
    Ok(OnlineReply {
        update,
        incremental,
    })
}

pub fn yield_frame(_duration: std::time::Duration) {
    #[cfg(target_os = "emscripten")]
    unsafe {
        wz_next_frame();
    }
    #[cfg(not(target_os = "emscripten"))]
    std::thread::sleep(_duration);
}

#[cfg(target_os = "emscripten")]
pub fn entropy() -> u32 {
    unsafe { wz_random() }
}

static POINTER_CANCEL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
// SAFETY: This uniquely named bridge symbol is exported only by this crate.
#[unsafe(no_mangle)]
pub extern "C" fn wz_cancel_pointer() {
    POINTER_CANCEL.store(true, std::sync::atomic::Ordering::Relaxed);
}
pub fn take_pointer_cancel() -> bool {
    POINTER_CANCEL.swap(false, std::sync::atomic::Ordering::Relaxed)
}
