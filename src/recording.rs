//! Local Ogg Opus with one uncoupled stream per enabled input.
//! Sample positions are on the session's 16 kHz clock. Only Ogg granules use 48 kHz.
use crate::storage::{private_dir, private_file_options};
use ogg::{PacketReader, PacketWriter, reading::OggReadError, writing::PacketWriteEndInfo::*};
use opus::{Application, Bitrate, MSDecoder, MSEncoder};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{self, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
};

const FILE: &str = "recording.opus";
const INDEX: &str = "timeline.json";
const RATE: u32 = 16_000;
const FRAME: usize = 320;
const PAGE: u64 = 25 * FRAME as u64;
const SERIAL: u32 = 0x43555448;

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid recording timeline")
}

#[derive(Serialize, Deserialize)]
struct Timeline {
    mask: u8,
    pre_skip: u64,
    duration_ms: u64,
    samples: u64,
    complete: bool,
    audio_bytes: u64,
    // Each page starts at page_number * PAGE samples before decoder delay removal.
    offsets: Vec<u64>,
}

impl Timeline {
    fn save(&self, dir: &Path) -> io::Result<()> {
        let tmp = dir.join("timeline.tmp");
        // A failed finalize can leave the previous temporary file behind.
        match fs::remove_file(&tmp) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let mut file = private_file_options()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        serde_json::to_writer(&mut file, self)?;
        file.sync_all()?;
        fs::rename(tmp, dir.join(INDEX))
    }

    fn load(dir: &Path) -> io::Result<Self> {
        let mut index: Self = serde_json::from_slice(&fs::read(dir.join(INDEX))?)?;
        if !(1..=3).contains(&index.mask) || index.pre_skip >= FRAME as u64 {
            return Err(invalid());
        }
        if !index.complete {
            // A crash may leave a partial last page. Keep only CRC-verified whole pages.
            let mut reader = PacketReader::new(BufReader::new(File::open(dir.join(FILE))?));
            for header in [b"OpusHead", b"OpusTags"] {
                if !reader
                    .read_packet_expected()
                    .map_err(io::Error::other)?
                    .data
                    .starts_with(header)
                {
                    return Err(invalid());
                }
            }
            index.audio_bytes = reader.get_mut().stream_position()?;
            index.offsets.clear();
            index.samples = 0;
            loop {
                match reader.read_packet() {
                    Ok(Some(packet)) if packet.last_in_page() => {
                        index.offsets.push(index.audio_bytes);
                        index.audio_bytes = reader.get_mut().stream_position()?;
                        index.samples = (packet.absgp_page() / 3).saturating_sub(index.pre_skip);
                        if packet.last_in_stream() {
                            break;
                        }
                    }
                    Ok(Some(_)) => (),
                    Err(OggReadError::ReadError(e)) if e.kind() != io::ErrorKind::UnexpectedEof => {
                        return Err(e);
                    }
                    _ => break,
                }
            }
            index.duration_ms = index.samples.div_ceil(16);
        }
        if index.samples == 0
            || index.samples > index.offsets.len() as u64 * PAGE
            || index.duration_ms != index.samples.div_ceil(16)
            || index.audio_bytes > dir.join(FILE).metadata()?.len()
        {
            return Err(invalid());
        }
        Ok(index)
    }
}

pub(crate) fn info(dir: &Path) -> io::Result<(u8, u64)> {
    let index = Timeline::load(dir)?;
    Ok((index.mask, index.duration_ms))
}

pub(crate) fn repair(dir: &Path) -> io::Result<()> {
    let mut index = Timeline::load(dir)?;
    if !index.complete {
        let file = File::options().write(true).open(dir.join(FILE))?;
        file.set_len(index.audio_bytes)?;
        file.sync_all()?;
        index.complete = true;
        index.save(dir)?;
    }
    Ok(())
}

pub(crate) struct Writer {
    dir: PathBuf,
    index: Timeline,
    out: PacketWriter<'static, File>,
    encoder: MSEncoder,
    pending: VecDeque<[i16; 2]>,
    written: u64,
    ends: [u64; 2],
}

