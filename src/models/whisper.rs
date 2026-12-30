//! macOS can abort a Metal command buffer and terminate the Whisper child.
//! Keep only acknowledged PCM from open utterances, in memory, for one restart.
use super::{ASR_TIMEOUT_MESSAGE, Models, Worker, check_cancellation};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

pub(super) struct Replay {
    command: Command,
    lanes: [Option<Vec<u8>>; 2],
}

impl Models {
    pub(super) fn whisper_replay(&mut self) -> Option<&mut Replay> {
        self.qwen.as_mut()?.replay.as_deref_mut()
    }

    pub(crate) fn forget_stream_audio(&mut self, channel: u32) {
        if let Some(lane) = self
            .whisper_replay()
            .and_then(|r| r.lanes.get_mut(channel as usize))
        {
            *lane = None;
        }
    }
}

impl Worker {
    pub(super) fn with_whisper_replay(mut self, path: &Path, command: Command) -> Self {
        if path.join("model.bin").is_file() {
            self.replay = Some(Box::new(Replay {
                command,
                lanes: [None, None],
            }));
        }
        self
    }
}

impl Replay {
    pub(super) fn clear(&mut self) {
        self.lanes = [None, None];
    }

    pub(super) fn start(&mut self, channel: u32) {
        self.lanes[channel as usize] = Some(Vec::new());
    }

    pub(super) fn accept(&mut self, channel: u32, bytes: &[u8], finish: bool) {
        let lane = &mut self.lanes[channel as usize];
        if finish {
            *lane = None;
        } else if let Some(pcm) = lane {
            if pcm.len() + bytes.len() <= crate::recognizer::MAX_SAMPLES * 2 {
                pcm.extend_from_slice(bytes);
            } else {
                *lane = None;
            }
        }
    }

    pub(super) fn resume(
        mut self,
        models: &mut Models,
        mut request: Value,
        deadline: Instant,
    ) -> Result<Value, String> {
        let channel = request["channel"]
            .as_u64()
            .and_then(|n| self.lanes.get(n as usize));
        if !channel.is_some_and(Option::is_some) {
            return Err(super::RpcError::Closed.into());
        }
        let cancel = models.cancellation.as_ref();
        let deadline = deadline.min(Instant::now() + Duration::from_secs(8));
        let remaining = || {
            check_cancellation(cancel)?;
            deadline
                .checked_duration_since(Instant::now())
                .ok_or(ASR_TIMEOUT_MESSAGE)
                .map_err(String::from)
        };
        // Use the original executable, checkpoint and language settings. A
        // replacement has no replay state, so another exit cannot loop.
        let mut worker = Worker::spawn_with_timeout(&mut self.command, cancel, remaining()?)?;
        for (channel, lane) in self.lanes.into_iter().enumerate() {
            let Some(bytes) = lane else { continue };
            let mut prefix = json!({
                "op":"stream_resume", "channel":channel, "pcm_s16le":STANDARD.encode(bytes),
            });
            let reply = worker.send(&mut models.next_request, &mut prefix, remaining()?, cancel)?;
            if reply["resumed"] != true {
                return Err("음성 인식 준비를 확인하지 못했습니다.".into());
            }
        }
        let reply = worker.send(&mut models.next_request, &mut request, remaining()?, cancel)?;
        check_cancellation(cancel)?;
        models.qwen = Some(worker);
        Ok(reply)
    }
}
