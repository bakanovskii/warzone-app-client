import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";

const source = await readFile(new URL("../audio.js", import.meta.url), "utf8");

test("overlapping fanfares fade only the music bus and release on a manual stop", () => {
  const gains = [];
  const ramps = [];
  let context;
  const window = {
    AudioContext: class {
      constructor() {
        context = this;
        this.currentTime = 0;
      }
      resume = async () => {};
      createGain() {
        const node = {
          gain: {
            value: 1,
            cancelScheduledValues(at) {
              while (ramps.length && ramps.at(-1)[1] >= at) ramps.pop();
            },
            setValueAtTime(value, at) {
              ramps.push([value, at]);
            },
            linearRampToValueAtTime(value, at) {
              ramps.push([value, at]);
            },
          },
          connect(target) {
            this.target = target;
          },
          disconnect() {},
        };
        gains.push(node);
        return node;
      }
      createBuffer = () => ({ duration: 3, getChannelData: () => new Float32Array(2) });
      createBufferSource = () => ({ start() {}, stop() {}, connect() {}, disconnect() {} });
    },
  };
  vm.runInNewContext(source, { window, console });
  const { init, play, settings, setVolume } = window.WarzoneAudio;
  setVolume(0.35);
  init();
  const heap = new Float32Array(4);
  play(1, 0, 4, 0.4, 1, heap);
  play(2, 0, 4, 0.5, 0, heap);
  assert.equal(ramps.length, 0);
  play(3, 0, 4, 0.5, 0, heap, false, true);
  const [music, sound, master, fade, loop, click, fanfare] = gains;
  assert.equal(loop.target, fade);
  assert.equal(fade.target, music);
  assert.equal(click.target, sound);
  assert.equal(fanfare.target, sound);
  assert.deepEqual(ramps, [
    [1, 0],
    [0, 1],
    [0, 3],
    [1, 4],
  ]);
  context.currentTime = 2;
  fade.gain.value = 0;
  play(4, 0, 4, 0.5, 0, heap, false, true);
  assert.deepEqual(ramps.slice(-2), [
    [0, 5],
    [1, 6],
  ]);
  context.currentTime = 2.5;
  play(4, 0, 4, 0.5, 0, heap, false, true);
  assert.deepEqual(ramps.slice(-2), [
    [0, 5],
    [1, 6],
  ]);
  settings(false, false);
  assert.deepEqual(ramps.slice(-2), [
    [0, 2.5],
    [1, 3.5],
  ]);
  assert.equal(music.gain.value, 0);
  assert.equal(sound.gain.value, 0);
  assert.equal(master.gain.value, 0.35);
});

test("volume scales music and effects without changing either mute setting", () => {
  const gains = [];
  const destination = {};
  const window = {
    AudioContext: class {
      destination = destination;
      currentTime = 10;
      resume = async () => {};
      createGain() {
        const node = {
          gain: {
            value: 1,
            setTargetAtTime(value) {
              this.value = value;
            },
          },
          connect(target) {
            this.target = target;
          },
        };
        gains.push(node);
        return node;
      }
    },
  };
  vm.runInNewContext(source, { window, console });
  const audio = window.WarzoneAudio;
  audio.setVolume(0.35);
  audio.init();
  const [music, sound, master] = gains;
  assert.equal(music.target, master);
  assert.equal(sound.target, master);
  assert.equal(master.target, destination);
  assert.equal(master.gain.value, 0.35);
  audio.settings(true, false);
  audio.setVolume(0);
  assert.equal(master.gain.value, 0);
  assert.equal(music.gain.value, 1);
  assert.equal(sound.gain.value, 0);
  audio.setVolume(1);
  assert.equal(master.gain.value, 1);
  assert.equal(sound.gain.value, 0);
});

test("music decodes from a bounded MP3 copy and discards superseded decodes", () => {
  const pending = [];
  const sources = [];
  const createGain = () => ({ gain: { value: 1 }, connect() {}, disconnect() {} });
  const window = {
    AudioContext: class {
      destination = {};
      currentTime = 0;
      resume = async () => {};
      createGain = createGain;
      decodeAudioData(bytes, resolved) {
        pending.push({ bytes, resolved });
        return Promise.resolve();
      }
      createBufferSource() {
        const source = {
          start() {
            sources.push(this);
          },
          stop() {
            this.stopped = true;
          },
          connect() {},
          disconnect() {},
        };
        return source;
      }
    },
  };
  vm.runInNewContext(source, { window, console });
  const { init, playMusic, settings, stats } = window.WarzoneAudio;
  init();
  const heap = new Uint8Array([5, 1, 2, 3, 4, 6]);
  playMusic(1, 2, 0.8, heap);
  playMusic(3, 2, 0.8, heap);
  heap.fill(0);
  assert.deepEqual([...new Uint8Array(pending[0].bytes)], [1, 2]);
  assert.deepEqual([...new Uint8Array(pending[1].bytes)], [3, 4]);

  pending[0].resolved({ duration: 10 });
  assert.equal(sources.length, 0);
  pending[1].resolved({ duration: 20 });
  assert.equal(sources.length, 1);
  assert.equal(sources[0].loop, true);
  assert.equal(sources[0].buffer.duration, 20);
  assert.equal(stats.cacheBytes, 0);

  settings(false, true);
  assert.equal(sources[0].stopped, true);
  settings(true, true);
  playMusic(1, 2, 0.8, heap);
  settings(false, true);
  pending[2].resolved({ duration: 30 });
  assert.equal(sources.length, 1);
});

test("a later shot restarts its cached buffer without replaying duplicate UI sounds", () => {
  const sources = [];
  const window = {
    AudioContext: class {
      destination = {};
      currentTime = 0;
      resume = async () => {};
      createGain = () => ({ gain: { value: 1 }, connect() {}, disconnect() {} });
      createBuffer = () => ({ duration: 2.22, getChannelData: () => new Float32Array(2) });
      createBufferSource() {
        return {
          start() {
            sources.push(this);
          },
          stop() {
            this.stopped = true;
          },
          connect() {},
          disconnect() {},
        };
      }
    },
  };
  vm.runInNewContext(source, { window, console });
  const { init, play } = window.WarzoneAudio;
  init();
  const heap = new Float32Array(4);
  play(1, 0, 4, 0.5, 0, heap);
  play(1, 0, 4, 0.5, 0, heap);
  assert.equal(sources.length, 1);
  play(1, 0, 4, 0.5, 0, heap, true);
  assert.equal(sources.length, 2);
  assert.equal(sources[0].stopped, true);
  assert.equal(sources[0].buffer, sources[1].buffer);
  sources[0].onended();
  play(1, 0, 4, 0.5, 0, heap);
  assert.equal(sources.length, 2);
});
