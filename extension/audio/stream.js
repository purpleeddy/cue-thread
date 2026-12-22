import { prepare } from '../asr/index.js';

chrome.runtime.onConnect.addListener(port => {
  if (port.name !== 'audio' || port.sender.tab) return;
  let asr, translator, pipeline, stream, playback, analysis, node, drained;
  const controller = new AbortController();
  let closed = false, stopping = false, seq = 0;
  const emit = message => {
    if (!closed) port.postMessage(message);
  };
  const heartbeat = setInterval(() => emit({ type: 'heartbeat' }), 15000);

  function releaseCapture() {
    drained?.();
    node?.port.close();
    stream?.getTracks().forEach(track => track.stop());
    for (const context of [analysis, playback]) {
      if (context && context.state !== 'closed') context.close();
    }
    analysis = playback = node = stream = null;
  }

  function dispose() {
    closed = true;
    controller.abort();
    clearInterval(heartbeat);
    releaseCapture();
    pipeline?.close();
    asr?.close();
    translator?.destroy();
    asr = translator = pipeline = null;
  }

  function fail(error) {
    emit({ type: 'error', message: error.message || String(error) });
    dispose();
  }

  async function setup({ engine, target, model, speakers }) {
    if (engine === 'chrome') {
      const { createPipeline } = await import('./pipeline.js');
      if (closed) return;
      const { signal } = controller;
      await Promise.all([
        Translator.create({
          sourceLanguage: target === 'en' ? 'ko' : 'en',
          targetLanguage: target, signal,
        }).then(value => { if (closed) value.destroy(); else translator = value; }),
        prepare((value, download) => emit({ type: 'progress', value, download }), model, signal)
          .then(value => { if (closed) value.close(); else asr = value; })
      ]);
      if (closed) return dispose();
      pipeline = await createPipeline({ asr, translator, target, emit, fail, speakers });
      if (closed) return dispose();
    }
    emit({ type: 'ready', model: asr?.name });
  }

  function packet({ data }) {
    if (closed) return;
    if (data === null) return drained?.();
    try {
      if (pipeline) pipeline.push(data);
      else {
        const pcm = btoa(String.fromCharCode(...new Uint8Array(data.buffer)));
        emit({ type: 'audio', seq: seq++, pcm });
      }
    } catch (error) {
      fail(error);
    }
  }

  async function capture(id) {
    stream = await navigator.mediaDevices.getUserMedia({
      audio: { mandatory: { chromeMediaSource: 'tab', chromeMediaSourceId: id } },
      video: false,
    });
    if (closed) return dispose();
    stream.getAudioTracks()[0].onended = () => emit({ type: 'ended' });

    // Tab capture silences the original tab. Keep stereo playback at device rate.
    playback = new AudioContext();
    playback.createMediaStreamSource(stream).connect(playback.destination);
    await playback.resume();
    if (closed) return;

    analysis = new AudioContext({ sampleRate: 16000, sinkId: { type: 'none' } });
    await analysis.audioWorklet.addModule('./worklet.js');
    if (closed) return;
    node = new AudioWorkletNode(analysis, 'cue-packets', {
      channelCount: 1, channelCountMode: 'explicit', numberOfOutputs: 0,
    });
    node.port.onmessage = packet;
    node.onprocessorerror = () => fail(Error('Audio processing failed'));
    analysis.createMediaStreamSource(stream).connect(node);
    emit({ type: 'live' });
    await analysis.resume();
  }

  async function stop() {
    if (stopping || closed) return;
    stopping = true;
    if (node) {
      await new Promise(resolve => {
        const timeout = setTimeout(resolve, 1000);
        drained = () => { clearTimeout(timeout); resolve(); };
        node.port.postMessage('flush');
      });
    }
    releaseCapture();
    await pipeline?.finish();
    emit({ type: 'stopped' });
    dispose();
  }

  port.onDisconnect.addListener(dispose);
  port.onMessage.addListener(message => {
    if (closed) return;
    switch (message.type) {
      case 'prepare': setup(message).catch(fail); break;
      case 'capture': capture(message.id).catch(fail); break;
      case 'stop': stop().catch(fail); break;
    }
  });
});
