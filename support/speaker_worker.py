"""Bounded private IPC for offline WeSpeaker embeddings. No audio files/network.

The app embeds this code and launches it once from its speaker background lane.
stdin/stdout are private pipes. Each request and result has a matching integer ID.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import math
import os
import sys
import threading
import time
from pathlib import Path

MODEL_NAME = "wespeaker_en_voxceleb_resnet34.onnx"
MODEL_SIZE = 26_534_404
MODEL_SHA256 = "6928c40c3b5c695352998c261cb6f2250c4e52a991e324c0f63c2e10fe7c31f8"
VERSION = "2.0.4"
DIMENSION = 256
MIN_SAMPLES, MAX_SAMPLES = 14_400, 192_000
MAX_LINE = 520_000
SPEECH_VAD_SHA256 = "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6"
SPEECH_VAD_SIZE = 643_854
SEGMENTATION_SHA256 = "d582f4b4c6b48205de7e0643c57df0df5615a3c176189be3fc461e9d18827b5d"
SEGMENTATION_SIZE = 1_540_506
TIMELINE_EMBED_SHA256 = "c4947caf150b8502fdd75bbe4089b971ab1ec42e90ee3ba547faca2cde44d9ee"
TIMELINE_EMBED_SIZE = 26_485_264
QUIET_PCM_PEAK = 8 / 32768.0


class ClipRejected(ValueError):
    """Insufficient speech in one clip; the loaded runtime remains healthy."""


def emit(value):
    sys.stdout.write(json.dumps(value, separators=(",", ":"), allow_nan=False) + "\n")
    sys.stdout.flush()


def deny_network(event, args):
    # Speaker identification and microphone VAD use only private pipes.
    if event in ("socket.connect", "socket.bind", "socket.sendto", "socket.sendmsg"):
        if not isinstance(args[1], (str, bytes)):
            raise PermissionError("Speaker processing cannot use network sockets.")
    if event in ("socket.getaddrinfo", "socket.gethostbyname", "socket.gethostbyaddr", "socket.getnameinfo"):
        raise PermissionError("Speaker processing cannot use name services.")


def protect_process():
    # Disable crash core dumps containing audio. Kill an orphan even if the
    # parent exited while native inference was active instead of closing stdin.
    if os.name == "nt":
        return  # Windows workers belong to a kill-on-close job.
    import resource

    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    try:
        os.nice(10)
    except OSError:
        pass
    parent = os.getppid()

    def watch():
        while True:
            time.sleep(1)
            if os.getppid() != parent:
                os._exit(0)

    threading.Thread(target=watch, name="speaker-parent-watch", daemon=True).start()


def load_runtime():
    # All numerical thread limits must be set before importing native modules.
    for key in (
        "OMP_NUM_THREADS",
        "OPENBLAS_NUM_THREADS",
        "MKL_NUM_THREADS",
        "VECLIB_MAXIMUM_THREADS",
        "NUMEXPR_NUM_THREADS",
    ):
        os.environ[key] = "1"
    import numpy as np
    import sherpa_onnx

    if sherpa_onnx.__version__ != VERSION:
        raise ValueError("화자 인식 런타임 버전이 고정 값과 다릅니다.")
    return sherpa_onnx, np


def load(model: Path):
    if model.name != MODEL_NAME:
        raise ValueError("화자 모델 이름이 올바르지 않습니다.")
    verified_model(model.resolve(), MODEL_SIZE, MODEL_SHA256)
    sherpa_onnx, np = load_runtime()
    # This exact official model hash includes the 2026-12-07 global-mean CMN
    # metadata fix. Older uncentered exports do not separate speakers reliably:
    # https://github.com/k2-fsa/sherpa-onnx/issues/4405
    config = sherpa_onnx.SpeakerEmbeddingExtractorConfig(
        model=str(model), num_threads=1, debug=False, provider="cpu"
    )
    extractor = sherpa_onnx.SpeakerEmbeddingExtractor(config)
    if extractor.dim != DIMENSION:
        raise ValueError("화자 모델의 임베딩 차원이 올바르지 않습니다.")
    return extractor, np


def decode_pcm(np, encoded):
    if not isinstance(encoded, str) or len(encoded) > 512_000:
        raise ClipRejected("화자 분석 입력 크기가 올바르지 않습니다.")
    try:
        pcm = base64.b64decode(encoded, validate=True)
    except (ValueError, TypeError):
        raise ClipRejected("화자 분석 원음 형식이 올바르지 않습니다.") from None
    if len(pcm) % 2 or not MIN_SAMPLES * 2 <= len(pcm) <= MAX_SAMPLES * 2:
        raise ClipRejected("화자 분석에는 0.9~12초의 모노 16kHz 원음이 필요합니다.")
    return np.frombuffer(pcm, dtype="<i2").astype(np.float32) / 32768.0


def embed(extractor, np, encoded):
    samples = decode_pcm(np, encoded)
    # Silence has no speaker identity; never turn it into a confident vector.
    if float(np.sqrt(np.mean(samples * samples))) < 0.0005:
        raise ClipRejected("화자를 분석할 음성이 없습니다.")
    stream = extractor.create_stream()
    stream.accept_waveform(sample_rate=16_000, waveform=samples)
    stream.input_finished()
    if not extractor.is_ready(stream):
        raise ClipRejected("화자 분석에 충분한 음성이 없습니다.")
    result = list(extractor.compute(stream))
    if (
        len(result) != DIMENSION
        or not all(math.isfinite(x) for x in result)
        or sum(x * x for x in result) < 1e-12
    ):
        raise ValueError("화자 임베딩 결과가 올바르지 않습니다.")
    # The caller normalizes and clusters. Keep model inference separate from
    # identity decisions, particularly on short or overlapping speech.
    return result


def load_speech_vad(model: Path, *, live=False):
    """Optional local-only gate. A failure must not invalidate WeSpeaker."""
    if (
        not model.is_absolute()
        or model.suffix != ".onnx"
        or not model.is_file()
        or model.stat().st_size != SPEECH_VAD_SIZE
    ):
        raise ValueError("Optional speech model is unavailable")
    digest = hashlib.sha256()
    with model.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    if digest.hexdigest() != SPEECH_VAD_SHA256:
        raise ValueError("Optional speech model hash mismatch")
    import sherpa_onnx

    if sherpa_onnx.__version__ != VERSION:
        raise ValueError("Optional speech runtime version mismatch")
    config = sherpa_onnx.VadModelConfig()
    config.silero_vad.model = str(model)
    config.silero_vad.threshold = 0.6 if live else 0.5
    config.silero_vad.min_silence_duration = 0.096 if live else 0.5
    config.silero_vad.min_speech_duration = 0.128 if live else 0.25
    config.silero_vad.max_speech_duration = 20
    config.silero_vad.window_size = 512
    config.sample_rate = 16_000
    config.num_threads = 1
    config.provider = "cpu"
    return sherpa_onnx.VoiceActivityDetector(config, buffer_size_in_seconds=30)


def speech_present(vad, np, encoded):
    return detect_samples(vad, decode_pcm(np, encoded))


def detect_samples(vad, samples):
    detected = False
    vad.reset()

    def drain():
        nonlocal detected
        while not vad.empty():
            if len(vad.front.samples):
                detected = True
            vad.pop()

    try:
        for start in range(0, len(samples), 512):
            vad.accept_waveform(samples[start : start + 512])
            drain()
        # Finalize the exact clip. No past/future context or zero padding.
        vad.flush()
        drain()
        return detected
    finally:
        # Keep no clip audio or recurrent state for the next request.
        vad.reset()


def verified_model(path, size, digest):
    if not path.is_absolute() or not path.is_file() or path.stat().st_size != size:
        raise ValueError("Model is unavailable")
    with path.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != digest:
            raise ValueError("Model hash mismatch")
    return str(path)


class Timeline:
    def __init__(self, segmentation, embedding, np):
        import sherpa_onnx as so

        segment_model = verified_model(segmentation, SEGMENTATION_SIZE, SEGMENTATION_SHA256)
        embedding_model = verified_model(embedding, TIMELINE_EMBED_SIZE, TIMELINE_EMBED_SHA256)
        embedding_config = so.SpeakerEmbeddingExtractorConfig(
            model=embedding_model, num_threads=1, provider="cpu"
        )
        segment_config = so.OfflineSpeakerSegmentationModelConfig(
            pyannote=so.OfflineSpeakerSegmentationPyannoteModelConfig(
                model=segment_model, window_shift_ratio=0.35
            ),
            num_threads=1,
            provider="cpu",
        )
        self.detector = so.OfflineSpeakerDiarization(
            so.OfflineSpeakerDiarizationConfig(
                segmentation=segment_config,
                embedding=embedding_config,
                clustering=so.FastClusteringConfig(num_clusters=-1, threshold=0.7),
                min_duration_on=0.20,
                min_duration_off=0.28,
            )
        )
        self.extractor = so.SpeakerEmbeddingExtractor(embedding_config)
        self.tracks = [None, None]
        self.np = np

    def process(self, request):
        channel, epoch = request["channel"], request["epoch"]
        offset, start, end = (request[key] for key in ("offset", "start", "end"))
        waveform = decode_pcm(self.np, request["pcm_s16le"])
        right = offset + len(waveform) // 16
        if (
            type(channel) is not int
            or channel not in range(2)
            or type(epoch) is not int
            or epoch <= 0
            or not 0 <= offset <= start < end <= right
            or end - start > 2000
        ):
            raise ValueError("Invalid speaker timeline window")
        current = self.tracks[channel]
        if current is None:
            current = self.tracks[channel] = SpeakerTrack(epoch)
        elif current.epoch != epoch:
            current.epoch = epoch
            current.previous.clear()
        # Even the peak is below the direct speaker extractor's RMS floor.
        # Check the whole context so a short pause cannot blank a nearby turn.
        if float(waveform.max()) <= QUIET_PCM_PEAK and float(waveform.min()) >= -QUIET_PCM_PEAK:
            current.previous.clear()
            return []
        rows = [
            (
                max(offset, offset + round(r.start * 1000)),
                min(right, offset + round(r.end * 1000)),
                int(r.speaker),
            )
            for r in self.detector.process(waveform).sort_by_start_time()
        ]
        return current.assign(
            rows, start, end, lambda label: self.solo_vector(waveform, rows, label, offset)
        )

    def solo_vector(self, waveform, rows, speaker, offset):
        solo = self.np.zeros(len(waveform), dtype=bool)
        other = solo.copy()
        for start, end, label in rows:
            mask = solo if label == speaker else other
            mask[(start - offset) * 16 : (end - offset) * 16] = True
        voice = waveform[solo & ~other][:64_000]
        if len(voice) < 16_000:
            return None
        stream = self.extractor.create_stream()
        stream.accept_waveform(16_000, self.np.ascontiguousarray(voice))
        stream.input_finished()
        if not self.extractor.is_ready(stream):
            return None
        vector = self.np.asarray(self.extractor.compute(stream))
        length = float(self.np.linalg.norm(vector))
        return vector / length if math.isfinite(length) and length > 1e-6 else None


class SpeakerTrack:
    def __init__(self, epoch):
        self.epoch = epoch
        self.previous = []
        self.centers = {}
        self.next_id = 0

    def assign(self, rows, start, end, vector_for):
        local_ids = sorted({label for a, b, label in rows if b > a})
        scores = {}
        for a, b, local in rows:
            for c, d, existing in self.previous:
                shared = min(b, d) - max(a, c)
                if shared > 0:
                    edge = (local, existing)
                    scores[edge] = scores.get(edge, 0) + shared
        mapping, used = {}, set()
        for (local, existing), shared in sorted(scores.items(), key=lambda edge: edge[1], reverse=True):
            if shared >= 400 and local not in mapping and existing not in used:
                mapping[local] = existing
                used.add(existing)
        for local in local_ids:
            if not any(a < end and b > start and label == local for a, b, label in rows):
                continue
            vector = vector_for(local)
            if local not in mapping:
                ranked = (
                    sorted(
                        (
                            (float(known @ vector), label)
                            for label, known in self.centers.items()
                            if label not in used
                        ),
                        reverse=True,
                    )
                    if vector is not None
                    else []
                )
                if (
                    ranked
                    and ranked[0][0] >= 0.53
                    and (len(ranked) == 1 or ranked[0][0] - ranked[1][0] >= 0.06)
                ):
                    mapping[local] = ranked[0][1]
                elif self.next_id < 64:
                    mapping[local] = self.next_id
                    self.next_id += 1
                else:
                    continue
                used.add(mapping[local])
            if vector is not None:
                existing = mapping[local]
                known = self.centers.get(existing)
                if known is None:
                    self.centers[existing] = vector
                elif float(known @ vector) > 0.65:
                    combined = known * 0.9 + vector * 0.1
                    self.centers[existing] = combined / float((combined @ combined) ** 0.5)
        self.previous = [(a, b, mapping[label]) for a, b, label in rows if b > a and label in mapping]
        return [
            (max(a, start), min(b, end), label) for a, b, label in self.previous if b > start and a < end
        ]


def microphone_gate(model):
    """One detector per microphone epoch, independent of speaker identification."""
    import numpy as np

    vad = load_speech_vad(model, live=True)
    emit({"ready": True})
    for line in sys.stdin:
        request = json.loads(line)
        raw = base64.b64decode(request["pcm_s16le"], validate=True)
        if request.get("isolated") is True:
            if not 3200 <= len(raw) <= 48000 or len(raw) % 2:
                raise ValueError("Invalid short response")
            # Normalize only the detector copy. Use the loudest complete
            # 20 ms frame to limit gain on replies with a strong onset.
            samples = np.frombuffer(raw, dtype="<i2").astype(np.float32)
            blocks = samples[: samples.size // 320 * 320].reshape(-1, 320)
            peak_rms = math.sqrt(float((blocks * blocks).mean(axis=1).max()))
            gain = max(4.0, min(16.0, 3000.0 / max(1.0, peak_rms)))
            speech = detect_samples(vad, np.tanh(samples * gain / 32768))
            emit({"id": request["id"], "speech": speech})
            continue
        if not 0 < len(raw) <= 2560:
            raise ValueError("Invalid microphone frame")
        # Boost quiet syllables only in the detector. Soft-limit loud peaks.
        # The recognizer always receives the original PCM.
        vad.accept_waveform(np.tanh(np.frombuffer(raw, dtype="<i2").astype(np.float32) / 8192))
        speaking = vad.is_speech_detected()
        while not vad.empty():
            speaking = True
            vad.pop()
        emit({"id": request["id"], "speech": speaking})


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--model", type=Path, required=True)
    parser.add_argument("--speech-vad-model", type=Path)
    parser.add_argument("--segment-model", type=Path)
    parser.add_argument("--timeline-embedding", type=Path)
    parser.add_argument("--timeline-only", action="store_true")
    args = parser.parse_args()
    protect_process()
    extractor = None
    timeline = None
    try:
        if args.timeline_only:
            _, np = load_runtime()
            if not args.segment_model or not args.timeline_embedding or args.speech_vad_model:
                raise ValueError("Invalid timeline worker configuration")
            timeline = Timeline(args.segment_model, args.timeline_embedding, np)
            hello = {"ready": True, "timeline_ready": True}
        else:
            extractor, np = load(args.model)
            hello = {"ready": True, "dimension": DIMENSION, "model_sha256": MODEL_SHA256}
    except Exception:
        emit({"ready": False, "error": "화자 인식 모델을 열지 못했습니다. 화자 모델 설치를 확인하세요."})
        return 1
    speech_vad = None
    if args.speech_vad_model is not None:
        try:
            speech_vad = load_speech_vad(args.speech_vad_model)
        except Exception:
            pass
        hello["speech_vad_ready"] = speech_vad is not None
        if speech_vad is not None:
            hello["speech_vad_sha256"] = SPEECH_VAD_SHA256
    if not args.timeline_only and args.segment_model and args.timeline_embedding:
        try:
            timeline = Timeline(args.segment_model, args.timeline_embedding, np)
        except Exception:
            pass
        hello["timeline_ready"] = timeline is not None
    emit(hello)
    while True:
        line = sys.stdin.buffer.readline(MAX_LINE + 1)
        if not line:
            return 0
        if len(line) > MAX_LINE or not line.endswith(b"\n"):
            return 1
        request_id = None
        try:
            request = json.loads(line)
            request_id = request.get("id")
            if type(request_id) is not int or not 0 <= request_id <= (1 << 64) - 1:
                return 1
            operation = request.get("operation", "embed")
            if operation == "speech":
                try:
                    if speech_vad is None:
                        raise ValueError("Optional speech gate is unavailable")
                    detected = speech_present(speech_vad, np, request.get("pcm_s16le"))
                    emit({"id": request_id, "speech": detected})
                except Exception:
                    speech_vad = None
                    emit({"id": request_id, "speech_unavailable": True})
            elif operation == "timeline":
                if timeline is None:
                    raise ValueError("Timeline models are unavailable")
                emit({"id": request_id, "segments": timeline.process(request)})
            elif operation == "embed" and extractor is not None:
                vector = embed(extractor, np, request.get("pcm_s16le"))
                emit({"id": request_id, "embedding": vector})
            else:
                raise ValueError("Unsupported request")
        except ClipRejected:
            emit({"id": request_id, "rejected": True})
        except Exception:
            # Do not echo request data or third-party errors into logs or IPC.
            emit({"id": request_id, "error": "이 구간의 화자를 분석하지 못했습니다."})


if __name__ == "__main__":
    sys.addaudithook(deny_network)
    if sys.argv[1:2] == ["--microphone-gate"]:
        microphone_gate(Path(sys.argv[2]))
    else:
        raise SystemExit(main())
