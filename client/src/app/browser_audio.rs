//! Browser playback uses AudioBufferSourceNodes, not SDL's main-thread
//! ScriptProcessor callback. A slow save/draw cannot repeat its last PCM block.
use std::{
    collections::BTreeMap,
    ops::{Deref, DerefMut},
    sync::{Arc, Weak},
};
use warzone_app_client::sound::{Channel, Mixer, can_restart, ducks_music};

pub fn decode_mp3(raw: Vec<u8>, frames: usize) -> Option<Vec<f32>> {
    use std::io::Cursor;
    use symphonia::core::{formats::TrackType, formats::probe::Hint, io::MediaSourceStream};

    let stream = MediaSourceStream::new(Box::new(Cursor::new(raw)), Default::default());
    let mut format = symphonia::default::get_probe()
        .probe(
            Hint::new().with_extension("mp3"),
            stream,
            Default::default(),
            Default::default(),
        )
        .ok()?;
    let track = format.default_track(TrackType::Audio)?;
    let track_id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(track.codec_params.as_ref()?.audio()?, &Default::default())
        .ok()?;
    let sample_limit = frames * 2;
    let mut data = Vec::with_capacity(sample_limit);
    let mut samples = Vec::new();
    while let Some(packet) = format.next_packet().ok()? {
        if packet.track_id != track_id {
            continue;
        }
        let audio = decoder.decode(&packet).ok()?;
        if audio.spec().rate() != 44100 {
            return None;
        }
        audio.copy_to_vec_interleaved::<f32>(&mut samples);
        let remaining = sample_limit - data.len();
        match audio.spec().channels().count() {
            1 => data.extend(samples.iter().take(remaining / 2).flat_map(|v| {
                let stereo = v * std::f32::consts::FRAC_1_SQRT_2;
                [stereo, stereo]
            })),
            2 => data.extend_from_slice(&samples[..samples.len().min(remaining)]),
            _ => return None,
        }
        if data.len() == sample_limit {
            break;
        }
    }
    (!data.is_empty()).then_some(data)
}

unsafe extern "C" {
    fn wz_audio_clock() -> f64;
    fn wz_audio_play(
        id: u32,
        data: *const f32,
        len: usize,
        volume: f32,
        kind: u32,
        restart: u32,
        fanfare: u32,
    );
    fn wz_audio_music(data: *const u8, len: usize, volume: f32);
    fn wz_audio_settings(music: u32, sound: u32);
    fn wz_audio_stop(kind: u32);
}
pub fn play_music(encoded: &[u8], volume: f32) {
    unsafe { wz_audio_music(encoded.as_ptr(), encoded.len(), volume) };
}

pub struct Device<T> {
    output: T,
}
pub struct Output(pub Playback);
impl Device<Output> {
    pub fn new() -> Self {
        Self {
            output: Output(Playback {
                mixer: Mixer::default(),
                ids: BTreeMap::new(),
                serial: 0,
            }),
        }
    }
    pub fn lock(&mut self) -> &mut Output {
        self.output
            .0
            .mixer
            .advance_playback_clock((unsafe { wz_audio_clock() } * 44100.) as u64);
        &mut self.output
    }
}
pub struct Playback {
    mixer: Mixer,
    ids: BTreeMap<usize, (Weak<[f32]>, u32)>,
    serial: u32,
}
impl Deref for Playback {
    type Target = Mixer;
    fn deref(&self) -> &Mixer {
        &self.mixer
    }
}
impl DerefMut for Playback {
    fn deref_mut(&mut self) -> &mut Mixer {
        &mut self.mixer
    }
}
impl Playback {
    fn play(&mut self, data: &Arc<[f32]>, volume: f32, kind: u32, restart: bool, fanfare: bool) {
        let pointer = data.as_ptr() as usize;
        let id = self
            .ids
            .get(&pointer)
            .and_then(|(weak, id)| weak.upgrade().filter(|v| Arc::ptr_eq(v, data)).map(|_| *id));
        let id = id.unwrap_or_else(|| {
            self.serial += 1;
            self.ids
                .insert(pointer, (Arc::downgrade(data), self.serial));
            self.serial
        });
        unsafe {
            wz_audio_play(
                id,
                data.as_ptr(),
                data.len(),
                volume,
                kind,
                restart.into(),
                fanfare.into(),
            );
        }
    }
    pub fn effect_event(
        &mut self,
        data: Arc<[f32]>,
        event: &str,
        name: &str,
        channel: &Channel,
    ) -> bool {
        let accepted = self.mixer.effect_event(data.clone(), event, name, channel);
        if accepted {
            self.play(
                &data,
                channel.volume,
                0,
                can_restart(event, name),
                ducks_music(event),
            );
        }
        accepted
    }
    pub fn start_tractor(&mut self, data: Arc<[f32]>) -> bool {
        let playing = self.mixer.tractor_playing();
        let accepted = self.mixer.start_tractor(data.clone());
        if accepted && !playing {
            self.play(&data, 1., 2, false, false);
        }
        accepted
    }
    pub fn stop_tractor(&mut self) {
        if self.mixer.tractor_playing() {
            unsafe {
                wz_audio_stop(2);
            }
        }
        self.mixer.stop_tractor();
    }
    pub fn settings(&mut self, music: bool, sound: bool) {
        if self.mixer.play_music != music || self.mixer.play_sound != sound {
            unsafe {
                wz_audio_settings(music.into(), sound.into());
            }
        }
        self.mixer.settings(music, sound);
    }
    pub fn clear_cache(&mut self) {
        unsafe {
            wz_audio_stop(3);
        }
        self.mixer.clear_cache();
    }
}
