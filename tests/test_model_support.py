"""Offline adapter/installer checks. No model or runtime downloads."""

import base64
import hashlib
import importlib.util
import io
import json
import os
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

SUPPORT = Path(__file__).resolve().parents[1] / "support"


def load(name):
    spec = importlib.util.spec_from_file_location(name, SUPPORT / (name + ".py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


installer = load("install_models")
worker = load("model_worker")
speaker = load("speaker_worker")


class Response(io.BytesIO):
    def geturl(self):
        return "https://huggingface.co/immutable-artifact"


class Opener:
    def __init__(self, payload):
        self.payload = payload

    def open(self, *args, **kwargs):
        return Response(self.payload)


class Samples(list):
    def astype(self, dtype):
        return self

    def __truediv__(self, denominator):
        return Samples(sample / denominator for sample in self)


class FakeNumpy:
    float32 = "float32"

    @staticmethod
    def frombuffer(pcm, dtype):
        assert dtype == "<i2"
        return Samples(sample[0] for sample in struct.iter_unpack("<h", pcm))

    @staticmethod
    def zeros(count, dtype):
        return Samples([0.0] * count)


class FakeStreamingSession:
    def __init__(self):
        self.states = []
        self.feeds = []
        self.finished = []
        self.fixed_text = ""

    def init_streaming(self, **settings):
        assert settings["chunk_size_sec"] == 0.5 and settings["sample_rate"] == 16_000
        assert settings["max_context_sec"] == 12.0
        state = SimpleNamespace(
            context=settings["context"],
            language=settings["language"],
            text="",
            stable_text="",
            samples=0,
            pending=0,
            buffer=range(0),
            chunk_id=0,
            chunk_size_samples=8000,
        )
        self.states.append(state)
        return state

    def feed_audio(self, pcm, state):
        self.feeds.append((list(pcm), state))
        state.samples += len(pcm)
        state.pending += len(pcm)
        while state.pending >= state.chunk_size_samples:
            state.text = self.fixed_text or f"samples {state.samples}"
            state.pending -= state.chunk_size_samples
            state.chunk_id += 1
        state.buffer = range(state.pending)
        return state

    def finish_streaming(self, state):
        self.finished.append(state)
        if state.samples:
            state.text = f"samples {state.samples}"
        if state.pending:
            state.chunk_id += 1
        state.stable_text = state.text
        state.pending = 0
        state.buffer = range(0)
        return state


class SpokenAmountTests(unittest.TestCase):
    def test_retry_only_copied_counts_and_require_same_unit(self):
        translator = object.__new__(worker.HyTranslator)
        request = {
            "text": "Annual spending reached twenty-five thousand crore.",
            "context": ["Earlier spending was thirty thousand crore."],
        }
        copied = "연간 지출은 30,000크로르로 감소했습니다."
        fixed = "연간 지출은 25,000크로르로 감소했습니다."
        for retry in [fixed, "25,000달러", "2,500크로르", "25,000크로르와 5명", "−25000크로르", TimeoutError()]:
            with patch.object(translator, "complete", side_effect=[copied, retry]) as call:
                self.assertEqual(translator.translate(request), fixed if retry == fixed else copied)
                self.assertEqual(call.call_count, 2)
                self.assertNotIn("Earlier spending", call.call_args.args[0])
        for result in [fixed, "4,000크로르", "30,000달러"]:
            with patch.object(translator, "complete", return_value=result) as call:
                self.assertEqual(translator.translate(request), result)
                self.assertEqual(call.call_count, 1)

    def test_signed_currency_instruction_only_on_review(self):
        instruction = "Copy the signed amount exactly"
        text = "It was -3,125,000 USD."
        self.assertIn(instruction, worker.hy_prompt({"text": text, "review": True})[0])
        self.assertNotIn(instruction, worker.hy_prompt({"text": text})[0])
        for other in ("A-3,125 USD", "3,125 USD", "-3,125 shares", "-3,125 Eurostar tickets"):
            self.assertNotIn(instruction, worker.hy_prompt({"text": other, "review": True})[0])

    def test_review_expands_only_simple_currency_scales(self):
        for original, expected in [
            ("We earned 83 million pounds.", "We earned 83,000,000 pounds."),
            ("It was -9.07 billion USD.", "It was -9,070,000,000 USD."),
            ("1.001 million euros", "1,001,000 euros"),
            ("Paid 0.43 million dollars", "Paid 430,000 dollars"),
            ("2.75 thousand euros", "2,750 euros"),
            ("Increased to 35 million yen", "Increased to 35,000,000 yen"),
        ]:
            self.assertEqual(worker.hy_prompt({"text": original})[1], "[Source Text]\n" + original)
            reviewed = worker.hy_prompt({"text": original, "review": True})
            self.assertEqual(reviewed[1], "[Source Text]\n" + expected)
        for original in [
            "1.2345 million USD",
            "2 million downloads",
            "5 to 7 million euros",
            "5–7 million pounds",
            "1/2 million dollars",
            "one point 2 million dollars",
            "1,250 million dollars",
            "20 million eurosceptics",
        ]:
            self.assertEqual(worker.expand_review_amounts(original), original)

    def test_review_repeats_only_unambiguous_range_units(self):
        source = "Between 6 and 11 million USD."
        self.assertEqual(worker.expand_review_amounts(source), "Between 6,000,000 USD and 11,000,000 USD.")
        for other in ("Between 6 and 11 million users.", "Between 6 and 11 million USD/JPY.",
                      "Between 12 and 11 million USD.", "In 2018 between 6 and 11 million euros."):
            self.assertEqual(worker.expand_review_amounts(other), other)

    def test_counts(self):
        for phrase, expected in [
            ("One Hundred", 100),
            ("fourteen hundred", 1400),
            ("sixteen hundred", 1600),
            ("one hundred and eleven", 111),
            ("five thousand", 5000),
            ("forty-two thousand", 42000),
            ("fifty one thousand", 51000),
            ("ninety-five thousand eight hundred", 95800),
            ("one thousand and five", 1005),
            ("three thousand one hundred and ten", 3110),
            ("nine hundred and ninety-nine thousand nine hundred and ninety-nine", 999999),
        ]:
            for unit in ("crore", "Crores", "lakh", "LAKHS"):
                source = f"Profit stood at {phrase}  {unit}, net."
                with self.subTest(source=source):
                    out = worker.normalize_indian_amounts(source)
                    self.assertEqual(out, f"Profit stood at {expected:,}  {unit}, net.")
                    self.assertEqual(worker.normalize_indian_amounts(out), out)

    def test_no_partial_or_unsafe_rewrite(self):
        for phrase in [
            "zero",
            "ninety-nine",
            "one two hundred",
            "a hundred",
            "two hundred and",
            "hundred five hundred",
            "one thousand ten hundred",
            "twenty hundred",
            "eleven hundred thousand",
            "two thousand one thousand",
            "three thousand and hundred",
            "one hundred thirty twelve",
            "one hundred, five thousand",
            "twenty--one thousand",
            "ten-two thousand",
            "ten - two thousand",
            "ten–two thousand",
            "one-hundred",
            "one point five thousand",
            "zero decimal two hundred",
            "1.5 thousand",
            "minus one thousand",
            "-one thousand",
            "a negative of four thousand",
            "two and a half thousand",
            "half a million five hundred",
            "a third of two hundred",
            "ten to two hundred",
            "between one and two hundred",
            "100 or two hundred",
            "one million and five hundred",
            "1 lakh fifty thousand",
            "one hundred plus two hundred",
            "one hundred / two thousand",
            "two hundred and twenty thousand and one hundred",
            "90,000",
            "2 hundred",
            "ten thousand two hundred five hundred",
            "½ five hundred",
            "five hundred-",
            "five hundred per",
            "three hundred fifty-five point five",
        ]:
            text = f"We recorded {phrase} crore."
            with self.subTest(text=text):
                self.assertEqual(worker.normalize_indian_amounts(text), text)

    def test_context(self):
        for text in [
            'They said "one thousand crore".',
            "‘One hundred lakh’",
            "'two thousand crore'",
            "One thousand crore and three lakh",
            "one hundred crore to two hundred crore",
            "two thousand crore plus taxes",
            "one hundred crore-equivalent",
            "two hundred crore and a half",
            "two hundred crore (estimated)",
            "one hundred crore per year",
            "five hundred crore/ten",
            "one hundred crore or more",
            "five thousand crore2",
            "one hundred crore – 200",
            "2. five thousand crore",
            "five hundred lakh%",
            "one hundred thousand " * 10000 + "five hundred crore",
        ]:
            self.assertEqual(worker.normalize_indian_amounts(text), text)

    def test_hyphens(self):
        text = "Profit was sixteen hundred crore, down on a year-on-year basis."
        self.assertEqual(worker.normalize_indian_amounts(text), text.replace("sixteen hundred", "1,600"))
        for risk in ["year-on-year-minus", "year-on-year -", "ten-twenty", "twenty - one"]:
            text = f"{risk} two hundred crore"
            self.assertEqual(worker.normalize_indian_amounts(text), text)

    def test_calendar_quarters(self):
        for ending in ("for the quarter", "at the end of the quarter", "this quarter"):
            prompt = f"Costs reached thirty-four thousand crore {ending}."
            self.assertEqual(
                worker.normalize_indian_amounts(prompt), f"Costs reached 34,000 crore {ending}."
            )

    def test_sentence_boundaries(self):
        self.assertEqual(
            worker.normalize_indian_amounts(
                "One point two percent. Two thousand crores! Is it four hundred lakh?"
            ),
            "One point two percent. 2,000 crores! Is it 400 lakh?",
        )

    def test_only_normalize_model_input_without_user_terms(self):
        request = {"text": "Sales reached forty-two thousand crore."}
        self.assertIn("42,000 crore", worker.hy_prompt(request)[1])
        request["terminology"] = [["Sales", "매출"]]
        self.assertEqual(worker.hy_prompt(request)[1], "[Source Text]\n" + request["text"])


class OfflineModels(unittest.TestCase):
    def test_hy7_profiles_pass_the_pinned_file_to_the_local_server(self):
        base = json.loads((SUPPORT / "catalog.json").read_bytes())
        portable = json.loads((SUPPORT / "portable_catalog.json").read_bytes())
        for ident, key, quant, size in (
            ("advanced", "hy7q4", "Q4_K_M", 5_145_531_232),
            ("maximum", "hy7q8", "Q8_0", 8_725_748_608),
        ):
            profile = next(p for p in base["profiles"] if p["id"] == ident)
            self.assertEqual((profile["qwen"], profile["hy"]), ("qwen17", key))
            self.assertEqual(portable["recognizers"][profile["qwen"]]["qwen"], "qwen17cpu")
            (entry,) = base["components"][key]["files"]
            self.assertEqual(entry["size"], size)
            self.assertEqual(entry["path"], f"Hy-MT3-7B-{quant}.gguf")
            self.assertEqual(
                entry["url"],
                "https://huggingface.co/tencent/Hy-MT3-7B-GGUF/resolve/"
                f"4447cb3fa166b0a9b7219fe942a7fa979ac46423/{entry['path']}?download=true",
            )
            with (
                tempfile.TemporaryDirectory() as root,
                patch.object(worker.socket, "socket") as socket,
                patch.object(worker.subprocess, "Popen") as spawn,
                patch.object(worker.HyTranslator, "request", return_value={"status": "ok"}),
            ):
                model = Path(root) / "모델 파일" / key / entry["path"]
                socket.return_value.__enter__.return_value.getsockname.return_value = ("127.0.0.1", 1)
                spawn.return_value.poll.return_value = None
                adapter = worker.HyTranslator(Path(root), model)
                adapter.close()
                args = spawn.call_args.args[0]
                self.assertEqual(args[args.index("--model") + 1], str(model))
                self.assertIn("--offline", args)
                self.assertNotIn(adapter.key, args)
                if sys.platform == "darwin":
                    self.assertNotIn("--port", args)
                    self.assertTrue(args[args.index("--host") + 1].endswith(".sock"))
                    self.assertFalse(Path(adapter.path).parent.exists())
                else:
                    self.assertEqual(args[args.index("--host") + 1], "127.0.0.1")
                self.assertIn("--jinja", args)

    def test_meeting_idioms_preserve_literal_weight_and_negation(self):
        def expand(phrase):
            return worker.meeting_source(phrase, [])[0]

        self.assertEqual(
            expand("We don't have a ton of items to get to."),
            "We don't have many agenda items to discuss.",
        )
        self.assertEqual(expand("I got a ton of questions."), "I got many questions.")
        for phrase in ["We have a ton of steel.", "It weighs 1 ton.", "A ton of emailsales."]:
            self.assertEqual(expand(phrase), phrase)

    def test_automatic_stream_language_is_opt_in(self):
        adapter = worker.QwenRecognizer.__new__(worker.QwenRecognizer)
        adapter.session = SimpleNamespace(init_streaming=lambda **kwargs: kwargs["language"])
        for enabled, expected in [("0", "English"), ("1", None), ("true", "English")]:
            with patch.dict(os.environ, {"CUETHREAD_BILINGUAL": enabled}):
                self.assertEqual(adapter.new_stream(), expected)

    def test_recover_only_a_missing_english_clause_between_intact_korean_words(self):
        adapter = worker.QwenRecognizer.__new__(worker.QwenRecognizer)
        adapter.np = SimpleNamespace(concatenate=lambda packets: packets)
        guard = worker.StreamGuard("", bilingual=True)
        guard.check_switch = True
        guard.samples = 60_000
        source = "준비가 되면 바로 시작하세요."
        alternate = "준비가 되면 open the file. 바로 시작하세요."
        result = SimpleNamespace(text=alternate, truncated=False)
        adapter.session = SimpleNamespace(transcribe=lambda *args, **kwargs: result)
        self.assertEqual(adapter.recover_switch(guard, source), alternate)
        with patch.object(adapter.session, "transcribe", side_effect=RuntimeError("decoder failed")):
            self.assertEqual(adapter.recover_switch(guard, source), source)
        result.truncated = True
        self.assertEqual(adapter.recover_switch(guard, source), source)
        result.truncated = False
        for invalid in [
            "준비가 되면 open the file.",
            "준비가 되면 open the file. 바로 끝내세요.",
            "준비가 되면 transcribe Korean. 바로 시작하세요.",
            "준비가 되면 open 5 files. 바로 시작하세요.",
            "준비가 되면 파일을 열고 바로 시작하세요.",
        ]:
            result.text = invalid
            self.assertEqual(adapter.recover_switch(guard, source), source)

    def test_switch_guard_respects_context_load_and_audio_limits(self):
        adapter = worker.QwenRecognizer.__new__(worker.QwenRecognizer)
        adapter.np, adapter.session = FakeNumpy, FakeStreamingSession()
        adapter.streams, adapter.prewarmed = {}, True
        adapter.later_chunk_samples = None
        with patch.dict(os.environ, {"CUETHREAD_BILINGUAL": "1"}):
            adapter.stream_start({"channel": 0})
            adapter.stream_start({"channel": 1, "context": "Editor"})
        guard = adapter.guards[0]
        self.assertTrue(guard.check_switch)
        self.assertFalse(adapter.guards[1].check_switch)
        for length in (0, 23_999, 96_001):
            guard.samples = length
            self.assertEqual(adapter.recover_switch(guard, "끝나기 전에."), "끝나기 전에.")
        guard.samples = 40_000
        for source in ("사용법을 알려주세요.", "끝나기 전에 3개.", "끝나기 전에 call me.", "끝나기 전에 다시 알려주세요."):
            self.assertEqual(adapter.recover_switch(guard, source), source)
        adapter.stream_append({"channel": 0, "pcm_s16le": base64.b64encode(bytes(16000)).decode(), "behind": True})
        self.assertFalse(guard.check_switch)

    def test_vote_roles_preserve_the_question_and_response(self):
        source, _ = worker.meeting_source("Can we get a mover and seconder for item 8?", [])
        self.assertIn("proposer of the motion and a seconder", source)
        self.assertTrue(source.endswith("for item 8?"))
        question = "Do we have a second?"
        context = ["I make a motion to defer."]
        self.assertEqual(worker.meeting_source(question, context)[0], "Is there a seconder?")
        self.assertEqual(
            worker.meeting_source(question + " Second. All in favour?", [])[0],
            "Is there a seconder? I will second the motion. All in favour?",
        )
        self.assertEqual(
            worker.meeting_source("Yes, motion carries.", [])[0], "Yes, the motion is approved."
        )
        for phrase in ["Do we have a second option?", "The motion carries energy.", "Second."]:
            self.assertEqual(worker.meeting_source(phrase, context)[0], phrase)
        self.assertEqual(worker.meeting_source(question, ["The board meeting ran late."])[0], question)

    def test_procedural_clarification_requires_the_correct_sense(self):
        question = "Are the council happy if we take these together?"
        self.assertIn("agree to consider", worker.meeting_source(question, [])[0])
        notice = "The meeting notice was circulated. We can take it as read."
        self.assertTrue(worker.meeting_source(notice, [])[0].endswith("notice already read."))
        context = ["Declarations of interests."]
        self.assertIn("이해관계", worker.meeting_source("Did anyone declare any interest?", context)[1])
        for phrase in ["We can take it as read.", "She paid no interest.", "Are council happy today?"]:
            self.assertEqual(worker.meeting_source(phrase, context)[0], phrase)

    def test_voting_terms_require_a_procedural_context(self):
        phrase = "There was only one no vote."
        self.assertEqual(worker.meeting_source(phrase, []), (phrase, ""))
        source, _ = worker.meeting_source(phrase, ["The motion carried."])
        self.assertIn("one vote against the motion", source)
        self.assertIn(
            "two votes against it", worker.meeting_source("The motion carried with two no votes.", [])[0]
        )
        for phrase in ["No vote took place.", "No voters showed up.", "The motion sensor is off."]:
            self.assertEqual(worker.meeting_source(phrase, ["The motion carried."])[0], phrase)
        speech = "Pass a motion to move into public. Excluded."
        self.assertIn("private meeting", worker.meeting_source(speech, [])[0])
        self.assertIn("stop the live broadcast", worker.meeting_source("Go off live.", [speech])[0])
        self.assertEqual(worker.meeting_source("Go off live.", [])[0], "Go off live.")

    @patch.dict(os.environ, {"CUETHREAD_BILINGUAL": "1"})
    def test_unexpected_script_replays_only_the_current_lane_once(self):
        adapter = worker.QwenRecognizer.__new__(worker.QwenRecognizer)
        adapter.np, adapter.session = FakeNumpy, FakeStreamingSession()
        adapter.streams, adapter.prewarmed = {}, True
        adapter.later_chunk_samples = None
        for channel in [0, 1]:
            adapter.stream_start({"channel": channel})
        guard = adapter.guards[0]
        self.assertFalse(guard.wrong_script("嗯。"))
        self.assertFalse(guard.wrong_script("오늘 大韓民國"))
        self.assertFalse(guard.wrong_script("Example 中文測試"))
        adapter.session.fixed_text = "你好世界"
        packet = {"pcm_s16le": base64.b64encode(bytes(16000)).decode()}
        adapter.stream_append(packet)
        self.assertEqual(adapter.streams[0].language, "Korean")
        self.assertIsNone(adapter.streams[1].language)
        self.assertEqual(adapter.streams[0].samples, 8000)
        adapter.stream_append(packet)
        self.assertEqual(len(adapter.session.states), 3)
        adapter.stream_discard({"channel": 1})
        self.assertFalse(adapter.guards)
        guard.samples = 48001
        self.assertFalse(guard.wrong_script("你好世界"))

    def test_prompt_echo_recovers_on_same_audio_once_and_is_lane_local(self):
        adapter = worker.QwenRecognizer.__new__(worker.QwenRecognizer)
        adapter.np, adapter.session = FakeNumpy, FakeStreamingSession()
        adapter.streams, adapter.prewarmed = {}, True
        adapter.later_chunk_samples = None
        for channel in [0, 1]:
            adapter.stream_start(
                {"channel": channel, "context": "Remote control, Battery", "protect_terms": True}
            )
        feed = adapter.session.feed_audio

        def prompted(pcm, state):
            result = feed(pcm, state)
            if state.context:
                state.text = "Remote control. Battery!"
            return result

        adapter.session.feed_audio = prompted
        packet = {"pcm_s16le": base64.b64encode(bytes(16000)).decode()}
        self.assertEqual(adapter.stream_append(packet)["text"], "samples 8000")
        self.assertEqual(adapter.stream_append(packet)["text"], "samples 16000")
        self.assertEqual(len(adapter.session.states), 3)
        self.assertEqual(set(adapter.guards), {1})
        adapter.stream_discard({"channel": 1})
        self.assertFalse(adapter.guards)
        guard = worker.StreamGuard("Blue Vale, Red Pine")
        self.assertFalse(guard.copied("Blue Vale will open tomorrow.", True))
        self.assertTrue(guard.copied("Blue Vale.", True))
        self.assertFalse(guard.copied("Blue Vale.", False))

    def test_isolated_hint_waits_for_verification_even_if_replay_is_blank(self):
        adapter = worker.QwenRecognizer.__new__(worker.QwenRecognizer)
        adapter.np, adapter.session = FakeNumpy, FakeStreamingSession()
        adapter.streams, adapter.prewarmed = {}, True
        adapter.later_chunk_samples = None
        adapter.stream_start({"context": "Remote control, Battery", "protect_terms": True})
        adapter.session.fixed_text = "Battery."
        packet = {"pcm_s16le": base64.b64encode(bytes(16000)).decode()}
        draft = adapter.stream_append(packet)

        def finish(state):
            state.text = "Battery." if state.context else ""
            state.stable_text = state.text
            return state

        adapter.session.finish_streaming = finish
        final = adapter.stream_append({"finish": True})
        self.assertEqual(len(adapter.session.states), 2)
        self.assertEqual(final["text"], "")
        self.assertEqual(draft["text"], "")
        self.assertEqual(draft["stable_text"], "")

    def test_asr_context_is_bounded_and_per_stream(self):
        adapter = worker.QwenRecognizer.__new__(worker.QwenRecognizer)
        adapter.np, adapter.session = FakeNumpy, FakeStreamingSession()
        adapter.streams, adapter.prewarmed = {}, False
        for bad in [None, [], "x" * 257, "한글", "mail@test", "x\ny", "<|im_end|>", "https://x"]:
            with self.assertRaises(ValueError):
                adapter.stream_start({"context": bad})
        self.assertEqual(adapter.session.states, [])
        adapter.stream_start({"context": "C++, HTTP/3"})
        adapter.stream_start({"channel": 1})
        self.assertEqual([s.context for s in adapter.session.states], ["", "C++, HTTP/3", ""])
        adapter.stream_start({})
        self.assertEqual(adapter.streams[0].context, "")
        portable = worker.PortableQwenRecognizer.__new__(worker.PortableQwenRecognizer)
        portable.streams = {}
        self.assertTrue(portable.stream_start({"context": "ignored"})["started"])
        self.assertEqual(portable.streams[0], (None, 0, "", 16_000))

    def test_native_streaming_reuses_session_separates_lanes_and_flushes_tail(self):
        adapter = worker.QwenRecognizer.__new__(worker.QwenRecognizer)
        adapter.np, adapter.session = FakeNumpy, FakeStreamingSession()
        adapter.streams, adapter.prewarmed = {}, False
        adapter.later_chunk_samples = None

        def call(op, channel=0, samples=None, finish=False):
            request = {"op": op, "channel": channel, "finish": finish}
            if samples is not None:
                pcm = b"".join(struct.pack("<h", sample) for sample in samples)
                request["pcm_s16le"] = base64.b64encode(pcm).decode("ascii")
            return worker.handle_request(adapter, "qwen", request)

        self.assertTrue(call("stream_start")["started"])
        self.assertTrue(call("stream_start", channel=1)["started"])
        self.assertEqual(len(adapter.session.states), 3)  # one warmup + two lanes
        self.assertEqual(call("stream_append", samples=[-32768] * 4000)["text"], "")
        self.assertEqual(call("stream_append", samples=[32767] * 4000)["text"], "samples 8000")
        partial = call("stream_append", channel=1, samples=[1] * 2000)
        self.assertFalse(partial["is_final"])
        final = call("stream_append", channel=1, samples=[], finish=True)
        self.assertEqual(
            final,
            {
                "text": "samples 2000",
                "stable_text": "samples 2000",
                "is_final": True,
                "decoded_chunks": 1,
                "pending_samples": 0,
            },
        )
        self.assertEqual(adapter.streams[0].samples, 8000)
        self.assertEqual(adapter.session.feeds[1][0][0], -1.0)
        self.assertEqual(adapter.session.feeds[2][0][0], 32767 / 32768.0)
        with self.assertRaises(ValueError):
            call("stream_append", channel=1, samples=[0])
        call("stream_start", channel=1)
        self.assertEqual(len(adapter.session.states), 4)  # warmup did not repeat
        self.assertEqual(call("stream_append", channel=1, samples=[], finish=True)["text"], "")
        with self.assertRaises(ValueError):
            call("stream_append", channel=0, samples=[0] * 16_001)
        self.assertTrue(call("stream_start", channel=1)["started"])
        call("stream_append", channel=1, samples=[100] * 8000)
        call("stream_discard", channel=1)
        call("stream_discard", channel=1)
        self.assertNotIn(1, adapter.streams)
        self.assertEqual(call("stream_append", channel=0, samples=[0] * 8000)["text"], "samples 16000")
        adapter.close()
        self.assertEqual(adapter.streams, {})

    def test_backlog_coalesces_late_decodes_without_dropping_audio(self):
        adapter = worker.QwenRecognizer.__new__(worker.QwenRecognizer)
        adapter.np, adapter.session = FakeNumpy, FakeStreamingSession()
        adapter.streams, adapter.prewarmed = {}, False
        adapter.later_chunk_samples = None
        adapter.session.fixed_text = "The first few words arrived"
        adapter.stream_start({"channel": 0})
        adapter.stream_start({"channel": 1})

        def append(channel, behind, count=8000, finish=False):
            return adapter.stream_append({
                "channel": channel,
                "finish": finish,
                "behind": behind,
                "pcm_s16le": base64.b64encode(bytes(2 * count)).decode(),
            })

        for _ in range(3):
            for lane in (0, 1):
                self.assertEqual(append(lane, lane == 0)["decoded_chunks"], 1)
        self.assertEqual(append(0, False)["pending_samples"], 8000)
        self.assertEqual(append(1, False)["pending_samples"], 0)
        result = append(0, False, 160, True)
        self.assertEqual(result["text"], "samples 32160")
        self.assertEqual(result["pending_samples"], 0)
        adapter.stream_start({"channel": 0})
        self.assertEqual(append(0, False)["decoded_chunks"], 1)

    def test_after_first_cadence_keeps_early_updates_and_finishes_buffered_audio(self):
        adapter = worker.QwenRecognizer.__new__(worker.QwenRecognizer)
        adapter.np, adapter.session = FakeNumpy, FakeStreamingSession()
        adapter.streams, adapter.prewarmed = {}, False
        adapter.later_chunk_samples = 12_000
        adapter.session.fixed_text = "These first few words arrive"
        adapter.stream_start({"channel": 0})
        adapter.stream_start({"channel": 1})

        def append(channel, count, finish=False):
            return adapter.stream_append(
                {
                    "channel": channel,
                    "finish": finish,
                    "pcm_s16le": base64.b64encode(b"\0\0" * count).decode(),
                }
            )

        for expected in (8000, 8000, 12_000):
            parsed = append(0, 8000)
            self.assertEqual(parsed["decoded_chunks"], 1)
            self.assertEqual(adapter.streams[0].chunk_size_samples, expected)
        waiting = append(0, 8000)
        self.assertEqual((waiting["decoded_chunks"], waiting["pending_samples"]), (0, 8000))
        ready = append(0, 8000)
        self.assertEqual((ready["decoded_chunks"], ready["pending_samples"]), (1, 4000))
        self.assertEqual(append(1, 8000)["decoded_chunks"], 1)
        final = append(0, 0, finish=True)
        self.assertEqual(
            (final["is_final"], final["decoded_chunks"], final["pending_samples"]), (True, 1, 0)
        )
        adapter.stream_start({"channel": 0})
        self.assertEqual(adapter.streams[0].chunk_size_samples, 8000)

    def test_hashes_atomic_publish_and_reject_bad_download(self):
        payload = b'{"quoted": "safe"}\n'
        with tempfile.TemporaryDirectory(prefix="cuethread-model-test-") as temporary:
            target = Path(temporary) / "artifact"
            with patch.object(installer.urllib.request, "build_opener", return_value=Opener(payload)):
                installer.download(
                    "https://huggingface.co/pinned",
                    target,
                    len(payload),
                    hashlib.sha256(payload).hexdigest(),
                )
                self.assertEqual(target.read_bytes(), payload)
                git_hash = hashlib.sha1(
                    b"blob " + str(len(payload)).encode() + b"\0" + payload
                ).hexdigest()
                target.unlink()
                installer.download(
                    "https://huggingface.co/pinned", target, len(payload), git_hash, "sha1"
                )
                self.assertEqual(target.read_bytes(), payload)
                with self.assertRaises(RuntimeError):
                    installer.download("https://huggingface.co/pinned", target, len(payload), "0" * 64)
                self.assertEqual(target.read_bytes(), payload)
                self.assertFalse(target.with_name("artifact.part").exists())
            marker = Path(temporary) / "active.json"
            installer.atomic_json(marker, {"complete": True})
            self.assertEqual(json.loads(marker.read_text()), {"complete": True})

    def test_external_network_is_rejected_without_opening_sockets(self):
        for event, args in [
            ("socket.connect", (None, ("203.0.113.8", 443))),
            ("socket.getaddrinfo", ("huggingface.co", 443)),
            ("socket.sendto", (None, ("203.0.113.8", 443))),
            ("socket.sendmsg", (None, ("2001:db8::1", 443))),
            ("socket.bind", (None, ("0.0.0.0", 0))),
            ("socket.gethostbyname", ("example.invalid",)),
            ("socket.gethostbyaddr", ("203.0.113.8",)),
            ("socket.getnameinfo", (("203.0.113.8", 443),)),
        ]:
            with self.assertRaises(PermissionError):
                worker.deny_external_connections(event, args)
            with self.assertRaises(PermissionError):
                speaker.deny_network(event, args)
        for family in (socket.AF_INET, socket.AF_INET6):
            with self.assertRaises(PermissionError):
                worker.deny_ip_sockets("socket.__new__", (None, family))
        worker.deny_external_connections("socket.connect", (None, ("127.0.0.1", 8999)))

    def test_procedural_language_uses_local_context_without_overriding_user_terms(self):
        for phrase in ["Can I get a mover, please?", "Any late items?", "I am happy to move house."]:
            self.assertEqual(worker.meeting_source(phrase, []), (phrase, ""))
        source = "No late items."
        context = ["Disclosure of members' interests."]
        self.assertIn("추가 안건", worker.meeting_source(source, context)[1])
        self.assertEqual(
            worker.meeting_source(source, context + ["New topic.", "An order."]), (source, "")
        )
        adapter = worker.HyTranslator.__new__(worker.HyTranslator)
        prompts = []

        def complete(prompt, timeout=20):
            prompts.append(prompt)
            return "추가 사항은 없습니다."

        adapter.complete = complete
        adapter.translate(
            {"text": source, "context": context, "terminology": [["late items", "추가 사항"]]}
        )
        self.assertNotIn("추가 안건", prompts[0])
        self.assertIn("추가 사항", prompts[0])
        self.assertTrue(prompts[0].endswith(source))

    def test_motion_expansion_preserves_constraints_and_dates(self):
        source = "Could I have a mover for the minutes to be accepted, but not before 18 February?"
        expanded, _ = worker.meeting_source(source, [])
        self.assertIn("formally propose", expanded)
        self.assertTrue(expanded.endswith("but not before 18 February?"))
        self.assertEqual(
            worker.meeting_source("The floor is yours to clean.", []),
            ("The floor is yours to clean.", ""),
        )

    def test_script_retry_uses_one_decode_and_keeps_explicit_terms(self):
        translator = object.__new__(worker.HyTranslator)
        request = {"text": "Use telemetry.", "script_review": True}
        with patch.object(translator, "complete", return_value="원격 측정") as call:
            translator.translate(request)
            call.assert_called_once()
            prompt = call.call_args.args[0]
            self.assertIn("telemetry = 원격 측정", prompt)
            self.assertIn("katakana", prompt)
        normal, _ = worker.hy_prompt({"text": "Enable telemetry."})
        self.assertNotIn("katakana", normal)
        request["terminology"] = [["telemetry", "텔레메트리"]]
        custom, _ = worker.hy_prompt(request)
        self.assertIn("telemetry = 텔레메트리", custom)
        self.assertNotIn("원격 측정", custom)

    def test_bilingual_prompt_targets_only_repeated_lead_ins(self):
        prior = "도착하면 read the notice."
        text = prior + " 안내문이 있어요."
        request = {"text": text, "context": [prior]}
        hint = "Translate each English clause"
        prompt, source = worker.hy_prompt(request)
        self.assertIn(hint, prompt)
        self.assertEqual(source, "[Source Text]\n" + text)
        for override in (
            {"context": []},
            {"context": ["Please read the notice."]},
            {"text": prior},
            {"text": "Please read the notice. Thanks.", "context": ["Please read the notice."]},
            {"terminology": [["notice", "공지"]]},
            {"review": True},
            {"script_review": True},
            {"fidelity": True},
        ):
            self.assertNotIn(hint, worker.hy_prompt(request | override)[0])

    def test_hy_prompt_keeps_transcript_and_explicit_terms_intact(self):
        request = {"text": "Motion carries.", "context": ["All in favor?"]}
        before = json.dumps(request)
        prompt, source = worker.hy_prompt(request)
        self.assertEqual(json.dumps(request), before)
        self.assertEqual(source, "[Source Text]\nthe motion is approved.")
        self.assertIn("All in favor?", prompt)
        prompt, source = worker.hy_prompt(dict(request, terminology=[["Motion", "동의안"]]))
        self.assertIn("Motion = 동의안", prompt)
        self.assertEqual(source, "[Source Text]\nMotion carries.")

    def test_invoice_hint_respects_user_terms_and_verbs(self):
        request = {"text": "Send the invoice.", "context": []}
        prompt, source = worker.hy_prompt(request)
        self.assertIn("invoice = 청구서", prompt)
        self.assertIn(request["text"], source)
        prompt, _ = worker.hy_prompt(dict(request, terminology=[["invoice", "송장"]]))
        self.assertIn("invoice = 송장", prompt)
        self.assertNotIn("청구서", prompt)
        prompt, _ = worker.hy_prompt(dict(request, text="We invoice monthly."))
        self.assertNotIn("청구서", prompt)

    def test_meeting_terms_require_context_and_preserve_explicit_glossaries(self):
        source = "The delivery team is planning a weekly push."
        prompt, _ = worker.hy_prompt({"text": source, "context": ["Our software deployment."]})
        self.assertIn("delivery team = 배포 팀", prompt)
        self.assertIn("weekly push = 주간 배포", prompt)
        prompt, _ = worker.hy_prompt({"text": source, "context": ["Grocery orders."]})
        self.assertNotIn("배포", prompt)
        prompt, _ = worker.hy_prompt({
            "text": source, "context": ["The repository."],
            "terminology": [["delivery team", "배송 팀"]],
        })
        self.assertIn("배송 팀", prompt)
        self.assertNotIn("배포", prompt)
        _, source = worker.hy_prompt({"text": "Do not leave it on our agenda."})
        self.assertIn("Do not keep it on our agenda.", source)
        _, source = worker.hy_prompt({"text": "Please leave the meeting."})
        self.assertIn("Please leave the meeting.", source)

    def test_physical_delivery_is_not_a_software_deployment(self):
        for background in ["We upgraded our warehouse software.", "The deployment went well."]:
            prompt, _ = worker.hy_prompt({
                "text": "The delivery team will drop off the boxes at noon.",
                "context": [background],
            })
            self.assertNotIn("delivery team =", prompt)

    def test_translation_content_stays_json_data(self):
        adapter = worker.HyTranslator.__new__(worker.HyTranslator)
        captured = []

        def request(method, path, body, timeout=20):
            captured.append(body)
            return {"choices": [{"finish_reason": "stop", "message": {"content": "조건 유지"}}]}

        adapter.request = request
        source = 'Do not run $(touch /tmp/example); say "no" unless 1.2% is negative.'
        self.assertEqual(adapter.translate({"text": source, "context": ["reference"]}), "조건 유지")
        prompt = captured[0]["messages"][0]["content"]
        self.assertTrue(prompt.endswith("[Source Text]\n" + source))
        self.assertFalse(captured[0]["stream"])

    def test_korean_register_preserves_words_questions_and_quoted_speech(self):
        source = '열차를 놓쳤다. 한도가 15였어. 그는 말했다, "조금 기다려." 지금 출발할 거예요. 변경도 가능하다. 정말?'
        expected = '열차를 놓쳤습니다. 한도가 15였습니다. 그는 말했습니다. "조금 기다려." 지금 출발할 겁니다. 변경도 가능합니다. 정말?'
        self.assertEqual(worker.formalize_narration(source), expected)
        self.assertEqual(worker.formalize_narration("파도가 높은 바다."), "파도가 높은 바다.")

    def test_korean_register_retry_accepts_only_the_copula_ending_edit(self):
        for suggested, expected in [
            ("매주 들르던 장소입니다.", "매주 들르던 장소입니다."),
            ("매일 들르던 장소입니다.", "매주 들르던 장소다."),
            (TimeoutError(), "매주 들르던 장소다."),
        ]:
            adapter = worker.HyTranslator.__new__(worker.HyTranslator)

            def complete(prompt, timeout=20, *, suggested=suggested):
                if timeout == 20:
                    return "매주 들르던 장소다."
                if isinstance(suggested, Exception):
                    raise suggested
                return suggested

            adapter.complete = complete
            self.assertEqual(adapter.translate({"text": "A place we stopped by every week."}), expected)

    @unittest.skipUnless(os.name == "posix", "POSIX process groups required")
    def test_parent_death_kills_worker_and_its_owned_grandchild(self):
        # A separate wrapper becomes the worker's parent, then exits abruptly.
        # The worker ignores TERM to exercise the watchdog's KILL fallback.
        code = (
            "import importlib.util,pathlib,signal,subprocess,sys,time,os\n"
            f"s=importlib.util.spec_from_file_location('w',{str(SUPPORT / 'model_worker.py')!r})\n"
            "w=importlib.util.module_from_spec(s); s.loader.exec_module(w)\n"
            "signal.signal(signal.SIGTERM,signal.SIG_IGN)\n"
            "w.watch_parent()\n"
            "c=subprocess.Popen([sys.executable,'-I','-c','import time; time.sleep(30)'])\n"
            "print(str(os.getpid())+' '+str(c.pid),flush=True)\n"
            "time.sleep(30)\n"
        )
        wrapper = (
            "import subprocess,sys,time\n"
            f"p=subprocess.Popen([sys.executable,'-I','-u','-c',{code!r}],stdout=subprocess.PIPE,text=True,start_new_session=True)\n"
            "print(p.stdout.readline().strip(),flush=True)\n"
            "time.sleep(30)\n"
        )
        parent = subprocess.Popen(
            [sys.executable, "-I", "-u", "-c", wrapper],
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
        )
        pids = []
        try:
            pids = [int(item) for item in parent.stdout.readline().split()]
            self.assertEqual(len(pids), 2)
            parent.kill()
            parent.wait(timeout=2)
            deadline = time.monotonic() + 4
            while time.monotonic() < deadline:
                try:
                    report = subprocess.run(
                        ["/bin/ps", "-o", "stat=", "-p", ",".join(map(str, pids))],
                        capture_output=True,
                        text=True,
                        check=False,
                    )
                except PermissionError:
                    self.skipTest("This sandbox does not allow ps to inspect child process states")
                if "Operation not permitted" in report.stderr:
                    self.skipTest("This sandbox does not expose child process states through ps")
                self.assertFalse(report.stderr.strip(), report.stderr)
                states = report.stdout.split()
                if not states or all(state.startswith("Z") for state in states):
                    break
                time.sleep(0.05)
            else:
                self.fail("Parent watchdog left a live model worker/descendant")
        finally:
            if parent.poll() is None:
                parent.kill()
                parent.wait(timeout=2)
            if pids:
                try:
                    os.killpg(pids[0], signal.SIGKILL)
                except ProcessLookupError:
                    pass
            parent.stdout.close()


if __name__ == "__main__":
    unittest.main()
