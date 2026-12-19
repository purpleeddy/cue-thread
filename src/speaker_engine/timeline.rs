use super::native::{Api, Diarizer, Extractor};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::CStr;

type Local = (i64, i64, i32);
type Turn = (i64, i64, u8);

struct Window {
    channel: usize,
    epoch: u64,
    offset: i64,
    start: i64,
    end: i64,
    right: i64,
}

impl Window {
    fn parse(request: &Value, sample_count: usize) -> Result<Self, ()> {
        let channel = request["channel"].as_u64().filter(|&i| i < 2).ok_or(())? as usize;
        let epoch = request["epoch"].as_u64().filter(|&e| e > 0).ok_or(())?;
        let offset = request["offset"].as_i64().ok_or(())?;
        let start = request["start"].as_i64().ok_or(())?;
        let end = request["end"].as_i64().ok_or(())?;
        let right = offset.checked_add((sample_count / 16) as i64).ok_or(())?;
        if offset < 0 || start < offset || end <= start || end > right || end - start > 2000 {
            return Err(());
        }
        Ok(Self {
            channel,
            epoch,
            offset,
            start,
            end,
            right,
        })
    }
}

pub(super) struct Timeline<'a> {
    detector: Diarizer<'a>,
    extractor: Extractor<'a>,
    tracks: [Track; 2],
}

#[derive(Default)]
struct Track {
    epoch: u64,
    previous: Vec<Turn>,
    centers: BTreeMap<u8, Vec<f64>>,
    next_id: u8,
}

impl<'a> Timeline<'a> {
    pub fn new(api: &'a Api, segment: &CStr, embedding: &CStr) -> Result<Self, ()> {
        Ok(Self {
            detector: Diarizer::new(api, segment, embedding)?,
            extractor: Extractor::new(api, embedding)?,
            tracks: Default::default(),
        })
    }

    pub fn process(&mut self, request: &Value, waveform: &[f32]) -> Result<Vec<Turn>, ()> {
        let Window {
            channel,
            epoch,
            offset,
            start,
            end,
            right,
        } = Window::parse(request, waveform.len())?;
        let track = &mut self.tracks[channel];
        if track.epoch != epoch {
            track.epoch = epoch;
            track.previous.clear();
        }
        if waveform.iter().all(|x| x.abs() <= 8. / 32768.) {
            track.previous.clear();
            return Ok(Vec::new());
        }
        let mut rows = Vec::new();
        for segment in self.detector.segments(waveform)? {
            if !segment.start.is_finite() || !segment.end.is_finite() {
                return Err(());
            }
            let ms = |t: f32| {
                offset
                    .saturating_add((t as f64 * 1000.).round_ties_even() as i64)
                    .clamp(offset, right)
            };
            let (a, b) = (ms(segment.start), ms(segment.end));
            if a < b {
                rows.push((a, b, segment.speaker));
            }
        }
        track.assign(&rows, start, end, |speaker| {
            let voice = solo(waveform, &rows, speaker, offset);
            if voice.len() < 16_000 {
                return Ok(None);
            }
            Ok(self
                .extractor
                .vector(&voice)?
                .and_then(|v| normalize(v.into_iter().map(f64::from).collect())))
        })
    }
}

