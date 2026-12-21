//! Every remote input is pinned, including upstream notices. CMake ships
//! libarchive, which reads gzip, bzip2 and ZIP on all supported builders.
use crate::{
    cmake::{Tools, hash},
    run, stage,
};
use anyhow::{Result, bail, ensure};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

struct Artifact<'a> {
    name: &'a str,
    url: &'a str,
    sha256: &'a str,
}

impl Artifact<'_> {
    fn check(&self, path: &Path) -> Result<()> {
        ensure!(
            hash(path)? == self.sha256,
            "SHA-256 mismatch for {}. Inspect the cache at {}",
            self.name,
            path.display()
        );
        Ok(())
    }

    fn fetch(&self, cache: &Path) -> Result<PathBuf> {
        let downloads = cache.join("downloads");
        fs::create_dir_all(&downloads)?;
        let path = downloads.join(self.name);
        if path.symlink_metadata().is_ok() {
            self.check(&path)?;
            return Ok(path);
        }
        ensure!(
            env::var_os("CUETHREAD_BUILD_OFFLINE").is_none_or(|v| v != "1"),
            "Missing cached artifact {}",
            self.name
        );
        eprintln!("Fetching {}", self.name);
        let file = tempfile::NamedTempFile::new_in(downloads)?;
        run(Command::new("curl")
            .args([
                "-q",
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--retry",
                "3",
                "--connect-timeout",
                "20",
                "--max-time",
                "300",
                "--output",
            ])
            .arg(file.path())
            .arg(self.url))?;
        self.check(file.path())?;
        file.persist_noclobber(&path)?;
        Ok(path)
    }
}

const WHISPER: Artifact = Artifact {
    name: "whisper-1.8.3.tar.gz",
    url: "https://codeload.github.com/ggml-org/whisper.cpp/tar.gz/refs/tags/v1.8.3",
    sha256: "870ba21409cdf66697dc4db15ebdb13bc67037d76c7cc63756c81471d8f1731a",
};

const NOTICES: [Artifact; 3] = [
    Artifact {
        name: "sherpa-onnx-2.0.4.txt",
        url: "https://raw.githubusercontent.com/k2-fsa/sherpa-onnx/v2.0.4/LICENSE",
        sha256: "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30",
    },
    Artifact {
        name: "onnxruntime-1.28.2.txt",
        url: "https://raw.githubusercontent.com/microsoft/onnxruntime/v1.28.2/LICENSE",
        sha256: "2f07c72751aed99790b8a4869cf2311df85a860b22ded05fa22803587a48922c",
    },
    Artifact {
        name: "onnxruntime-1.28.2-ThirdPartyNotices.txt",
        url: "https://raw.githubusercontent.com/microsoft/onnxruntime/v1.28.2/ThirdPartyNotices.txt",
        sha256: "0e07b95f3a8d6230037707c5c4a2b554d12c4cb67369669ac255635528ffcee2",
    },
];

