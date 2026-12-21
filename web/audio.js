// BufferSource playback runs on Web Audio's rendering thread. UI stalls can
// delay a new sound, but cannot loop a click or corrupt a ScriptProcessor block.
window.WarzoneAudio = (() => {
  let context,
    musicGain,
    musicFade,
    fanfareEnd = 0,
    soundGain,
    masterGain,
    masterVolume = 1,
    bytes = 0,
    serial = 0,
    musicEnabled = true,
    musicRequest = 0;
  const cache = new Map(),
    voices = new Map();
  const stats = { started: 0, duplicateStartsIgnored: 0, cacheBytes: 0, plays: [] };
  const init = () => {
    if (!context) {
      const Audio = window.AudioContext || window.webkitAudioContext;
      if (!Audio) return;
      try {
        context = new Audio({ sampleRate: 44100 });
      } catch (error) {
        console.warn("Web Audio unavailable:", error);
        return;
      }
      musicGain = context.createGain();
      soundGain = context.createGain();
      masterGain = context.createGain();
      masterGain.gain.value = masterVolume;
      musicFade = context.createGain();
      musicFade.connect(musicGain);
      musicGain.connect(masterGain);
      soundGain.connect(masterGain);
      masterGain.connect(context.destination);
    }
    context.resume().catch(console.error);
  };
  // Keep the music switch and master volume independent of the fanfare.
  // Schedule both ramps on the audio thread, even if the UI is busy loading
  // the next scene. Overlapping clips hold the fade until the last one ends.
  const fadeMusic = (end) => {
    const now = context.currentTime;
    end = Math.max(end, now);
    const gain = musicFade.gain;
    const from = gain.value;
    gain.cancelScheduledValues(now);
    gain.setValueAtTime(from, now);
    const fade = Math.min(from, end - now);
    if (fade > 0) gain.linearRampToValueAtTime(from - fade, now + fade);
    gain.setValueAtTime(from - fade, end);
    gain.linearRampToValueAtTime(1, end + 1 - (from - fade));
    fanfareEnd = end;
  };
  const stop = (kind) => {
    if (kind === 1 || kind === 3) musicRequest++;
    if ((kind === 0 || kind === 3) && context && context.currentTime < fanfareEnd) {
      fadeMusic(context.currentTime);
    }
    for (const [key, voice] of voices) {
      if (kind === 3 || voice.kind === kind) {
        voice.source.onended = null;
        voice.source.stop();
        voice.source.disconnect();
        voice.gain.disconnect();
        voices.delete(key);
      }
    }
  };
  const startVoice = (key, id, buffer, volume, kind, fanfare = false) => {
    const source = context.createBufferSource(),
      gain = context.createGain();
    source.buffer = buffer;
    source.loop = kind !== 0;
    gain.gain.value = volume;
    source.connect(gain);
    gain.connect(kind === 1 ? musicFade : soundGain);
    const voice = { source, gain, kind, endsAt: context.currentTime + buffer.duration };
    voices.set(key, voice);
    source.onended = () => {
      if (voices.get(key) === voice) voices.delete(key);
      source.disconnect();
      gain.disconnect();
    };
    source.start();
    if (fanfare && volume > 0 && voice.endsAt > fanfareEnd) fadeMusic(voice.endsAt);
    stats.started++;
    stats.plays.push({ id, kind, loop: source.loop, duration: buffer.duration });
    if (stats.plays.length > 32) stats.plays.shift();
  };
  const playMusic = (pointer, length, volume, heap) => {
    if (!context || !musicEnabled) return;
    stop(1);
    const request = musicRequest;
    const failed = (error) => {
      if (request === musicRequest) console.warn("Could not decode music:", error);
    };
    try {
      // The browser owns the decoded track. Copy only the MP3 because
      // decodeAudioData may detach its input after returning to WASM.
      const encoded = heap.slice(pointer, pointer + length).buffer;
      const pending = context.decodeAudioData(
        encoded,
        (buffer) => {
          if (request === musicRequest) startVoice("loop:1", -request, buffer, volume, 1);
        },
        failed,
      );
      pending?.catch(() => {});
    } catch (error) {
      failed(error);
    }
  };
  const play = (id, pointer, length, volume, kind, heap, restart = false, fanfare = false) => {
    if (!context) return;
    const key = kind === 0 ? `effect:${id}` : `loop:${kind}`;
    const previous = voices.get(key);
    if (previous && kind === 0 && context.currentTime < previous.endsAt) {
      if (!restart) {
        previous.gain.gain.value = volume;
        stats.duplicateStartsIgnored++;
        return;
      }
      previous.source.stop();
    }
    if (kind !== 0) stop(kind);
    let clip = cache.get(id);
    if (!clip) {
      const frames = length / 2,
        buffer = context.createBuffer(2, frames, 44100);
      const left = buffer.getChannelData(0),
        right = buffer.getChannelData(1);
      for (let i = 0, offset = pointer / 4; i < frames; i++) {
        left[i] = heap[offset + i * 2];
        right[i] = heap[offset + i * 2 + 1];
      }
      clip = { buffer, bytes: length * 4, used: ++serial };
      cache.set(id, clip);
      bytes += clip.bytes;
    }
    clip.used = ++serial;
    startVoice(key, id, clip.buffer, volume, kind, fanfare);
    while (bytes > 96 * 1024 * 1024 && cache.size > 1) {
      const oldest = [...cache]
        .filter(([key]) => key !== id)
        .sort((a, b) => a[1].used - b[1].used)[0];
      bytes -= oldest[1].bytes;
      cache.delete(oldest[0]);
    }
    stats.cacheBytes = bytes;
  };
  return {
    init,
    play,
    playMusic,
    stop,
    time: () => context?.currentTime || 0,
    stats,
    setVolume(value) {
      if (!Number.isFinite(value)) return;
      masterVolume = Math.max(0, Math.min(1, value));
      masterGain?.gain.setTargetAtTime(masterVolume, context.currentTime, 0.015);
    },
    settings(music, sound) {
      musicEnabled = music;
      if (!context) return;
      musicGain.gain.value = music ? 1 : 0;
      if (!music) stop(1);
      soundGain.gain.value = sound ? 1 : 0;
      if (!sound) {
        stop(0);
        stop(2);
      }
    },
  };
})();
