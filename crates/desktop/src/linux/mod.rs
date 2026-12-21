mod audio;
mod shortcut;
mod window;

pub(crate) use audio::record;
pub(crate) use shortcut::shortcut;
pub(crate) use window::run;

use gtk::gio::{self, prelude::FileExt};
use std::{
    path::Path,
    process::{Command, Stdio},
    thread,
};

fn launch(command: &str, args: &[&str]) -> bool {
    let Ok(mut child) = Command::new(command)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Ok(Some(status)) = child.try_wait() {
        return status.success();
    }
    thread::spawn(move || {
        let _ = child.wait();
    });
    true
}

pub(crate) fn settings(_: bool) -> bool {
    open_mixer(launch)
}

fn open_mixer(mut launch: impl FnMut(&str, &[&str]) -> bool) -> bool {
    launch("pavucontrol", &[])
        || launch("gnome-control-center", &["sound"])
        || launch("systemsettings", &["kcm_pulseaudio"])
}

pub fn trash_record(path: &Path) -> bool {
    path.is_absolute()
        && gio::File::for_path(path)
            .trash(gio::Cancellable::NONE)
            .is_ok()
}

pub fn reveal_record(path: &Path) {
    if path.is_absolute() && path.is_dir() {
        let _ = Command::new("xdg-open").arg(path).status();
    }
}

#[test]
fn mixers_retry_failures_and_stop_after_the_first_success() {
    let mut attempts = Vec::new();
    assert!(open_mixer(|program, args| {
        attempts.push(
            std::iter::once(program)
                .chain(args.iter().copied())
                .collect::<Vec<_>>()
                .join(" "),
        );
        program == "gnome-control-center"
    }));
    assert_eq!(attempts, ["pavucontrol", "gnome-control-center sound"]);
    assert!(!open_mixer(|_, _| false));
    assert!(open_mixer(
        |program, args| program == "systemsettings" && args == ["kcm_pulseaudio"]
    ));
}