impl Writer {
    pub(crate) fn new(dir: &Path, mask: u8) -> io::Result<Self> {
        if !(1..=3).contains(&mask) {
            return Err(invalid());
        }
        let n = mask.count_ones() as u8;
        let mut encoder = MSEncoder::new(RATE, n, 0, &[0, 1][..n as usize], Application::Voip)
            .map_err(io::Error::other)?;
        encoder
            .set_bitrate(Bitrate::Bits(16_000 * i32::from(n)))
            .map_err(io::Error::other)?;
        encoder.set_vbr(true).map_err(io::Error::other)?;
        let delay = encoder.get_lookahead().map_err(io::Error::other)? as u16;
        private_dir().recursive(true).create(dir)?;
        let file = private_file_options()
            .write(true)
            .create_new(true)
            .open(dir.join(FILE))?;
        let mut out = PacketWriter::new(file);
        let mut head = b"OpusHead\x01".to_vec();
        head.push(n);
        head.extend((delay * 3).to_le_bytes());
        head.extend(RATE.to_le_bytes());
        head.extend([0, 0]); // output gain
        if n == 1 {
            head.push(0);
        } else {
            head.extend([255, 2, 0, 0, 1]);
        }
        out.write_packet(head, SERIAL, EndPage, 0)?;
        out.write_packet(
            b"OpusTags\x09\0\0\0CueThread\0\0\0\0".to_vec(),
            SERIAL,
            EndPage,
            0,
        )?;
        let index = Timeline {
            mask,
            pre_skip: delay.into(),
            duration_ms: 0,
            samples: 0,
            complete: false,
            audio_bytes: 0,
            offsets: vec![],
        };
        index.save(dir)?;
        Ok(Self {
            dir: dir.into(),
            index,
            out,
            encoder,
            pending: VecDeque::new(),
            written: 0,
            ends: [0; 2],
        })
    }

    pub(crate) fn push(&mut self, source: usize, start_ms: u64, pcm: &[i16]) -> io::Result<()> {
        if source > 1 || self.index.mask & (1 << source) == 0 || pcm.is_empty() {
            return Ok(());
        }
        // Work in small blocks, including when one input is absent for a long time.
        let start = start_ms.checked_mul(16).ok_or_else(invalid)?;
        for (i, samples) in pcm.chunks(FRAME).enumerate() {
            let at = start + (i * FRAME) as u64;
            let end = at.checked_add(samples.len() as u64).ok_or_else(invalid)?;
            if end <= self.written {
                continue;
            }
            // Stream long gaps instead of allocating the entire silent interval.
            while self.written + FRAME as u64 <= at.saturating_sub(RATE as u64) {
                self.encode(None)?;
            }
            let skip = self.written.saturating_sub(at) as usize;
            let offset = at.saturating_sub(self.written) as usize;
            let size = (end - self.written) as usize;
            if self.pending.len() < size {
                self.pending.resize(size, [0; 2]);
            }
            for (frame, &sample) in self.pending.iter_mut().skip(offset).zip(&samples[skip..]) {
                frame[source] = sample;
            }
            self.ends[source] = self.ends[source].max(end);
            self.index.samples = self.index.samples.max(end);
            // Allow up to one second of input skew, then fill missing samples with silence.
            let ready = if self.index.mask == 3 {
                self.ends[0]
                    .min(self.ends[1])
                    .max(self.index.samples.saturating_sub(RATE as u64))
            } else {
                self.index.samples
            };
            while self.written + FRAME as u64 <= ready {
                self.encode(None)?;
            }
        }
        Ok(())
    }

    fn encode(&mut self, last: Option<u64>) -> io::Result<()> {
        let mut input = [0i16; FRAME * 2];
        let mut used = 0;
        for _ in 0..FRAME {
            let frame = self.pending.pop_front().unwrap_or_default();
            for (i, sample) in frame.into_iter().enumerate() {
                if self.index.mask & (1 << i) != 0 {
                    input[used] = sample;
                    used += 1;
                }
            }
        }
        let packet = self
            .encoder
            .encode_vec(&input[..used], 1024)
            .map_err(io::Error::other)?;
        if self.written.is_multiple_of(PAGE) {
            self.index.offsets.push(self.out.get_current_offs()?);
        }
        self.written += FRAME as u64;
        let end = if last.is_some() {
            EndStream
        } else if self.written.is_multiple_of(PAGE) {
            EndPage
        } else {
            NormalPacket
        };
        self.out
            .write_packet(packet, SERIAL, end, last.unwrap_or(self.written) * 3)
    }

