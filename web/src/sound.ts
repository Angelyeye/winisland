// Tiny original 8-bit style sound cues synthesised with WebAudio.
// No audio assets are shipped or copied from other products.

let context: AudioContext | null = null;

function audio(): AudioContext | null {
  try {
    if (!context) {
      const Ctor = window.AudioContext ?? (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
      if (!Ctor) return null;
      context = new Ctor();
    }
    if (context.state === 'suspended') void context.resume();
    return context;
  } catch {
    return null;
  }
}

function tone(
  ctx: AudioContext,
  frequency: number,
  startOffset: number,
  duration: number,
  type: OscillatorType,
  volume: number,
): void {
  const oscillator = ctx.createOscillator();
  const gain = ctx.createGain();
  const start = ctx.currentTime + startOffset;
  oscillator.type = type;
  oscillator.frequency.value = frequency;
  gain.gain.setValueAtTime(0.0001, start);
  gain.gain.linearRampToValueAtTime(volume, start + 0.012);
  gain.gain.exponentialRampToValueAtTime(0.0001, start + duration);
  oscillator.connect(gain).connect(ctx.destination);
  oscillator.start(start);
  oscillator.stop(start + duration + 0.03);
}

export type SoundKind = 'request' | 'done' | 'error' | 'decision';

export function playSound(kind: SoundKind): void {
  const ctx = audio();
  if (!ctx) return;
  switch (kind) {
    case 'request':
      // Two bright square blips: "something needs you".
      tone(ctx, 880, 0, 0.09, 'square', 0.03);
      tone(ctx, 1174.66, 0.11, 0.15, 'square', 0.03);
      break;
    case 'done':
      // Rising triangle arpeggio.
      [523.25, 659.25, 783.99].forEach((f, i) => tone(ctx, f, i * 0.075, 0.17, 'triangle', 0.05));
      break;
    case 'error':
      tone(ctx, 220, 0, 0.18, 'sawtooth', 0.035);
      tone(ctx, 185, 0.16, 0.24, 'sawtooth', 0.035);
      break;
    case 'decision':
      tone(ctx, 1046.5, 0, 0.07, 'sine', 0.028);
      break;
  }
}
