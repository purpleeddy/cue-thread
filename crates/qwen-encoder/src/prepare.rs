use super::{Result, checkpoint, metal::Metal};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

const REVISION: &str = "a8379a2e2f9e313c9292cdf1af4055ab56d50d55";
const WEIGHTS_SHA: &str = "bf304b009cc7eca79283056f787b44c952d24ac22cec787b39732bba3c23c13c";
const MODEL: &str = "model.safetensors";
const CONFIGS: [&str; 7] = [
    "config.json",
    "chat_template.json",
    "generation_config.json",
    "merges.txt",
    "preprocessor_config.json",
    "tokenizer_config.json",
    "vocab.json",
];

fn precision() -> Value {
    json!({"bits":8, "group_size":64, "mode":"affine"})
}

fn regular(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err("Expected a regular local file".into());
    }
    Ok(file)
}

fn validate_manifest(release: &Path) -> Result<()> {
    let file = regular(&release.join("manifest.json"))?;
    if file.metadata()?.len() > 1024 * 1024 {
        return Err("Release manifest exceeds 1 MiB".into());
    }
    let manifest: Value = serde_json::from_reader(file)?;
    if manifest["qwen_revision"] != REVISION || manifest["qwen_sha256"] != WEIGHTS_SHA {
        return Err("The installed release does not match the pinned Qwen checkpoint".into());
    }
    if !release.join("qwen").symlink_metadata()?.is_dir() {
        return Err("Expected a local qwen/ directory".into());
    }
    Ok(())
}

fn destination(release: &Path, output: &Path) -> Result<PathBuf> {
    let name = output
        .file_name()
        .ok_or("Expected a fresh destination directory name")?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    let target = parent.join(name);
    if target.starts_with(release)
        || !matches!(target.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound)
    {
        return Err("Use a fresh output path outside the installed release".into());
    }
    Ok(target)
}

// rename(2) can replace an empty directory created during conversion. Make
// absence of the destination an atomic precondition of publication instead.
fn publish(staged: tempfile::TempDir, target: &Path) -> Result<()> {
    let from = CString::new(staged.path().as_os_str().as_bytes())?;
    let to = CString::new(target.as_os_str().as_bytes())?;
    // SAFETY: Both absolute paths remain valid NUL-terminated strings for the call.
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    let _ = staged.keep();
    Ok(())
}

struct Hashed<R> {
    inner: R,
    hash: Sha256,
}

impl<R: Read> Read for Hashed<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hash.update(&buf[..n]);
        Ok(n)
    }
}

fn sha256(reader: impl Read) -> Result<String> {
    let mut reader = Hashed {
        inner: reader,
        hash: Sha256::new(),
    };
    let mut block = vec![0; 1024 * 1024];
    while reader.read(&mut block)? != 0 {}
    Ok(format!("{:x}", reader.hash.finalize()))
}

fn entry<'a>(catalog: &'a Value, name: &str) -> Result<&'a Value> {
    let files = catalog["components"]["qwen17"]["files"]
        .as_array()
        .ok_or("Missing Qwen catalog entries")?;
    let expected = format!("/resolve/{REVISION}/{name}?download=true");
    files
        .iter()
        .find(|item| {
            item["path"] == name
                && item["url"]
                    .as_str()
                    .is_some_and(|url| url.ends_with(&expected))
        })
        .ok_or_else(|| "Catalog does not contain the pinned Qwen file".into())
}

fn copy_configs(catalog: &Value, source: &Path, staged: &Path) -> Result<()> {
    for name in CONFIGS {
        let expected = entry(catalog, name)?;
        let file = regular(&source.join(name))?;
        let size = file.metadata()?.len();
        if expected["size"] != size {
            return Err(format!("Unexpected file size for {name}").into());
        }
        let mut data = Vec::with_capacity(size as usize);
        file.take(size + 1).read_to_end(&mut data)?;
        if expected["sha256"] != format!("{:x}", Sha256::digest(&data)) {
            return Err(format!("SHA-256 mismatch for {name}").into());
        }
        if name == "config.json"
            && serde_json::from_slice::<Value>(&data)?["quantization_config"] != precision()
        {
            return Err("Expected an 8-bit affine decoder with group size 64".into());
        }
        fs::write(staged.join(name), &data)?;
    }
    Ok(())
}

fn write_json(path: &Path, data: &Value) -> Result<()> {
    let mut file = File::create_new(path)?;
    serde_json::to_writer_pretty(&mut file, data)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    Ok(())
}

