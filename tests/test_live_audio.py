"""Exercise the Live sender on a virtual clock, without a model or network."""
import asyncio
from fractions import Fraction
from pathlib import Path
import importlib.util
import struct
from types import SimpleNamespace
import unittest
from unittest.mock import patch


class Frame:
    def __init__(self, *, samples, **_):
        self.samples = samples
        self.planes = [self]

    def update(self, data):
        self.data = data


spec = importlib.util.spec_from_file_location("codex_live", Path(__file__).parents[1] / "support/codex_live.py")
live = importlib.util.module_from_spec(spec)
spec.loader.exec_module(live)


class Clock:
    def __init__(self, blocks):
        self.now = 0.0
        self.blocks = iter(blocks)
        self.next = next(self.blocks, None)
        self.pending = bytearray()

    def time(self):
        return self.now

    async def sleep(self, delay):
        self.now += delay

    def read(self, fd, size):
        while self.next and self.next[0] <= self.now:
            self.pending.extend(self.next[1])
            self.next = next(self.blocks, None)
        if not self.pending and self.next:
            raise BlockingIOError
        data = self.pending[:size]
        del self.pending[:size]
        return data


def simulated_capture(clock):
    return patch.dict(live.PCMSource.recv.__globals__, {
        "asyncio": SimpleNamespace(get_running_loop=lambda: clock, sleep=clock.sleep, Event=asyncio.Event),
        "os": SimpleNamespace(read=clock.read, set_blocking=lambda *_: None),
    })