    pub(crate) fn finish(mut self) -> io::Result<()> {
        let total = self.index.samples + self.index.pre_skip;
        while self.written + (FRAME as u64) < total {
            self.encode(None)?;
        }
        self.encode(Some(total))?;
        self.index.audio_bytes = self.out.get_current_offs()?;
        self.out.into_inner().sync_all()?;
        self.index.duration_ms = self.index.samples.div_ceil(16);
        self.index.complete = true;
        self.index.save(&self.dir)
    }
}

pub(crate) struct Reader {
    index: Timeline,
    packets: PacketReader<BufReader<File>>,
    decoder: MSDecoder,
    next: u64,
    frame: [i16; FRAME * 2],
}

impl Reader {
    fn seek_page(start_with_delay: u64) -> u64 {
        // Give the Opus decoder 160 ms to settle before playback. With only
        // 80 ms, speech near a page boundary can briefly change in level.
        start_with_delay.saturating_sub(160 * 16) / PAGE
    }

    pub(crate) fn open(dir: &Path) -> io::Result<Self> {
        let index = Timeline::load(dir)?;
        let n = index.mask.count_ones() as u8;
        let decoder =
            MSDecoder::new(RATE, n, 0, &[0, 1][..n as usize]).map_err(io::Error::other)?;
        let packets = PacketReader::new(BufReader::new(File::open(dir.join(FILE))?));
        Ok(Self {
            index,
            packets,
            decoder,
            next: 0,
            frame: [0; FRAME * 2],
        })
    }