pub fn run(release: &Path, output: &Path) -> Result<()> {
    let release = release.canonicalize()?;
    let target = destination(&release, output)?;
    validate_manifest(&release)?;
    let catalog: Value = serde_json::from_str(include_str!("../../../support/catalog.json"))?;
    let source = release.join("qwen");
    let mut weights = regular(&source.join(MODEL))?;
    let size = weights.metadata()?.len();
    let pinned = entry(&catalog, MODEL)?;
    if pinned["sha256"] != WEIGHTS_SHA
        || pinned["size"] != size
        || sha256(&mut weights)? != WEIGHTS_SHA
    {
        return Err("The installed Qwen weights failed the SHA-256 check".into());
    }
    weights.rewind()?;

    let staged = tempfile::Builder::new()
        .prefix(".qwen-encoder-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(target.parent().unwrap())?;
    copy_configs(&catalog, &source, staged.path())?;
    let metal = Metal::open()?;
    let path = staged.path().join(MODEL);
    let mut output = File::create_new(&path)?;
    // Hash the bytes actually consumed too. Even an in-place change after
    // preflight must never be published as derived from the pinned checkpoint.
    let mut input = Hashed {
        inner: weights,
        hash: Sha256::new(),
    };
    let layers = checkpoint::convert(&mut input, size, &mut output, |rows, cols, data| {
        metal.quantize(rows, cols, data)
    })?;
    if layers.len() != 147 || format!("{:x}", input.hash.finalize()) != WEIGHTS_SHA {
        return Err("Unexpected or changed Qwen source during conversion".into());
    }
    output.sync_all()?;
    let size = output.metadata()?.len();
    drop(output);
    let mut derived = regular(&path)?;
    checkpoint::header(&mut derived, size)?;
    derived.rewind()?;
    let record = json!({
        "schema": 1,
        "parent_revision": REVISION,
        "parent_sha256": WEIGHTS_SHA,
        "model_sha256": sha256(derived)?,
        "model_bytes": size,
        "quantization": precision(),
        "converted_layers": layers,
        "device": "metal",
        "versions": {"mlx":metal.version, "mlx-c":"0.6.0", "cue-qwen-encoder":env!("CARGO_PKG_VERSION")},
    });
    write_json(
        &staged.path().join("quantization_config.json"),
        &precision(),
    )?;
    write_json(&staged.path().join("derived-model-manifest.json"), &record)?;
    publish(staged, &target)?;
    println!(
        "Quantized {} acoustic linear layers ({size} bytes)",
        layers.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn reject_output_aliases_broken_links_and_missing_parents() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let release = root.join("release");
        fs::create_dir(&release).unwrap();
        symlink(&release, root.join("alias")).unwrap();
        symlink(root.join("missing"), root.join("broken")).unwrap();
        for path in [
            "release",
            "release/new",
            "alias/new",
            "broken",
            "missing/new",
        ] {
            assert!(destination(&release, &root.join(path)).is_err());
        }
        assert_eq!(
            destination(&release, &root.join("new")).unwrap(),
            root.join("new")
        );
    }

    #[test]
    fn atomic_publication_must_not_replace_an_empty_directory() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("output");
        let staged = tempfile::tempdir_in(&temp).unwrap();
        let old = staged.path().to_owned();
        fs::write(staged.path().join("file"), b"staged").unwrap();
        fs::create_dir(&target).unwrap();
        assert!(publish(staged, &target).is_err());
        assert!(!old.exists());
        assert!(target.is_dir() && !target.join("file").exists());
        let staged = tempfile::tempdir_in(&temp).unwrap();
        fs::write(staged.path().join("file"), b"staged").unwrap();
        let new = temp.path().join("new");
        publish(staged, &new).unwrap();
        assert_eq!(fs::read(new.join("file")).unwrap(), b"staged");
    }

    #[test]
    fn manifest_pin_does_not_replace_the_file_digest_check() {
        let temp = tempfile::tempdir().unwrap();
        let release = temp.path().join("release");
        let target = temp.path().join("output");
        fs::create_dir_all(release.join("qwen")).unwrap();
        fs::write(release.join("qwen").join(MODEL), b"wrong").unwrap();
        let manifest = release.join("manifest.json");
        for (revision, hash) in [("wrong", WEIGHTS_SHA), (REVISION, "wrong")] {
            fs::write(
                &manifest,
                json!({"qwen_revision":revision,"qwen_sha256":hash}).to_string(),
            )
            .unwrap();
            assert!(validate_manifest(&release).is_err());
        }
        fs::write(
            &manifest,
            json!({"qwen_revision":REVISION,"qwen_sha256":WEIGHTS_SHA}).to_string(),
        )
        .unwrap();
        assert!(
            run(&release, &target)
                .unwrap_err()
                .to_string()
                .contains("SHA-256")
        );
        assert!(!target.exists());
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
        symlink(&manifest, temp.path().join("alias")).unwrap();
        assert!(regular(&temp.path().join("alias")).is_err());
        assert_eq!(
            sha256(&b"abc"[..]).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn pinned_catalog_and_affine_config_are_both_required() {
        let catalog: Value =
            serde_json::from_str(include_str!("../../../support/catalog.json")).unwrap();
        for name in CONFIGS {
            assert_eq!(
                entry(&catalog, name).unwrap()["sha256"]
                    .as_str()
                    .unwrap()
                    .len(),
                64
            );
        }
        assert_eq!(entry(&catalog, MODEL).unwrap()["sha256"], WEIGHTS_SHA);
        let temp = tempfile::tempdir().unwrap();
        let staged = tempfile::tempdir_in(&temp).unwrap();
        let config = br#"{"quantization_config":{"mode":"affine","bits":4,"group_size":64}}"#;
        fs::write(temp.path().join("config.json"), config).unwrap();
        let entry = json!({"path":"config.json","size":config.len(),
                          "url":format!("/resolve/{REVISION}/config.json?download=true"),
                          "sha256":sha256(config.as_slice()).unwrap()});
        let mut synthetic = json!({"components":{"qwen17":{"files":[entry]}}});
        assert!(
            copy_configs(&synthetic, temp.path(), staged.path())
                .unwrap_err()
                .to_string()
                .contains("8-bit")
        );
        synthetic["components"]["qwen17"]["files"][0]["sha256"] = json!("wrong");
        assert!(
            copy_configs(&synthetic, temp.path(), staged.path())
                .unwrap_err()
                .to_string()
                .contains("SHA-256")
        );
        assert_eq!(fs::read_dir(staged.path()).unwrap().count(), 0);
    }
}
