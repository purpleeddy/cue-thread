//! Reuse only finished binaries. Extract sources and run CMake in fresh
//! scratch trees so an old CMakeCache or untracked file cannot enter a build.
use crate::{REV, run, stage};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    env,
    ffi::OsString,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    process::Command,
};

pub(super) struct Tools {
    pub cache: PathBuf,
    program: OsString,
    jobs: usize,
    compiler: Sha256,
}

pub(super) fn hash(file: &Path) -> Result<String> {
    ensure!(
        stage::regular(file)?.is_file(),
        "Expected file {}",
        file.display()
    );
    let mut hash = Sha256::new();
    io::copy(&mut File::open(file)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

impl Tools {
    pub fn new(cache: &Path) -> Result<Self> {
        let program = env::var_os("CMAKE").unwrap_or_else(|| "cmake".into());
        let version = Command::new(&program)
            .arg("--version")
            .output()
            .context("Install CMake or set CMAKE to its executable")?;
        ensure!(
            version.status.success(),
            "Cannot determine the CMake version"
        );
        let jobs = env::var("BUILD_JOBS")
            .unwrap_or_else(|_| "4".into())
            .parse::<usize>()
            .context("Invalid BUILD_JOBS")?;
        ensure!(jobs > 0, "BUILD_JOBS must be positive");
        let mut compiler = Sha256::new();
        compiler.update(include_bytes!("cmake.rs"));
        compiler.update(version.stdout);
        compiler.update(program.as_encoded_bytes());
        for name in [
            "CMAKE_GENERATOR",
            "CC",
            "CXX",
            "CFLAGS",
            "CXXFLAGS",
            "LDFLAGS",
            "SDKROOT",
            "DEVELOPER_DIR",
            "CMAKE_TOOLCHAIN_FILE",
        ] {
            compiler.update(name);
            if let Some(value) = env::var_os(name) {
                compiler.update(value.as_encoded_bytes());
            }
            compiler.update([0]);
        }
        Ok(Self {
            cache: cache.to_owned(),
            program,
            jobs,
            compiler,
        })
    }

    pub fn extract(&self, archive: &Path, dir: &Path, members: &[&str]) -> Result<()> {
        fs::create_dir_all(dir)?;
        let mut cmd = Command::new(&self.program);
        cmd.current_dir(dir).args(["-E", "tar", "xf"]).arg(archive);
        if !members.is_empty() {
            cmd.arg("--").args(members);
        }
        run(&mut cmd)
    }

    pub fn server(&self, source: &Path, dest: &Path) -> Result<()> {
        self.build(source, "llama-server", dest, REV, |cmd| {
            cmd.args([
                "-DBUILD_SHARED_LIBS=OFF",
                "-DGGML_NATIVE=OFF",
                "-DLLAMA_OPENSSL=OFF",
                "-DLLAMA_CURL=OFF",
                "-DLLAMA_USE_PREBUILT_UI=OFF",
                "-DLLAMA_BUILD_UI=OFF",
                "-DLLAMA_BUILD_TESTS=OFF",
                "-DLLAMA_BUILD_SERVER=ON",
            ]);
            if cfg!(target_os = "macos") {
                cmd.args(["-DGGML_METAL=ON", "-DGGML_METAL_EMBED_LIBRARY=ON"]);
            } else {
                cmd.arg("-DGGML_METAL=OFF");
            }
        })
    }

    pub fn whisper(&self, source: &Path, dest: &Path, pin: &str) -> Result<()> {
        self.build(
            &crate::root().join("support/whisper"),
            "ct_whisper",
            dest,
            pin,
            |cmd| {
                cmd.arg(define("WHISPER_SOURCE", source));
            },
        )
    }

    #[cfg(target_os = "macos")]
    pub fn mlx(&self, source: &Path, prefix: &Path, dest: &Path, pin: &str) -> Result<()> {
        self.build(
            &crate::root().join("support/mlx"),
            "ct_mlx",
            dest,
            pin,
            |cmd| {
                cmd.arg(define("MLX_C_SOURCE", source))
                    .arg(define("CMAKE_PREFIX_PATH", prefix))
                    .args([
                        "-DMLX_C_BUILD_EXAMPLES=OFF",
                        "-DBUILD_SHARED_LIBS=ON",
                        "-DCMAKE_INSTALL_RPATH=@loader_path",
                        "-DCMAKE_BUILD_WITH_INSTALL_RPATH=ON",
                    ]);
            },
        )
    }

    fn build(
        &self,
        source: &Path,
        target: &str,
        dest: &Path,
        pin: &str,
        flags: impl FnOnce(&mut Command),
    ) -> Result<()> {
        let name = dest.file_name().context("Missing native target name")?;
        let store = self.cache.join(env::consts::OS).join(env::consts::ARCH);
        fs::create_dir_all(&store)?;
        let binary = store.join(name);
        let receipt = store.join(format!("{target}.sha256"));
        let mut key = self.compiler.clone();
        key.update(pin);
        key.update(hash(&source.join("CMakeLists.txt"))?);
        if target == "ct_whisper" {
            key.update(hash(&source.join("bridge.cpp"))?);
            key.update(hash(&source.join("reuse-encoder.patch"))?);
        }
        let key = format!("{:x}", key.finalize());
        if env::var_os("CUETHREAD_REBUILD_RUNTIME").is_none_or(|s| s != "1")
            && binary.try_exists()?
            && receipt.try_exists()?
            && stage::regular(&receipt)?.len() < 1024
            && fs::read_to_string(&receipt)? == format!("{key}  {}", hash(&binary)?)
        {
            eprintln!("Using cached {target}");
            return stage::copy(&binary, dest);
        }

        let build = tempfile::Builder::new()
            .prefix("cm-")
            .tempdir_in(&self.cache)?;
        let command = || {
            let mut cmd = Command::new(&self.program);
            if cfg!(target_os = "macos") {
                cmd.env("MACOSX_DEPLOYMENT_TARGET", "26.0");
            }
            cmd
        };
        let mut config = command();
        config
            .arg("-S")
            .arg(source)
            .arg("-B")
            .arg(build.path())
            .arg("-DCMAKE_BUILD_TYPE=Release");
        if cfg!(target_os = "macos") {
            config.args([
                "-DCMAKE_OSX_DEPLOYMENT_TARGET=26.0",
                "-DCMAKE_OSX_ARCHITECTURES=arm64",
            ]);
        }
        flags(&mut config);
        run(&mut config)?;
        run(command()
            .arg("--build")
            .arg(build.path())
            .args(["--config", "Release", "--target", target, "--parallel"])
            .arg(self.jobs.to_string()))?;
        let folder = if target == "llama-server" {
            build.path().join("bin")
        } else {
            build.path().to_owned()
        };
        let built = [folder.join(name), folder.join("Release").join(name)]
            .into_iter()
            .find(|p| p.is_file())
            .with_context(|| format!("Missing {target} output"))?;
        #[cfg(target_os = "linux")]
        run(Command::new("strip").arg("--strip-unneeded").arg(&built))?;

        let digest = hash(&built)?;
        // Only individual files from this build are installed into the cache.
        let saved = tempfile::NamedTempFile::new_in(&store)?;
        stage::copy(&built, saved.path())?;
        saved.persist(&binary)?;
        let stamp = tempfile::NamedTempFile::new_in(&store)?;
        fs::write(stamp.path(), format!("{key}  {digest}"))?;
        stamp.persist(&receipt)?;
        stage::copy(&binary, dest)
    }
}

fn define(name: &str, path: &Path) -> OsString {
    let mut key = OsString::from(format!("-D{name}="));
    key.push(path);
    key
}