// Use only unshared speech. Overlap can otherwise pull two centers together.
fn solo(waveform: &[f32], rows: &[Local], speaker: i32, offset: i64) -> Vec<f32> {
    let mut mask = vec![0u8; waveform.len()];
    for &(a, b, label) in rows {
        let bit = if label == speaker { 1 } else { 2 };
        for m in &mut mask[(a - offset) as usize * 16..(b - offset) as usize * 16] {
            *m |= bit;
        }
    }
    waveform
        .iter()
        .zip(mask)
        .filter_map(|(&x, m)| (m == 1).then_some(x))
        .take(64_000)
        .collect()
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn normalize(mut v: Vec<f64>) -> Option<Vec<f64>> {
    let length = dot(&v, &v).sqrt();
    if !length.is_finite() || length <= 1e-6 {
        return None;
    }
    for x in &mut v {
        *x /= length;
    }
    Some(v)
}

impl Track {
    fn assign(
        &mut self,
        rows: &[Local],
        start: i64,
        end: i64,
        mut vector_for: impl FnMut(i32) -> Result<Option<Vec<f64>>, ()>,
    ) -> Result<Vec<Turn>, ()> {
        // Preserve first-seen order on tied overlap scores.
        let mut scores = BTreeMap::new();
        for &(a, b, label) in rows {
            for &(c, d, old) in &self.previous {
                let shared = b.min(d) - a.max(c);
                if shared > 0 {
                    let rank = scores.len();
                    scores.entry((label, old)).or_insert((0, rank)).0 += shared;
                }
            }
        }
        let mut edges = scores.into_iter().collect::<Vec<_>>();
        edges.sort_by_key(|&(_, (time, rank))| (std::cmp::Reverse(time), rank));
        let mut mapping = BTreeMap::new();
        let mut used = BTreeSet::new();
        for ((local, old), (shared, _)) in edges {
            if shared >= 400 && !mapping.contains_key(&local) && used.insert(old) {
                mapping.insert(local, old);
            }
        }
        let locals: BTreeSet<_> = rows
            .iter()
            .filter(|&&(a, b, _)| a < end && b > start)
            .map(|row| row.2)
            .collect();
        for local in locals {
            let vector = vector_for(local)?;
            let id = if let Some(&known) = mapping.get(&local) {
                known
            } else {
                let mut ranked = Vec::new();
                if let Some(v) = &vector {
                    for (&id, center) in &self.centers {
                        if !used.contains(&id) {
                            ranked.push((dot(center, v), id));
                        }
                    }
                    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
                }
                let id = if let Some(&(score, id)) = ranked.first()
                    && score >= 0.53
                    && ranked.get(1).is_none_or(|second| score - second.0 >= 0.06)
                {
                    id
                } else if self.next_id < 64 {
                    self.next_id += 1;
                    self.next_id - 1
                } else {
                    continue;
                };
                used.insert(id);
                mapping.insert(local, id);
                id
            };
            if let Some(v) = vector {
                if let Some(center) = self.centers.get_mut(&id) {
                    if dot(center, &v) > 0.65 {
                        let mixed = center
                            .iter()
                            .zip(v)
                            .map(|(a, b)| a * 0.9 + b * 0.1)
                            .collect();
                        *center = normalize(mixed).ok_or(())?;
                    }
                } else {
                    self.centers.insert(id, v);
                }
            }
        }
        self.previous = rows
            .iter()
            .filter_map(|&(a, b, label)| Some((a, b, *mapping.get(&label)?)))
            .collect();
        Ok(self
            .previous
            .iter()
            .filter(|&&(a, b, _)| b > start && a < end)
            .map(|&(a, b, id)| (a.max(start), b.min(end), id))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_epoch_channel_and_bounded_window_before_inference() {
        use serde_json::json;
        let valid = json!({"channel":1,"epoch":1,"offset":1000,"start":2000,"end":4000});
        assert!(Window::parse(&valid, 48_000).is_ok());
        assert!(Window::parse(&valid, 47_999).is_err());
        for (name, value) in [
            ("channel", json!(true)),
            ("channel", json!(2)),
            ("epoch", json!(0)),
            ("offset", json!(i64::MAX)),
            ("offset", json!(-1)),
            ("start", json!(1999)),
            ("end", json!(2000)),
            ("start", json!(4001)),
        ] {
            let mut invalid = valid.clone();
            invalid[name] = value;
            assert!(Window::parse(&invalid, 48_000).is_err());
        }
    }

    #[test]
    fn shared_time_then_unambiguous_identity_keep_labels_stable() {
        let mut lane = Track::default();
        let known = |id| Ok(Some(if id == 0 { vec![1., 0.] } else { vec![0., 1.] }));
        assert_eq!(
            lane.assign(&[(0, 1500, 0), (900, 1800, 1)], 0, 1200, known)
                .unwrap(),
            [(0, 1200, 0), (900, 1200, 1)]
        );
        assert_eq!(
            lane.assign(&[(500, 1700, 7), (1200, 2300, 6)], 1200, 2000, |_| Ok(None))
                .unwrap(),
            [(1200, 1700, 0), (1200, 2000, 1)]
        );
        assert_eq!(
            lane.assign(&[(3000, 4000, 2)], 3000, 4000, known).unwrap(),
            [(3000, 4000, 1)]
        );
        assert_eq!(
            lane.assign(&[(5000, 6000, 0)], 5000, 6000, |_| Ok(normalize(vec![
                1., 1.
            ])))
            .unwrap(),
            [(5000, 6000, 2)]
        );
    }
    #[test]
    fn excludes_overlap_and_caps_solo_audio() {
        let clip = vec![1.; 16 * 6000];
        let rows = [(1000, 7000, 0), (1000, 3000, 1), (5000, 7000, 2)];
        assert_eq!(solo(&clip, &rows, 0, 1000).len(), 32000);
        assert!(solo(&clip, &rows, 1, 1000).is_empty());
        assert_eq!(solo(&clip, &rows[..1], 0, 1000).len(), 64000);
    }
    #[test]
    fn identities_are_bounded_and_never_shared_within_a_window() {
        let mut lane = Track::default();
        let rows: Vec<_> = (0..70).map(|id| (0, 1000, id)).collect();
        let turns = lane
            .assign(&rows, 0, 1000, |_| Ok(Some(vec![1., 0.])))
            .unwrap();
        assert_eq!(turns.len(), 64);
        assert_eq!(turns.iter().map(|t| t.2).collect::<BTreeSet<_>>().len(), 64);
    }
}
