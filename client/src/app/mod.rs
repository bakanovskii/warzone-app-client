pub(crate) mod audio;
pub(crate) mod base_visit;
#[cfg(target_os = "emscripten")]
pub(crate) mod browser_audio;
pub(crate) mod editor;
pub(crate) mod frame_metrics;
pub(crate) mod input_events;
pub(crate) mod options;
pub(crate) mod refresh;
pub(crate) mod render;
pub(crate) mod replay;
#[cfg(not(target_os = "emscripten"))]
pub(crate) mod scenarios;
pub(crate) mod tactical;
pub(crate) mod turn;
pub(crate) mod ui;

/// Pair the live map with the original definitions that own its assets and rules.
/// Entity indices always refer to the displayed world.
pub(crate) struct MapView<'a> {
    pub source: &'a warzone_app_client::Scene,
    pub world: &'a warzone_app_client::Scene,
}
