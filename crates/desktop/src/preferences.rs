//! Only theme and window geometry are stored here. Session data stays in the
//! application's separately managed private data directory.
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
};

pub(crate) type Frame = [i32; 4];

pub(crate) struct Preferences(pub Option<PathBuf>);

impl Preferences {
    pub fn current() -> Self {
        let key = if cfg!(windows) {
            "APPDATA"
        } else {
            "XDG_CONFIG_HOME"
        };
        let path = env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".config")))
            .filter(|p| p.is_absolute())
            .map(|p| p.join("CueThread"));
        Self(path)
    }

    pub fn theme(&self) -> String {
        self.0
            .as_ref()
            .and_then(|path| fs::read_to_string(path.join("theme")).ok())
            .unwrap_or_default()
    }

    pub fn saved(&self) -> Option<Frame> {
        let bytes = fs::read(self.0.as_ref()?.join("window.json")).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    pub fn save(&self, file: &str, contents: &str) -> io::Result<()> {
        let Some(path) = &self.0 else { return Ok(()) };
        let mut folder = fs::DirBuilder::new();
        let mut options = fs::OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
            folder.mode(0o700);
            options.mode(0o600);
        }
        folder.recursive(true).create(path)?;
        options
            .write(true)
            .create(true)
            .truncate(true)
            .open(path.join(file))?
            .write_all(contents.as_bytes())
    }
}

pub(crate) fn frame(areas: &[Frame], saved: Option<Frame>, scale: f64) -> Frame {
    let [sx, sy, w, h] = saved.unwrap_or([
        0,
        0,
        (720. * scale).round() as i32,
        (840. * scale).round() as i32,
    ]);
    let attached = areas.iter().find(|&&[x, y, width, height]| {
        saved.is_some()
            && (x..x.saturating_add(width)).contains(&sx)
            && (y..y.saturating_add(height)).contains(&sy)
    });
    let [left, top, width, height] = attached
        .or(areas.first())
        .copied()
        .unwrap_or([0, 0, 720, 840]);
    let width = width.max(0);
    let height = height.max(0);
    let w = w.min(width).max((520. * scale).round() as i32);
    let h = h.min(height).max((560. * scale).round() as i32);
    let position = |value: i32, origin: i32, spare: i32| {
        if attached.is_some() {
            value.clamp(origin, origin.saturating_add(spare.max(0)))
        } else {
            origin.saturating_add(spare.max(0) / 2)
        }
    };
    [
        position(sx, left, width - w),
        position(sy, top, height - h),
        w,
        h,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_respects_monitor_work_area_scale_and_removed_screens() {
        let primary = [0, 0, 1440, 900];
        let secondary = [-1200, 0, 1200, 900];
        let saved = [-1100, 80, 680, 740];
        assert_eq!(frame(&[primary], None, 1.), [360, 30, 720, 840]);
        assert_eq!(frame(&[[0, 24, 1280, 680]], None, 1.), [280, 24, 720, 680]);
        assert_eq!(frame(&[primary], None, 1.5), [180, 0, 1080, 900]);
        assert_eq!(frame(&[primary, secondary], Some(saved), 1.), saved);
        assert_eq!(frame(&[primary], Some(saved), 1.), [380, 80, 680, 740]);
        assert_eq!(
            frame(&[primary], Some([1400, 850, 80, 90]), 1.),
            [920, 340, 520, 560]
        );
    }

    #[test]
    fn timestamp_is_local_and_rejects_out_of_range_dates() {
        let stamp = crate::session_timestamp(1_700_000_000_987).unwrap();
        assert_eq!(stamp.len(), 19);
        assert_eq!(&stamp[4..5], "-");
        assert_eq!(&stamp[10..11], "_");
        assert_eq!(&stamp[13..14], "-");
        assert_eq!(&stamp[16..19], "-20");
        assert!(crate::session_timestamp(u64::MAX).is_none());
    }
}
