//! Display-only hints for tools without a connection adapter. Only fixed IDs
//! leave this module. Never run a candidate or inspect a user's CLI settings.
use std::{
    env,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

pub(crate) fn other_installs() -> Vec<&'static str> {
    let home = env::var_os("HOME").map(PathBuf::from);
    detect(Path::new("/"), home.as_deref())
}

fn executable(path: &Path) -> Option<PathBuf> {
    let metadata = path.metadata().ok()?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return None;
    }
    path.canonicalize().ok()
}

fn command_at(dir: &Path, name: &str) -> bool {
    let Some(target) = executable(&dir.join(name)) else {
        return false;
    };
    // A symlink can keep the expected command name while opening a desktop
    // app. Check the resolved path before accepting aliases or package links.
    for bundle in target.ancestors().filter(|path| {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
    }) {
        if matches!(name, "grok" | "grok-cli" | "cursor-agent" | "agent")
            || target.starts_with(bundle.join("Contents/MacOS"))
            || target.starts_with(bundle.join("Contents/Resources/app/bin"))
        {
            return false;
        }
    }
    // Generic "agent" and IDE launchers alone don't identify a coding CLI.
    match name {
        "agent" => return target.ends_with("cursor-agent"),
        _ if target.ends_with(name) => return true,
        _ => {}
    }
    // npm and Homebrew can link a command to a differently named JS entry
    // point. Match the package, so a link to an unrelated tool doesn't count.
    let package = match name {
        "copilot" => "node_modules/@github/copilot",
        "opencode" => "node_modules/opencode-ai",
        "amp" => "node_modules/@sourcegraph/amp",
        "qwen" => "node_modules/@qwen-code/qwen-code",
        _ => return false,
    };
    target.ancestors().any(|path| path.ends_with(package))
}

fn detect(root: &Path, home: Option<&Path>) -> Vec<&'static str> {
    if !root.is_absolute() {
        return Vec::new();
    }
    let mut bins = vec![root.join("opt/homebrew/bin"), root.join("usr/local/bin")];
    if let Some(home) = home.filter(|path| path.is_absolute()) {
        bins.extend(
            [
                ".local/bin",
                "bin",
                ".bun/bin",
                ".cargo/bin",
                ".npm-global/bin",
                "Library/pnpm",
                ".opencode/bin",
                ".lmstudio/bin",
                ".amp/bin",
                ".kiro/bin",
                ".grok/bin",
            ]
            .map(|dir| home.join(dir)),
        );
    }
    let has = |name| bins.iter().any(|bin| command_at(bin, name));
    let mut ids = Vec::new();
    if has("cursor-agent") || has("agent") {
        ids.push("cursor");
    }
    if has("grok") || has("grok-cli") {
        ids.push("grok");
    }
    for (id, command) in [
        ("copilot", "copilot"),
        ("opencode", "opencode"),
        ("amp", "amp"),
        ("aider", "aider"),
        ("goose", "goose"),
        ("kiro", "kiro-cli"),
        ("qwen", "qwen"),
        ("kimi", "kimi"),
        ("vibe", "vibe"),
        ("droid", "droid"),
        ("ollama", "ollama"),
        ("lmstudio", "lms"),
    ] {
        if has(command) {
            ids.push(id);
        }
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::symlink,
        sync::atomic::{AtomicUsize, Ordering},
    };

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let root = env::temp_dir().join(format!(
                "cue-installed-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            Self(root)
        }

        fn file(&self, path: &str, mode: u32) {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, []).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        }

        fn link(&self, target: &str, path: &str) {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            symlink(self.0.join(target), path).unwrap();
        }

        fn ids(&self) -> Vec<&'static str> {
            detect(&self.0, Some(&self.0.join("home")))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn ignores_missing_non_executable_broken_and_unrelated_tools() {
        let f = Fixture::new();
        assert!(f.ids().is_empty());
        f.file("home/.local/bin/agy", 0o600);
        f.file("home/.local/bin/agent", 0o700);
        f.file("home/.local/bin/cursor", 0o700);
        f.file("home/.local/bin/gh", 0o700);
        f.file("home/.local/bin/antigravity", 0o700);
        f.file("home/.local/bin/ollama/subfile", 0o700);
        f.file("home/other/bin/grok", 0o700);
        f.link("missing", "usr/local/bin/copilot");
        f.link("home/.local/bin/gh", "usr/local/bin/grok");
        f.link("home/.local/bin/agent", "usr/local/bin/cursor-agent");
        f.link("home/.local/bin/agent", "usr/local/bin/qwen");
        assert!(f.ids().is_empty());
        assert!(detect(Path::new("."), Some(&f.0)).is_empty());
        assert!(detect(&f.0, Some(Path::new("."))).is_empty());
    }

    #[test]
    fn resolves_aliases_and_package_links_once_in_stable_order() {
        let f = Fixture::new();
        let cursor = "home/.local/share/cursor-agent/versions/1/cursor-agent";
        let copilot =
            "opt/homebrew/Cellar/copilot/1/libexec/lib/node_modules/@github/copilot/index.js";
        f.file(cursor, 0o700);
        f.file(copilot, 0o755);
        f.link(cursor, "home/.local/bin/agent");
        f.link(copilot, "opt/homebrew/bin/copilot");
        f.file("home/.local/bin/agy", 0o700);
        f.file("home/.opencode/bin/opencode", 0o700);
        f.file("home/.lmstudio/bin/lms", 0o700);
        let expected = ["cursor", "copilot", "opencode", "lmstudio"];
        assert_eq!(f.ids(), expected);
        f.link(cursor, "home/.local/bin/cursor-agent");
        f.file("usr/local/bin/agy", 0o755);
        f.file("usr/local/bin/copilot", 0o755);
        // An old standalone Gemini command is not a supported discovery hint.
        f.file("home/.local/bin/gemini", 0o755);
        assert_eq!(f.ids(), expected);
    }

    #[test]
    fn skips_desktop_apps_and_links_to_same_named_launchers() {
        let f = Fixture::new();
        f.file("home/Applications/Cursor.app/Contents/MacOS/Cursor", 0o755);
        let bot = "Applications/Grok Bot.app/Contents/MacOS/Grok Bot";
        f.file(bot, 0o755);
        f.link(bot, "usr/local/bin/grok");
        assert!(f.ids().is_empty());
        assert!(detect(&f.0, None).is_empty());
        for (name, launcher) in [
            ("grok", "Applications/Grok Bot.app/Contents/MacOS/grok"),
            (
                "cursor-agent",
                "home/Applications/Cursor.app/Contents/Resources/app/bin/cursor-agent",
            ),
            ("agy", "Applications/Antigravity.app/Contents/Resources/agy"),
            ("goose", "Applications/Goose.APP/Contents/MacOS/goose"),
        ] {
            f.file(launcher, 0o755);
            f.link(launcher, &format!("opt/homebrew/bin/{name}"));
        }
        assert!(f.ids().is_empty());
        f.file("home/.local/bin/agy", 0o700);
        f.file("home/.local/bin/cursor-agent", 0o700);
        f.file("home/.grok/bin/grok", 0o700);
        assert_eq!(f.ids(), ["cursor", "grok"]);
    }

    #[test]
    fn recognizes_cli_helpers_separate_from_the_desktop_launcher() {
        let f = Fixture::new();
        let cli = "Applications/Ollama.app/Contents/Resources/ollama";
        f.file(cli, 0o755);
        f.link(cli, "usr/local/bin/ollama");
        assert_eq!(f.ids(), ["ollama"]);
    }
}
