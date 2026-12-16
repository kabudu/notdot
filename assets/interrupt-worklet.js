// Downmix and resample echo-cancelled microphone audio to 16 kHz mono in
// 100 ms chunks for notdot's local speech detector. Nothing is stored.
class Interrupt16k extends AudioWorkletProcessor {
  constructor() {
    super();
    this.step = sampleRate / 16000;
    this.position = 0;
    this.previous = 0;
    // A windowed sinc removes frequencies that would alias into speech.
    // The ring survives render boundaries and allocates nothing per sample.
    if (sampleRate > 16000) {
      this.ring = new Float32Array(32);
      this.taps = new Float32Array(31);
      this.head = 0;
      const cutoff = 6800 / sampleRate;
      let sum = 0;
      for (let i = 0; i < 31; i++) {
        const x = Math.PI * (i - 15);
        const sinc = x ? Math.sin(2 * cutoff * x) / x : 2 * cutoff;
        this.taps[i] = sinc * (.54 + .46 * Math.cos(x / 15));
        sum += this.taps[i];
      }
      for (let i = 0; i < 31; i++) this.taps[i] /= sum;
    }
    this.chunk = new Float32Array(1600);
    this.filled = 0;
  }
  process(inputs) {
    const input = inputs[0];
    if (!input || !input[0]) return true;
    for (let i = 0; i < input[0].length; i++) {
      let sample = 0;
      for (const channel of input) sample += channel[i];
      sample /= input.length;
      if (this.ring) {
        this.head = (this.head - 1) & 31;
        this.ring[this.head] = sample;
        sample = 0;
        for (let k = 0; k < 31; k++)
          sample += this.taps[k] * this.ring[(this.head + k) & 31];
      }
      while (this.position <= 1) {
        this.chunk[this.filled++] = this.previous + (sample - this.previous) * this.position;
        this.position += this.step;
        if (this.filled === this.chunk.length) {
          this.port.postMessage(this.chunk, [this.chunk.buffer]);
          this.chunk = new Float32Array(1600);
          this.filled = 0;
        }
      }
      this.position -= 1;
      this.previous = sample;
    }
    return true;
  }
}
registerProcessor('interrupt-16k', Interrupt16k);
