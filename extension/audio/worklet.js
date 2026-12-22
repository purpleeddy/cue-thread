// Web Audio resamples to 16 kHz and downmixes to mono before process().
class Packetizer extends AudioWorkletProcessor {
  constructor() {
    super();
    this.packet = new Int16Array(640);
    this.offset = 0;
    this.done = false;
    this.port.onmessage = () => {
      this.done = true;
      if (this.offset) this.send(); // zero-pad the final partial packet
      this.port.postMessage(null);
    };
  }

  send() {
    this.port.postMessage(this.packet, [this.packet.buffer]);
    this.packet = new Int16Array(640);
    this.offset = 0;
  }

  process(inputs) {
    if (this.done) return false;
    const mono = inputs[0][0];
    if (mono) {
      for (let i = 0; i < mono.length; i++) {
        this.packet[this.offset++] = Math.max(-32768, Math.min(32767, Math.round(mono[i] * 32768)));
        if (this.offset === this.packet.length) this.send();
      }
    }
    return true;
  }
}

registerProcessor('cue-packets', Packetizer);
