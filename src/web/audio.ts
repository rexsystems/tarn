// Sound for the browser version: tarn-server streams the player's mixed
// output as 20 ms 16-bit PCM frames over a WebSocket; an AudioWorklet plays
// them with a small jitter buffer. Also wires the Media Session (lock screen
// / headset buttons) to the player.
import { invoke } from './core';
import { listen } from './event';
import { el, webStyles } from './ui';

// Worklet: FIFO of interleaved stereo Float32 chunks. Waits for ~120 ms
// before starting, keeps latency under ~500 ms by dropping old chunks.
const WORKLET = `
class TarnPcm extends AudioWorkletProcessor {
  constructor() {
    super();
    this.q = []; this.off = 0; this.len = 0; this.started = false;
    this.port.onmessage = (e) => {
      if (e.data === 'flush') { this.q = []; this.off = 0; this.len = 0; this.started = false; return; }
      this.q.push(e.data); this.len += e.data.length / 2;
      const max = sampleRate * 0.5, keep = sampleRate * 0.2;
      if (this.len - this.off / 2 > max) {
        while (this.q.length > 1 && this.len - this.off / 2 > keep) {
          this.len -= this.q[0].length / 2; this.q.shift(); this.off = 0;
        }
      }
    };
  }
  process(_inputs, outputs) {
    const out = outputs[0], L = out[0], R = out[1] || out[0];
    if (!this.started && this.len - this.off / 2 >= sampleRate * 0.12) this.started = true;
    for (let i = 0; i < L.length; i++) {
      if (!this.started || !this.q.length) { L[i] = 0; R[i] = 0; continue; }
      const b = this.q[0];
      L[i] = b[this.off]; R[i] = b[this.off + 1]; this.off += 2;
      if (this.off >= b.length) { this.len -= b.length / 2; this.q.shift(); this.off = 0; }
    }
    if (!this.q.length) this.started = false;
    return true;
  }
}
registerProcessor('tarn-pcm', TarnPcm);
`;

let ctx: AudioContext | null = null;
let node: AudioWorkletNode | null = null;
let rate = 0;
let starting: Promise<void> | null = null;
let pill: HTMLElement | null = null;

async function makeContext(sampleRate: number) {
  if (ctx) {
    try {
      await ctx.close();
    } catch {
      /* already closed */
    }
  }
  rate = sampleRate;
  ctx = new AudioContext({ sampleRate, latencyHint: 'interactive' });
  const url = URL.createObjectURL(new Blob([WORKLET], { type: 'application/javascript' }));
  await ctx.audioWorklet.addModule(url);
  URL.revokeObjectURL(url);
  node = new AudioWorkletNode(ctx, 'tarn-pcm', { outputChannelCount: [2] });
  node.connect(ctx.destination);
  if (ctx.state !== 'running') showUnlock();
}

// Browsers only start audio after a click / key press on the page.
function showUnlock() {
  if (pill) return;
  webStyles();
  pill = el('div', { class: 'tw-pill' }, 'Click to turn on sound');
  pill.addEventListener('click', unlock);
  document.body.append(pill);
}
function unlock() {
  ctx?.resume().then(() => {
    if (ctx?.state === 'running') {
      pill?.remove();
      pill = null;
    }
  });
}

function onFrame(buf: ArrayBuffer) {
  const dv = new DataView(buf);
  const sr = dv.getUint32(0, true);
  const ch = dv.getUint16(4, true) || 1;
  const pcm = new Int16Array(buf, 8);
  if (!ctx || sr !== rate) {
    if (!starting) starting = makeContext(sr).finally(() => (starting = null));
    return;
  }
  const frames = Math.floor(pcm.length / ch);
  const out = new Float32Array(frames * 2);
  for (let i = 0; i < frames; i++) {
    const l = pcm[i * ch] / 32768;
    const r = ch > 1 ? pcm[i * ch + 1] / 32768 : l;
    out[i * 2] = l;
    out[i * 2 + 1] = r;
  }
  node?.port.postMessage(out, [out.buffer]);
}

function connect(retry = 500) {
  const proto = location.protocol === 'https:' ? 'wss' : 'ws';
  const ws = new WebSocket(`${proto}://${location.host}/api/audio`);
  ws.binaryType = 'arraybuffer';
  ws.onmessage = (m) => {
    if (m.data instanceof ArrayBuffer && m.data.byteLength > 8) onFrame(m.data);
  };
  ws.onopen = () => {
    retry = 500;
  };
  ws.onclose = () => {
    node?.port.postMessage('flush');
    setTimeout(() => connect(Math.min(retry * 2, 8000)), retry);
  };
}

function mediaSession() {
  const ms = navigator.mediaSession;
  if (!ms) return;
  const act = (a: MediaSessionAction, cmd: string) => {
    try {
      ms.setActionHandler(a, () => {
        unlock();
        invoke(cmd).catch(() => {});
      });
    } catch {
      /* unsupported action */
    }
  };
  act('play', 'toggle');
  act('pause', 'toggle');
  act('nexttrack', 'next');
  act('previoustrack', 'prev');
  let last = '';
  listen<any>('player', (e) => {
    const st = e.payload;
    ms.playbackState = st?.playing ? 'playing' : 'paused';
    const t = st?.track;
    const key = t ? `${t.id}` : '';
    if (key === last) return;
    last = key;
    if (!t) {
      ms.metadata = null;
      return;
    }
    ms.metadata = new MediaMetadata({
      title: t.title,
      artist: (t.artists ?? []).join(', '),
      album: t.album ?? '',
      artwork: t.cover ? [{ src: t.cover, sizes: '512x512' }] : [],
    });
  });
}

export function startAudio() {
  for (const ev of ['pointerdown', 'keydown']) {
    window.addEventListener(ev, unlock, { capture: true });
  }
  connect();
  mediaSession();
}