class LiveAudio(unittest.IsolatedAsyncioTestCase):
    def test_endpoint_waits_only_for_active_translation(self):
        for elapsed, quiet, active, done in [
            (3.99, 8, False, False),
            (4, 2, False, True),
            (5, 1, False, False),
            (8, 3, True, False),
            (9, 2, True, True),
            (9, 0, True, False),
            (15, 0, True, False),
            (15, 0, False, False),
            (15, 1.5, False, True),
            (30, 0, True, True),
        ]:
            with self.subTest(elapsed=elapsed, quiet=quiet, active=active):
                self.assertEqual(live.drain_complete(elapsed, quiet, active), done)

    def test_late_final_allows_another_queued_turn(self):
        self.assertFalse(live.drain_complete(12, 0, False))  # first done
        self.assertFalse(live.drain_complete(13, 1, False))
        self.assertFalse(live.drain_complete(13.1, 0, True))  # next delta
        self.assertFalse(live.drain_complete(14, 0, False))  # second done
        self.assertTrue(live.drain_complete(15.5, 1.5, False))
        self.assertTrue(live.drain_complete(30, 0, False))

    async def test_normal_capture_bursts_do_not_accelerate_or_insert_silence(self):
        # At steady state every 20 ms packet is audio, even when a device
        # hands us four or five of them in the same callback.
        frames = [struct.pack("<H", n + 1) * 320 for n in range(600)]
        for batch in (1, 2, 4, 5):
            with self.subTest(batch=batch):
                clock = Clock(((i + batch) * 0.02 + 0.003, b"".join(frames[i:i+batch]))
                              for i in range(0, len(frames), batch))
                with simulated_capture(clock):
                    track = live.PCMSource(Frame)
                    for _ in range(batch + 1):
                        self.assertFalse(any((await track.recv()).data))
                    for expected in frames:
                        self.assertEqual((await track.recv()).data, expected)
                    self.assertAlmostEqual(clock.now, (batch + len(frames)) * 0.02)

    async def test_packet_boundaries_with_short_device_callbacks(self):
        # Same packet boundary rule as CTAudioSession. A 16 ms device should
        # publish after 32, 48, 64 and 80 ms, not wait for 32 ms every time.
        ms = 2400
        pcm = b"".join(struct.pack("<H", n + 1) * 16 for n in range(ms))
        for samples in (256, 384, 512, 768, 960):
            with self.subTest(device_frames_at_48khz=samples):
                left, blocks = 0, []
                for i in range(1, ms):
                    right = min(ms, i * samples // 48)
                    if right // 20 > left // 20:
                        blocks.append(((right + (i % 6) + 1) / 1000, pcm[left*32:right*32]))
                        left = right
                    if right == ms:
                        break
                clock = Clock(blocks)
                with simulated_capture(clock):
                    track = live.PCMSource(Frame)
                    # Two initial quiet packets. Every subsequent packet
                    # contains exactly 20 ms of the original ordered audio.
                    for _ in range(2):
                        self.assertFalse(any((await track.recv()).data))
                    for offset in range(0, len(pcm), 640):
                        self.assertEqual((await track.recv()).data, pcm[offset:offset+640])
                    self.assertAlmostEqual(clock.now, (ms + 20) / 1000)

    async def test_irregular_device_blocks_and_final_partial_packet(self):
        # 1024 samples at 48 kHz give alternating 21 and 22 ms end
        # increments after conversion. Mark each millisecond independently.
        ms = 12017
        pcm = b"".join(struct.pack("<H", n + 1) * 16 for n in range(ms))
        batches = []
        left = 0
        for i in range(1, ms):
            right = min(ms, i * 64 // 3)
            batches.append(((right + i % 7) / 1000, pcm[left*32:right*32]))
            if right == ms:
                break
            left = right
        clock = Clock(batches)
        with simulated_capture(clock):
            track = live.PCMSource(Frame)
            audio = []
            for _ in range(ms // 20 + 6):
                frame = await track.recv()
                audio.extend(n for n, in struct.iter_unpack("<H", frame.data) if n)
                if track.eof.is_set() and not track.pending:
                    break
            self.assertTrue(track.eof.is_set())
            self.assertEqual(len(audio), 16 * ms)
            self.assertEqual(struct.pack(f"<{len(audio)}H", *audio), pcm)
            self.assertLess(clock.now - ms / 1000, 0.08)

    async def test_capture_stalls_recover_without_dropping_samples(self):
        frames = [struct.pack("<H", n + 1) * 320 for n in range(1000)]
        for stall in (0, 0.16, 0.4, 1.0):
            with self.subTest(stall=stall):
                # 40 ms capture batches. A stalled producer delivers the backlog together.
                batches = [((i + 2) * 0.02, frames[i] + frames[i+1]) for i in range(0, len(frames), 2)]
                clock = Clock((max(at, 4 + stall) if at >= 4 else at, data) for at, data in batches)
                with simulated_capture(clock):
                    track = live.PCMSource(Frame)
                    received = []
                    for i in range(1100):
                        frame = await track.recv()
                        self.assertEqual((frame.pts, frame.time_base), (i*320, Fraction(1, 16000)))
                        if any(frame.data):
                            received.append(frame.data)
                        if track.eof.is_set() and not track.pending:
                            break
                    self.assertEqual(received, frames)
                    self.assertLess(clock.now - 20, 0.12)

    async def test_readiness_event_and_terminal_states(self):
        for state in ("connected", "failed", "closed", "connecting"):
            with self.subTest(state=state):
                listeners = {}
                pc = SimpleNamespace(connectionState=state, on=listeners.__setitem__,
                                     remove_listener=lambda key, callback: self.assertEqual(
                                         listeners.pop(key), callback))
                waiting = asyncio.create_task(live.wait_connected(pc))
                if state == "connecting":
                    await asyncio.sleep(0)
                    pc.connectionState = "connected"
                    listeners["connectionstatechange"]()
                if state in ("failed", "closed"):
                    with self.assertRaises(ConnectionError):
                        await asyncio.wait_for(waiting, 1)
                else:
                    await asyncio.wait_for(waiting, 1)
                self.assertFalse(listeners)

    async def test_startup_measurement_is_opt_in_and_keeps_first_notification(self):
        with patch.dict("os.environ", {"CUETHREAD_PROFILE_STARTUP": ""}):
            server = live.AppServer(None)
            server.mark("answer")
            self.assertEqual(server.startup, {})
        with patch.dict("os.environ", {"CUETHREAD_PROFILE_STARTUP": "1"}):
            server = live.AppServer(None)
            server.mark("answer")
            first = server.startup["answer"]
            server.origin -= 1
            server.mark("answer")
            self.assertEqual(server.startup, {"answer": first})

    @patch.dict("os.environ", {"CUETHREAD_PROFILE_STARTUP": "1"})
    async def test_reject_non_subscription_before_creating_peer(self):
        from unittest.mock import AsyncMock, Mock
        peer = Mock()
        modules = {
            "aiortc": SimpleNamespace(AudioStreamTrack=object, RTCConfiguration=object,
                                      RTCPeerConnection=peer),
            "aiortc.contrib.media": SimpleNamespace(MediaBlackhole=object),
            "av": SimpleNamespace(AudioFrame=Frame),
        }
        for account in (None, {"type": "apiKey"}, {"type": "chatgpt", "planType": "free"}):
            server = live.AppServer(None)
            server.write = Mock()
            server.receive = AsyncMock(side_effect=[
                {"id": 1, "result": {}}, {"id": 2, "result": {"account": account}}])
            with patch.dict("sys.modules", modules), self.assertRaises(live.LoginRequired):
                await live.stream(server, "unused", "en")
            self.assertEqual([call.kwargs["method"] for call in server.write.call_args_list],
                             ["initialize", "initialized", "account/read"])
            peer.assert_not_called()
