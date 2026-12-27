//! Original sound catalog and a bounded software mixer. No game RNG is consumed.
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Clip {
    pub sha256: String,
    pub frames: usize,
    #[cfg(target_os = "emscripten")]
    #[serde(default)]
    pub source_sha256: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Channel {
    pub volume: f32,
    pub polyphony: usize,
    #[serde(default)]
    pub cooldown_event: u32,
    #[serde(default)]
    pub cooldown_sound: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    pub path: String,
    pub channel: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub sample_rate: i32,
    pub clips: BTreeMap<String, Clip>,
    pub channels: BTreeMap<String, Channel>,
    pub events: BTreeMap<String, Vec<Event>>,
    #[serde(default)]
    pub localized_events: BTreeMap<u32, BTreeMap<String, Vec<Event>>>,
    pub units: BTreeMap<u32, String>,
    /// AudioManager.playTraktor uses this direct path, outside XML presets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tractor_path: Option<String>,
}
impl Config {
    pub fn events_for(&self, id: u32) -> &BTreeMap<String, Vec<Event>> {
        self.localized_events.get(&id).unwrap_or(&self.events)
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.sample_rate != 44100
            || self
                .clips
                .values()
                .any(|c| c.frames == 0 || c.frames > 16 * 1024 * 1024)
            || self.clips.values().map(|c| c.frames).sum::<usize>() > 32 * 1024 * 1024
            || self.channels.values().any(|c| {
                !c.volume.is_finite()
                    || !(0. ..=1.).contains(&c.volume)
                    || c.polyphony == 0
                    || c.polyphony > 16
                    || c.cooldown_event > 3600
                    || c.cooldown_sound > 3600
            })
            || self
                .tractor_path
                .as_ref()
                .is_some_and(|p| !self.clips.contains_key(p))
            || self.localized_events.len() > 3
            || self
                .events
                .values()
                .chain(self.localized_events.values().flat_map(|v| v.values()))
                .any(|events| {
                    events.is_empty()
                        || events.iter().any(|e| {
                            !self.clips.contains_key(&e.path)
                                || !self.channels.contains_key(&e.channel)
                                || e.channel != events[0].channel
                        })
                })
        {
            return Err("Invalid bounded original audio catalog".into());
        }
        Ok(())
    }
}
struct Voice {
    data: Arc<[f32]>,
    position: usize,
    volume: f32,
}
struct Reservation {
    channel: String,
    restartable: Option<std::sync::Weak<[f32]>>,
    end: u64,
}
/// Both the IPA machine gun and the Flash cannon use the building channel.
/// A shot follows the attack timing even when a building click is cooling down.
pub fn is_shot(event: &str, channel: &str) -> bool {
    matches!(channel, "battle" | "building") && event.ends_with("/shoot")
}
// Casualties must be heard even when an order or damage line occupies
// the single speech slot. Keep the original gain and the global voice cap.
fn effect_slot<'a>(event: &str, channel: &'a str) -> &'a str {
    if channel == "speak" && event.ends_with("/death") {
        "casualty"
    } else {
        channel
    }
}
pub fn can_restart(event: &str, channel: &str) -> bool {
    is_shot(event, channel) || effect_slot(event, channel) == "casualty"
}
/// Flash sound_common.xml assigns these fanfares to mute_music. The mobile
/// pack shares a UI channel, so ordinary menu sounds must not mute the theme.
pub fn ducks_music(event: &str) -> bool {
    matches!(event, "ui/mission_win" | "ui/mission_lose" | "ui/level_up")
}
pub struct Mixer {
    music: Option<Voice>,
    fanfare_end: u64,
    music_fade_frames: u32,
    tractor: Option<Voice>,
    pub tractor_starts: u64,
    pub tractor_stops: u64,
    effects: Vec<Voice>,
    reservations: Vec<Reservation>,
    pub play_music: bool,
    pub play_sound: bool,
    pub frames: u64,
    pub nonzero_samples: u64,
    pub accepted_effects: u64,
    pub rejected_effects: u64,
    last_channel: BTreeMap<String, u64>,
    last_event: BTreeMap<String, u64>,
}
impl Default for Mixer {
    fn default() -> Self {
        Self {
            music: None,
            fanfare_end: 0,
            music_fade_frames: 0,
            tractor: None,
            tractor_starts: 0,
            tractor_stops: 0,
            effects: vec![],
            reservations: vec![],
            play_music: true,
            play_sound: true,
            frames: 0,
            nonzero_samples: 0,
            accepted_effects: 0,
            rejected_effects: 0,
            last_channel: BTreeMap::new(),
            last_event: BTreeMap::new(),
        }
    }
}
impl Mixer {
    /// Web Audio owns playback on the audio thread. Advance admission/cooldown
    /// bookkeeping without mixing discarded PCM on the browser's UI thread.
    pub fn advance_playback_clock(&mut self, frames: u64) {
        let elapsed = frames.saturating_sub(self.frames);
        self.frames = self.frames.max(frames);
        for voice in &mut self.effects {
            voice.position = voice
                .position
                .saturating_add(usize::try_from(elapsed.saturating_mul(2)).unwrap_or(usize::MAX));
        }
        self.effects.retain(|v| v.position < v.data.len());
        self.reservations.retain(|r| r.end > self.frames);
    }
    pub fn clear_cache(&mut self) {
        self.effects.clear();
        self.reservations.clear();
        self.music = None;
        self.fanfare_end = 0;
        self.music_fade_frames = 0;
        self.stop_tractor();
    }
    /// SPALSoundChannel.play ignores repeated play on the same looping path.
    /// This direct channel has no preset reservation, cooldown or game RNG.
    pub fn start_tractor(&mut self, data: Arc<[f32]>) -> bool {
        if !self.play_sound || data.is_empty() {
            return false;
        }
        if self.tractor.is_none() {
            self.tractor = Some(Voice {
                data,
                position: 0,
                volume: 1.,
            });
            self.tractor_starts += 1;
        }
        true
    }
    pub fn stop_tractor(&mut self) {
        if self.tractor.take().is_some() {
            self.tractor_stops += 1;
        }
    }
    pub fn tractor_playing(&self) -> bool {
        self.tractor.is_some()
    }
    pub fn music(&mut self, data: Arc<[f32]>, volume: f32) {
        self.music = Some(Voice {
            data,
            position: 0,
            volume,
        });
    }
    /// Source AudioManager 0x132775: reject full channels, then check channel
    /// cooldown_sound and preset/event cooldown_event, before choosing a variant.
    pub fn allows(&self, event: &str, name: &str, channel: &Channel) -> bool {
        let elapsed = |last: Option<&u64>, seconds: u32| {
            last.is_none_or(|t| self.frames.saturating_sub(*t) / 44100 >= seconds as u64)
        };
        let slot = effect_slot(event, name);
        let limit = if slot == "casualty" {
            3
        } else {
            channel.polyphony
        };
        self.play_sound
            && self.reservations.len() < 32
            && self
                .reservations
                .iter()
                .filter(|v| v.channel == slot && v.end > self.frames)
                .count()
                < limit
            && (can_restart(event, name)
                || elapsed(self.last_channel.get(name), channel.cooldown_sound)
                    && elapsed(self.last_event.get(event), channel.cooldown_event))
    }
    pub fn effect_event(
        &mut self,
        data: Arc<[f32]>,
        event: &str,
        name: &str,
        channel: &Channel,
    ) -> bool {
        let restart = can_restart(event, name);
        let allowed = self.allows(event, name, channel);
        let name = effect_slot(event, name);
        // The IPA reserves a slot even for a duplicate the player cannot hear.
        // Coalesce the same shot within a volley. A later shot can reuse its
        // slot and restart the attack over the quiet tail (2.22 s for art).
        if restart
            && self.play_sound
            && let Some(slot) = self.reservations.iter_mut().find(|r| {
                (r.channel == name || allowed)
                    && r.restartable
                        .as_ref()
                        .and_then(std::sync::Weak::upgrade)
                        .is_some_and(|clip| Arc::ptr_eq(&clip, &data))
            })
            && let Some(voice) = self
                .effects
                .iter_mut()
                .find(|v| Arc::ptr_eq(&v.data, &data))
        {
            if voice.position < 2 * 4410 {
                self.rejected_effects += 1;
                return false;
            }
            voice.position = 0;
            // Artillery and the cannon share a clip at different volumes.
            voice.volume = channel.volume;
            if slot.channel != name {
                name.clone_into(&mut slot.channel);
            }
            slot.end = self.frames + (data.len() / 2) as u64;
            self.accepted_effects += 1;
            return true;
        }
        if data.is_empty() || !allowed {
            self.rejected_effects += 1;
            return false;
        }
        self.reservations.push(Reservation {
            channel: name.into(),
            restartable: restart.then(|| Arc::downgrade(&data)),
            end: self.frames + (data.len() / 2) as u64,
        });
        if let Some(voice) = self
            .effects
            .iter_mut()
            .find(|v| Arc::ptr_eq(&v.data, &data))
        {
            // Some English damage and death lines share the same recording.
            if restart {
                voice.position = 0;
            }
            voice.volume = channel.volume;
        } else {
            if channel.volume > 0. && ducks_music(event) {
                self.fanfare_end = self.fanfare_end.max(self.frames + (data.len() / 2) as u64);
            }
            self.effects.push(Voice {
                data,
                position: 0,
                volume: channel.volume,
            });
        }
        if !restart {
            self.last_channel.insert(name.into(), self.frames);
            self.last_event.insert(event.into(), self.frames);
        }
        self.accepted_effects += 1;
        true
    }
    pub fn effect(&mut self, data: Arc<[f32]>, channel: &str, volume: f32, limit: usize) {
        self.effect_event(
            data,
            channel,
            channel,
            &Channel {
                volume,
                polyphony: limit,
                cooldown_event: 0,
                cooldown_sound: 0,
            },
        );
    }
    pub fn settings(&mut self, music: bool, sound: bool) {
        self.play_music = music;
        self.play_sound = sound;
        // onSettingsSetMusic: stops the theme. Enabling starts it from zero
        // through Audio.sync. onSettingsSetSound: gates new effects only.
        if !music {
            self.music = None;
        }
    }
    pub fn render(&mut self, output: &mut [f32]) {
        output.fill(0.);
        // Audio runs at 44.1 kHz stereo. Update the envelope once per frame
        // so both channels match, even across a fanfare ending mid-buffer.
        let mut music_gain = 1.;
        let fading = self.music_fade_frames != 0 || self.frames < self.fanfare_end;
        for (i, sample) in output.iter_mut().enumerate() {
            if fading && i % 2 == 0 {
                self.music_fade_frames = if self.frames + ((i / 2) as u64) < self.fanfare_end {
                    (self.music_fade_frames + 1).min(44100)
                } else {
                    self.music_fade_frames.saturating_sub(1)
                };
                music_gain = 1. - self.music_fade_frames as f32 / 44100.;
            }
            let mut v = 0.;
            if self.play_music
                && let Some(m) = &mut self.music
                && !m.data.is_empty()
            {
                v += m.data[m.position % m.data.len()] * m.volume * music_gain;
                m.position += 1;
            }
            if let Some(looping) = &mut self.tractor {
                v += looping.data[looping.position] * looping.volume;
                looping.position = (looping.position + 1) % looping.data.len();
            }
            {
                for e in &mut self.effects {
                    if let Some(s) = e.data.get(e.position) {
                        v += s * e.volume;
                        e.position += 1;
                    }
                }
            }
            *sample = v.clamp(-1., 1.);
            self.nonzero_samples += u64::from(*sample != 0.);
        }
        self.effects.retain(|e| e.position < e.data.len());
        self.frames += (output.len() / 2) as u64;
        self.reservations.retain(|r| r.end > self.frames);
    }
}
impl crate::production::State {
    pub fn audio_enabled(&self, key: &str) -> bool {
        self.systems
            .as_ref()
            .and_then(|s| s.preferences.get(key))
            .is_none_or(|v| v.as_bool().unwrap_or_else(|| v.as_i64().unwrap_or(1) != 0))
    }
    /// Settings are preferences, like camera changes, not a resource/quest action.
    /// Caller publishes only after the same atomic Profile.commit as gameplay.
    pub fn toggle_audio(&self, scene: &crate::Scene, key: &str) -> Result<(Self, String), String> {
        self.toggle_audio_checked(scene, key, false)
    }
    pub(crate) fn toggle_audio_checked(
        &self,
        scene: &crate::Scene,
        key: &str,
        authoritative: bool,
    ) -> Result<(Self, String), String> {
        if !["playMusic", "playSound"].contains(&key) {
            return Err("Unknown sound setting".into());
        }
        let mut next = self.clone();
        let enabled = !self.audio_enabled(key);
        next.systems
            .as_mut()
            .ok_or("Missing native preferences")?
            .preferences
            .insert(key.into(), enabled.into());
        next.validate_transition(scene, authoritative)?;
        Ok((
            next,
            format!(
                "{}: {}",
                if key == "playMusic" {
                    msg!(ui.music; self.language_id())
                } else {
                    msg!(ui.sound_effects; self.language_id())
                },
                if enabled {
                    msg!(ui.enabled; self.language_id())
                } else {
                    msg!(ui.disabled; self.language_id())
                }
            ),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fanfares_fade_only_music_until_the_last_clip_and_keep_the_loop_running() {
        let channel = Channel {
            volume: 0.5,
            polyphony: 3,
            cooldown_event: 0,
            cooldown_sound: 0,
        };
        let mut mixer = Mixer::default();
        mixer.music(Arc::from([1., -1.]), 0.4);
        let win: Arc<[f32]> = vec![0.2; 2 * 44100].into();
        assert!(mixer.effect_event(win.clone(), "ui/mission_win", "ui", &channel));
        let mut half_second = vec![0.; 44100];
        mixer.render(&mut half_second);
        // The music has fallen to half of 0.4. The fanfare is still 0.1.
        assert!((half_second[44098] - 0.3).abs() < 0.0001);
        assert!((half_second[44099] + 0.1).abs() < 0.0001);
        let lose: Arc<[f32]> = vec![0.4; 2 * 44100].into();
        assert!(mixer.effect_event(lose, "ui/mission_lose", "ui", &channel));
        mixer.render(&mut half_second);
        assert!((half_second[44099] - 0.3).abs() < 0.0001);
        mixer.render(&mut half_second);
        assert!((half_second[44099] - 0.2).abs() < 0.0001);
        assert_eq!(mixer.music.as_ref().unwrap().position, 3 * 44100);
        mixer.settings(true, false);
        assert!(!mixer.effect_event(win, "ui/mission_win", "ui", &channel));
        mixer.render(&mut half_second);
        assert!((half_second[44098] - 0.2).abs() < 0.0001);
        mixer.render(&mut half_second);
        assert_eq!(&half_second[44098..], &[0.4, -0.4]);
    }

    #[test]
    fn scout_death_is_audible_over_speech_and_restarts_a_shared_english_clip() {
        let speech = Channel {
            volume: 0.6,
            polyphony: 1,
            cooldown_event: 10,
            cooldown_sound: 5,
        };
        let mut mixer = Mixer::default();
        let clip: Arc<[f32]> = vec![0.5; 2 * 44100].into();
        let death = "soldatka_radio/death";
        assert!(mixer.effect_event(clip.clone(), "soldatka_radio/damage", "speak", &speech));
        mixer.advance_playback_clock(11025);
        assert!(mixer.effect_event(clip.clone(), death, "speak", &speech));
        assert_eq!(mixer.effects[0].position, 0);
        assert!(!mixer.effect_event(clip.clone(), death, "speak", &speech));
        assert!(!mixer.allows("soldat_radio/order", "speak", &speech));
        mixer.advance_playback_clock(22050);
        assert!(mixer.effect_event(clip.clone(), death, "speak", &speech));
        assert!(mixer.effect_event(Arc::from([0.3, 0.3]), "tank/death", "speak", &speech));
        assert!(mixer.effect_event(Arc::from([0.2, 0.2]), "zombie/death", "speak", &speech));
        assert!(!mixer.allows("soldat_radio/death", "speak", &speech));
        mixer.settings(false, false);
        mixer.advance_playback_clock(44100);
        assert!(!mixer.effect_event(clip, death, "speak", &speech));
    }

    #[test]
    fn four_defence_attacks_replay_after_a_click_without_resetting_its_cooldown() {
        let building = Channel {
            volume: 1.,
            polyphony: 5,
            cooldown_event: 5,
            cooldown_sound: 5,
        };
        for event in ["defence_cannon/shoot", "defence_weapon/shoot"] {
            let mut mixer = Mixer::default();
            let click = "defence_weapon/click";
            assert!(mixer.effect_event(Arc::from([0., 0.]), click, "building", &building));
            let clip: Arc<[f32]> = vec![0.25; 2 * 97920].into();
            for attack in 1..=4 {
                mixer.advance_playback_clock(attack * 33810); // 23 frames at 30 fps
                assert!(mixer.effect_event(clip.clone(), event, "building", &building));
                assert_eq!(mixer.effects[0].position, 0);
                assert_eq!(mixer.reservations.len(), 1);
                assert!(!mixer.effect_event(clip.clone(), event, "building", &building));
                assert!(!mixer.allows(click, "building", &building));
            }
            assert_eq!(mixer.accepted_effects, 5);
            mixer.advance_playback_clock(5 * 44100);
            assert!(mixer.allows(click, "building", &building));
        }
    }

    #[test]
    fn a_shared_shot_uses_the_new_channels_volume_and_respects_polyphony() {
        let mut mixer = Mixer::default();
        let building = Channel {
            volume: 1.,
            polyphony: 1,
            cooldown_event: 5,
            cooldown_sound: 5,
        };
        let battle = Channel {
            volume: 0.5,
            ..building
        };
        let clip: Arc<[f32]> = vec![0.25; 2 * 97920].into();
        assert!(mixer.effect_event(clip.clone(), "art/shoot", "battle", &battle));
        mixer.advance_playback_clock(44100);
        assert!(mixer.effect_event(clip, "defence_cannon/shoot", "building", &building));
        assert!(!mixer.allows("defence_weapon/shoot", "building", &building));
        assert!(mixer.allows("art/shoot", "battle", &battle));
        let mut out = [0.; 2];
        mixer.render(&mut out);
        assert_eq!(out, [0.25, 0.25]);
    }

    #[test]
    fn volleys_share_a_slot_and_a_later_shot_restarts_the_same_clip() {
        let mut mixer = Mixer::default();
        let battle = Channel {
            volume: 0.5,
            polyphony: 2,
            cooldown_event: 0,
            cooldown_sound: 0,
        };
        let shots: Arc<[f32]> = vec![0.1; 44100].into();
        let art: Arc<[f32]> = vec![0.2; 195840].into();
        assert!(mixer.effect_event(shots.clone(), "soldat_radio/shoot", "battle", &battle));
        assert!(!mixer.effect_event(shots, "soldat_radio/shoot", "battle", &battle));
        assert!(mixer.effect_event(art.clone(), "art/shoot", "battle", &battle));
        mixer.advance_playback_clock(11025);
        assert!(mixer.effect_event(art.clone(), "art/shoot", "battle", &battle));
        assert_eq!(mixer.reservations.len(), 2);
        assert_eq!(mixer.effects[1].position, 0);
        mixer.advance_playback_clock(97920);
        assert_eq!(mixer.reservations.len(), 1);
        mixer.settings(false, false);
        assert!(!mixer.effect_event(art, "art/shoot", "battle", &battle));
    }

    #[test]
    fn web_audio_clock_releases_finished_channels_without_replaying_samples() {
        let mut mixer = Mixer::default();
        let channel = Channel {
            volume: 1.,
            polyphony: 1,
            cooldown_event: 1,
            cooldown_sound: 0,
        };
        let clip: Arc<[f32]> = vec![0.25; 882].into();
        assert!(mixer.effect_event(clip.clone(), "click", "ui", &channel));
        mixer.advance_playback_clock(441);
        assert!(mixer.effects.is_empty());
        assert!(!mixer.allows("click", "ui", &channel));
        mixer.advance_playback_clock(44100);
        assert!(mixer.allows("click", "ui", &channel));
        assert!(mixer.effect_event(clip, "click", "ui", &channel));
        mixer.advance_playback_clock(0);
        assert_eq!(mixer.frames, 44100);
        assert_eq!(mixer.accepted_effects, 2);
    }
    #[test]
    fn real_callback_core_loops_music_limits_channels_clamps_and_mutes_without_replay() {
        let mut m = Mixer::default();
        m.music(Arc::from([0.5, -0.5]), 0.3);
        m.effect(Arc::from([1., 1., 1., 1.]), "ui", 1., 1);
        m.effect(Arc::from([1., 1.]), "ui", 1., 1);
        let mut out = [0.; 8];
        m.render(&mut out);
        assert_eq!(&out[..4], &[1., 0.85, 1., 0.85]);
        assert_eq!(m.effects.len(), 0);
        m.settings(false, false);
        m.render(&mut out);
        assert_eq!(out, [0.; 8]);
        m.effect(Arc::from([1., 1.]), "ui", 1., 5);
        assert!(m.effects.is_empty());
        m.settings(true, true);
        m.music(Arc::from([0.5, -0.5]), 0.3);
        m.render(&mut out);
        assert_eq!(&out[..2], &[0.15, -0.15]);
        assert!(m.nonzero_samples > 0);
    }
}