    pub(crate) fn read(&mut self, start_ms: u64, end_ms: u64, mask: u8) -> io::Result<Vec<i16>> {
        let mut start = start_ms.saturating_mul(16);
        let end = end_ms.saturating_mul(16).min(self.index.samples);
        if start >= end {
            return Ok(Vec::new());
        }
        let requested = end_ms.min(self.index.duration_ms) * 16 - start;
        let mut out = Vec::new();
        start += self.index.pre_skip;
        let end = end + self.index.pre_skip;
        if self.next == 0
            || start < self.next.saturating_sub(FRAME as u64)
            || start > self.next + PAGE
        {
            let page = Self::seek_page(start);
            let offset = *self.index.offsets.get(page as usize).ok_or_else(invalid)?;
            self.packets.seek_bytes(SeekFrom::Start(offset))?;
            self.decoder.reset_state().map_err(io::Error::other)?;
            self.next = page * PAGE;
        }
        let n = self.index.mask.count_ones() as usize;
        let selected = mask & self.index.mask;
        while start < end {
            while self.next <= start {
                let packet = self
                    .packets
                    .read_packet_expected()
                    .map_err(io::Error::other)?;
                if self
                    .decoder
                    .decode(&packet.data, &mut self.frame[..FRAME * n], false)
                    .map_err(io::Error::other)?
                    != FRAME
                {
                    return Err(invalid());
                }
                self.next += FRAME as u64;
            }
            let offset = (start + FRAME as u64 - self.next) as usize;
            let count = (end.min(self.next) - start) as usize;
            for pair in self.frame[offset * n..(offset + count) * n].chunks_exact(n) {
                out.push(match selected {
                    0 => 0,
                    3 => ((i32::from(pair[0]) + i32::from(pair[1])) / 2) as i16,
                    2 => pair[n - 1],
                    _ => pair[0],
                });
            }
            start += count as u64;
        }
        // Recovery can leave a fractional millisecond after Opus delay removal.
        out.resize(requested as usize, 0);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft() -> PathBuf {
        std::env::temp_dir().join(format!(
            "ct-recording-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ))
    }

    fn tone(ms: usize) -> Vec<i16> {
        (0..ms * 16)
            .map(|i| (8000.0 * (i as f32 * 0.17).sin()) as i16)
            .collect()
    }

    fn peak(pcm: &[i16]) -> u16 {
        pcm.iter().map(|x| x.unsigned_abs()).max().unwrap()
    }

    #[test]
    fn seek_page_keeps_eight_frames_of_preroll_when_available() {
        assert_eq!(Reader::seek_page(0), 0);
        let boundary = 3 * PAGE + 8 * FRAME as u64;
        assert_eq!(Reader::seek_page(boundary - 1), 2);
        assert_eq!(Reader::seek_page(boundary), 3);
    }

    #[test]
    fn seek_near_second_page_matches_linear_decode() -> io::Result<()> {
        let dir = draft();
        let mut writer = Writer::new(&dir, 1)?;
        writer.push(0, 0, &tone(1200))?;
        writer.finish()?;
        let mut reader = Reader::open(&dir)?;
        let linear = reader.read(0, 1200, 1)?;
        // The old 80 ms preroll would reset on page two at this timestamp.
        let start = (PAGE + 80 * 16 - reader.index.pre_skip).div_ceil(16);
        let sought = reader.read(start, start + 200, 1)?;
        let offset = start as usize * 16;
        assert_eq!(sought, linear[offset..offset + 200 * 16]);
        fs::remove_dir_all(dir)
    }

    #[test]
    fn separate_sources_with_silence_seek_and_trim() -> io::Result<()> {
        let dir = draft();
        let mut w = Writer::new(&dir, 3)?;
        w.push(0, 0, &tone(600))?;
        w.push(1, 1400, &tone(633))?;
        w.finish()?;
        assert_eq!(info(&dir)?, (3, 2033));
        let mut r = Reader::open(&dir)?;
        assert!(peak(&r.read(1550, 1700, 2)?) > 3000);
        assert!(peak(&r.read(1550, 1700, 1)?) < 100);
        assert!(peak(&r.read(50, 500, 1)?) > 3000);
        assert!(peak(&r.read(50, 500, 2)?) < 100);
        assert!(peak(&r.read(900, 1200, 3)?) < 100);
        let whole = r.read(0, 3000, 3)?;
        assert_eq!(whole.len(), 2033 * 16);
        let mut chunked = vec![];
        for i in (0..2033).step_by(47) {
            chunked.extend(r.read(i, i + 47, 3)?);
        }
        assert_eq!(chunked, whole);
        fs::remove_dir_all(dir)
    }

    #[test]
    fn missing_source_and_stale_timeline_symlink() -> io::Result<()> {
        let dir = draft();
        let mut w = Writer::new(&dir, 3)?;
        let sentinel = dir.join("sentinel");
        fs::write(&sentinel, b"untouched")?;
        std::os::unix::fs::symlink(&sentinel, dir.join("timeline.tmp"))?;
        w.push(0, 0, &tone(2370))?;
        w.finish()?;
        assert_eq!(fs::read(sentinel)?, b"untouched");
        let mut reader = Reader::open(&dir)?;
        assert!(peak(&reader.read(0, 2370, 2)?) < 100);
        assert!(peak(&reader.read(2100, 2370, 1)?) > 3000);
        fs::remove_dir_all(dir)
    }

    #[test]
    fn recover_only_whole_pages_after_interruption() -> io::Result<()> {
        let dir = draft();
        let mut w = Writer::new(&dir, 2)?;
        w.push(1, 0, &tone(1600))?;
        drop(w);
        let file = File::options().write(true).open(dir.join(FILE))?;
        file.set_len(file.metadata()?.len() - 7)?;
        let (mask, ms) = info(&dir)?;
        assert_eq!(mask, 2);
        assert!((980..1000).contains(&ms));
        let partial = file.metadata()?.len();
        repair(&dir)?;
        assert!(file.metadata()?.len() < partial);
        let mut reader = Reader::open(&dir)?;
        assert!(reader.index.complete);
        let tail = reader.read(800, ms, 2)?;
        assert_eq!(tail.len() as u64, (ms - 800) * 16);
        assert!(peak(&tail) > 3000);
        assert_eq!(peak(&reader.read(0, ms, 1)?), 0);
        fs::remove_dir_all(dir)
    }
}
