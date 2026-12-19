use super::*;

fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("CueThread 빌드");
    fs::create_dir_all(base.join("resources")).unwrap();
    let root = temp.path().join("VC/Redist/MSVC");
    fs::create_dir_all(&root).unwrap();
    (temp, base, root)
}

fn install(root: &Path, release: &str, marker: u8) -> PathBuf {
    let x64 = root.join(release).join("x64");
    let mut image = [0; 128];
    image[..2].copy_from_slice(b"MZ");
    image[60] = 64;
    image[64..70].copy_from_slice(b"PE\0\0\x64\x86");
    image[87] = 0x20;
    image[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
    image[127] = marker;
    for (folder, names) in [("CRT", &CRT[..]), ("OpenMP", &[OPENMP][..])] {
        let group = x64.join(format!("Microsoft.VC143.{folder}"));
        fs::create_dir_all(&group).unwrap();
        for name in names {
            fs::write(group.join(name), image).unwrap();
        }
    }
    x64
}

#[test]
fn selects_the_latest_complete_numeric_release_for_each_consumer() {
    let (_temp, base, root) = fixture();
    install(&root, "14.9.12345", 1);
    install(&root, "14.40.12345", 2);
    install(&root, "preview", 3);
    let newer = install(&root, "14.41.12345", 4);
    fs::remove_file(newer.join("Microsoft.VC143.CRT/msvcp140.dll")).unwrap();
    fs::create_dir(base.join("resources/runtime")).unwrap();
    stage(&base, &root).unwrap();
    for folder in [
        &base,
        &base.join("resources"),
        &base.join("resources/runtime"),
    ] {
        for name in CRT.into_iter().chain([OPENMP]) {
            assert_eq!(fs::read(folder.join(name)).unwrap()[127], 2);
        }
    }
}

#[test]
fn no_extra_runtime_directory_for_an_executable_and_its_resources() {
    let (_temp, base, root) = fixture();
    install(&root, "14.40.12345", 1);
    stage(&base, &root).unwrap();
    assert!(base.join("vcruntime140.dll").is_file());
    assert!(base.join("resources/vcomp140.dll").is_file());
    assert!(!base.join("resources/runtime").exists());
}

#[test]
fn rejects_mixed_toolsets_and_non_release_folders() {
    let (_temp, base, root) = fixture();
    install(&root, "99.1.preview", 1);
    install(&root, "99..1", 1);
    let x64 = install(&root, "14.40.12345", 1);
    fs::rename(
        x64.join("Microsoft.VC143.OpenMP"),
        x64.join("Microsoft.VC142.OpenMP"),
    )
    .unwrap();
    assert_eq!(stage(&base, &root).unwrap_err().kind(), ErrorKind::NotFound);
    assert!(!base.join("vcruntime140.dll").exists());
}

#[test]
fn rejects_wrong_architecture_truncated_or_non_dll_before_copying() {
    let (_temp, base, root) = fixture();
    let x64 = install(&root, "14.40.12345", 1);
    let path = x64.join("Microsoft.VC143.OpenMP/vcomp140.dll");
    let image = fs::read(&path).unwrap();
    for offset in [0, 64, 68, 87, 88] {
        let mut invalid = image.clone();
        invalid[offset] = 0;
        fs::write(&path, invalid).unwrap();
        assert_eq!(
            stage(&base, &root).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert!(!base.join("vcruntime140.dll").exists());
    }
    fs::write(&path, &image[..16]).unwrap();
    assert_eq!(
        stage(&base, &root).unwrap_err().kind(),
        ErrorKind::UnexpectedEof
    );
}

#[test]
fn staging_never_overwrites_an_existing_file() {
    let (_temp, base, root) = fixture();
    install(&root, "14.40.12345", 1);
    fs::write(base.join("vcruntime140.dll"), "existing").unwrap();
    assert_eq!(
        stage(&base, &root).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(
        fs::read(base.join("vcruntime140.dll")).unwrap(),
        b"existing"
    );
}