enum Sherpa {
    MacCore(Artifact<'static>),
    Shared {
        platform: &'static str,
        sha256: &'static str,
    },
}

fn sherpa(os: &str, arch: &str) -> Result<Sherpa> {
    // The arm64 core archive contains the CPU-optimized ONNX Runtime
    // build. The shared release tarball has a slower build of the same
    // version on Apple Silicon. Only extract the two native libraries.
    let (platform, sha256) = match (os, arch) {
        ("macos", "aarch64") => {
            return Ok(Sherpa::MacCore(Artifact {
                name: "sherpa-onnx-core-2.0.4-macos-arm64.zip",
                url: "https://files.pythonhosted.org/packages/23/9b/28d6b76762ced68a3f90328b14117edece2e833f276526b4ef24a1d1197e/sherpa_onnx_core-2.0.4-py3-none-macosx_11_0_arm64.whl",
                sha256: "e5ee190b0ec1ffb00b8bacb1b4b3aed1ad6ae4d4d16b9a4f245244cfe9c18e4a",
            }));
        }
        ("windows", "x86_64") => (
            "win-x64-shared-MT-Release-lib",
            "895a0160132486804490370626028fc97eac9c2fa3fcf6284b838ebbe4d15050",
        ),
        ("linux", "x86_64") => (
            "linux-x64-shared-lib",
            "aa6c181dc00285bb56ad0c9d7dcce77e536d44e265f96cb87da29cc8761ab242",
        ),
        ("linux", "aarch64") => (
            "linux-aarch64-shared-cpu-lib",
            "1d2aa0aa974438cca101bb7cbf54995bf305ac0f6992d058f2b3fe29b5c2008c",
        ),
        _ => bail!("No pinned native resources for {os} {arch}"),
    };
    Ok(Sherpa::Shared { platform, sha256 })
}

pub(super) fn supported_target() -> Result<()> {
    ensure!(
        !cfg!(windows) || cfg!(target_env = "msvc"),
        "Use MSVC for Windows builds"
    );
    sherpa(env::consts::OS, env::consts::ARCH).map(|_| ())
}

pub(super) fn install(tools: &Tools, runtime: &Path, licenses: &Path) -> Result<()> {
    let temp = tempfile::Builder::new()
        .prefix("src-")
        .tempdir_in(&tools.cache)?;
    let work = temp.path();
    let lib = match sherpa(env::consts::OS, env::consts::ARCH)? {
        Sherpa::MacCore(archive) => {
            tools.extract(
                &archive.fetch(&tools.cache)?,
                work,
                &[
                    "sherpa_onnx/lib/libsherpa-onnx-c-api.dylib",
                    "sherpa_onnx/lib/libonnxruntime.dylib",
                ],
            )?;
            work.join("sherpa_onnx/lib")
        }
        Sherpa::Shared { platform, sha256 } => {
            let package = format!("sherpa-onnx-v2.0.4-{platform}");
            let name = format!("{package}.tar.bz2");
            let url =
                format!("https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.4/{name}");
            let archive = Artifact {
                name: &name,
                url: &url,
                sha256,
            }
            .fetch(&tools.cache)?;
            tools.extract(&archive, work, &[])?;
            work.join(package).join("lib")
        }
    };
    // Both pinned Linux builds use $ORIGIN and the unversioned SONAME.
    let names: &[&str] = match env::consts::OS {
        "macos" => &["libsherpa-onnx-c-api.dylib", "libonnxruntime.dylib"],
        "windows" => &[
            "sherpa-onnx-c-api.dll",
            "onnxruntime.dll",
            "onnxruntime_providers_shared.dll",
        ],
        _ => &["libsherpa-onnx-c-api.so", "libonnxruntime.so"],
    };
    for name in names {
        stage::copy(lib.join(name), runtime.join(name))?;
    }
    for item in NOTICES {
        stage::copy(item.fetch(&tools.cache)?, licenses.join(item.name))?;
    }
    tools.extract(
        &WHISPER.fetch(&tools.cache)?,
        work,
        &[
            "whisper.cpp-1.8.3/CMakeLists.txt",
            "whisper.cpp-1.8.3/LICENSE",
            "whisper.cpp-1.8.3/cmake",
            "whisper.cpp-1.8.3/ggml",
            "whisper.cpp-1.8.3/include",
            "whisper.cpp-1.8.3/src",
        ],
    )?;
    let source = work.join("whisper.cpp-1.8.3");
    stage::copy(source.join("LICENSE"), licenses.join("whisper.cpp.txt"))?;
    let library = runtime
        .join("ct_whisper")
        .with_extension(env::consts::DLL_EXTENSION);
    tools.whisper(&source, &library, WHISPER.sha256)?;
    #[cfg(target_os = "macos")]
    mlx(tools, work, runtime, licenses)?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn mlx(tools: &Tools, work: &Path, runtime: &Path, licenses: &Path) -> Result<()> {
    // Apple's archive provides the native SDK and already-compiled shader.
    // Extract only the C++ development files and the upstream license.
    const METAL: Artifact = Artifact {
        name: "mlx-metal-0.31.2.zip",
        url: "https://files.pythonhosted.org/packages/99/82/11fd62a8d7a3e96e5c43220b17de0151e3f10101f8bb3b865f5bd9cdd074/mlx_metal-0.31.2-py3-none-macosx_26_0_arm64.whl",
        sha256: "84ffb60ee503f03eb684f5fb168d5cff31e2a16b7f27c1731eaf7662bd6e9b46",
    };
    const MLX_C: Artifact = Artifact {
        name: "mlx-c-0.6.0.tar.gz",
        url: "https://codeload.github.com/ml-explore/mlx-c/tar.gz/refs/tags/v0.6.0",
        sha256: "6ec2eab86ed3ce661c0d9b834027870651546138b7b4470fa8ef5533498c79aa",
    };
    let metal = work.join("metal");
    let license = "mlx_metal-0.31.2.dist-info/licenses/LICENSE";
    tools.extract(
        &METAL.fetch(&tools.cache)?,
        &metal,
        &["mlx/lib", "mlx/include", "mlx/share/cmake", license],
    )?;
    tools.extract(
        &MLX_C.fetch(&tools.cache)?,
        work,
        &["mlx-c-0.6.0/mlx/c", "mlx-c-0.6.0/LICENSE"],
    )?;
    let prefix = metal.join("mlx");
    let source = work.join("mlx-c-0.6.0");
    for name in ["libmlx.dylib", "libjaccl.dylib", "mlx.metallib"] {
        stage::copy(prefix.join("lib").join(name), runtime.join(name))?;
    }
    stage::copy(metal.join(license), licenses.join("mlx.txt"))?;
    stage::copy(source.join("LICENSE"), licenses.join("mlx-c.txt"))?;
    stage::copy(
        prefix.join("include/metal_cpp/LICENSE.txt"),
        licenses.join("metal-cpp.txt"),
    )?;
    tools.mlx(
        &source,
        &prefix,
        &runtime.join("ct_mlx.dylib"),
        &format!("{}{}", MLX_C.sha256, METAL.sha256),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cached_bytes_are_always_checked() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let cache = temp.path();
        fs::create_dir(cache.join("downloads"))?;
        let artifact = Artifact {
            name: "data",
            url: "https://example.invalid/data",
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        };
        let path = cache.join("downloads/data");
        fs::write(&path, b"abc")?;
        assert_eq!(artifact.fetch(cache)?, path);
        fs::write(&path, b"abd")?;
        let err = artifact.fetch(cache).unwrap_err();
        assert!(err.to_string().contains("SHA-256"));
        assert_eq!(fs::read(path)?, b"abd");
        Ok(())
    }

    #[test]
    fn release_platforms_have_distinct_exact_pins() {
        let mut pins = std::collections::BTreeSet::new();
        for (os, arch) in [
            ("macos", "aarch64"),
            ("windows", "x86_64"),
            ("linux", "x86_64"),
            ("linux", "aarch64"),
        ] {
            let pin = match sherpa(os, arch).unwrap() {
                Sherpa::MacCore(archive) => {
                    assert_eq!((os, arch), ("macos", "aarch64"));
                    assert!(archive.url.starts_with("https://files.pythonhosted.org/"));
                    archive.sha256
                }
                Sherpa::Shared { platform, sha256 } => {
                    assert_ne!(os, "macos");
                    assert!(platform.contains("shared") && !platform.contains("gpu"));
                    sha256
                }
            };
            assert!(pins.insert(pin));
        }
        for artifact in NOTICES.iter().chain([&WHISPER]) {
            assert!(artifact.url.starts_with("https://"));
            assert!(pins.insert(artifact.sha256));
        }
        assert!(
            pins.into_iter()
                .all(|hash| hash.len() == 64 && hash.bytes().all(|x| x.is_ascii_hexdigit()))
        );
        assert!(sherpa("windows", "aarch64").is_err());
        assert!(sherpa("macos", "x86_64").is_err());
    }
}
