//! Write the Finder window on the mounted HFS+ image, before conversion. The
//! alias uses the image's catalog IDs but the final public mount path.
use std::{io::Write, path::Path};

use anyhow::{Context, Result, ensure};
use atlas_dsstore::{Record, Store, Value};
use dmg_layout::{
    AliasHeader, AliasKind, AliasRecord, AliasTarget, AliasVolume, CatalogNodeId, DiskType,
    ExtraEntry, FilesystemSignature, HfsTimestamp, HfsTimestampSeconds, VolumeAttributes,
};
use plist::{Dictionary, Value as Plist};

const VOLUME: &str = "CueThread";
const BACKGROUND: &str = ".background.tiff";
const MOUNT: &str = "/Volumes/CueThread";

struct FileId {
    cnid: CatalogNodeId,
    created: HfsTimestamp,
}

#[cfg(target_os = "macos")]
impl FileId {
    fn read(meta: &std::fs::Metadata) -> Result<Self> {
        use std::{os::unix::fs::MetadataExt, time::UNIX_EPOCH};
        let time = meta.created()?.duration_since(UNIX_EPOCH)?;
        // HFS timestamps use 1/65536 seconds since 1904-01-01.
        let whole = HfsTimestamp::from_whole_seconds(time.as_secs() + 2_082_844_800)
            .context("Invalid HFS creation time")?;
        let fraction =
            u64::from(time.subsec_nanos()) * HfsTimestamp::UNITS_PER_SECOND / 1_000_000_000;
        Ok(Self {
            cnid: CatalogNodeId(
                meta.ino()
                    .try_into()
                    .context("Expected an HFS+ catalog ID")?,
            ),
            created: HfsTimestamp(whole.raw() + fraction),
        })
    }
}

fn alias(folder: &str, root: FileId, file: FileId) -> Result<Vec<u8>> {
    let volume = AliasVolume::new(
        VOLUME,
        HfsTimestampSeconds(root.created.whole_seconds().try_into()?),
        FilesystemSignature::HIERARCHICAL_FILE_SYSTEM_PLUS,
        DiskType::Fixed,
    )?;
    let target = AliasTarget::new(
        AliasKind::File,
        root.cnid,
        BACKGROUND,
        file.cnid,
        HfsTimestampSeconds(file.created.whole_seconds().try_into()?),
    )?;
    let mut header = AliasHeader::new(volume, target);
    header.volume_attributes = VolumeAttributes(0);
    let record = AliasRecord::new(
        header,
        vec![
            ExtraEntry::carbon_folder_name(folder)?,
            ExtraEntry::high_resolution_volume_creation_date(root.created)?,
            ExtraEntry::high_resolution_creation_date(file.created)?,
            ExtraEntry::carbon_path(format!("{VOLUME}:{BACKGROUND}"))?,
            ExtraEntry::unicode_target_name(BACKGROUND)?,
            ExtraEntry::unicode_volume_name(VOLUME)?,
            ExtraEntry::portable_operating_system_interface_path(format!("/{BACKGROUND}"))?,
            ExtraEntry::portable_operating_system_interface_volume_path(MOUNT)?,
        ],
    )?;
    Ok(record.to_bytes()?)
}

fn plist<const N: usize>(values: [(&str, Plist); N]) -> Result<Value> {
    let dictionary: Dictionary = values
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect();
    let mut bytes = Vec::new();
    Plist::Dictionary(dictionary).to_writer_binary(&mut bytes)?;
    Ok(Value::Blob(bytes))
}

fn icon(x: u32, y: u32) -> Value {
    Value::Blob(
        [x, y, u32::MAX, 0xffff0000]
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .collect(),
    )
}

fn write_store(volume: &Path, background: Vec<u8>) -> Result<()> {
    let window = plist([
        ("WindowBounds", "{{260, 180}, {520, 330}}".into()),
        ("ShowStatusBar", false.into()),
        ("ShowToolbar", false.into()),
        ("ShowSidebar", false.into()),
        ("ContainerShowSidebar", false.into()),
        ("ShowPathbar", false.into()),
        ("ShowTabView", false.into()),
        ("PreviewPaneVisibility", false.into()),
        ("SidebarWidth", 0.into()),
    ])?;
    let options = plist([
        ("viewOptionsVersion", 1.into()),
        ("backgroundType", 2.into()),
        ("backgroundImageAlias", Plist::Data(background)),
        ("backgroundColorRed", 1.0.into()),
        ("backgroundColorGreen", 1.0.into()),
        ("backgroundColorBlue", 1.0.into()),
        ("gridOffsetX", 0.0.into()),
        ("gridOffsetY", 0.0.into()),
        ("gridSpacing", 100.0.into()),
        ("arrangeBy", "none".into()),
        ("showIconPreview", true.into()),
        ("showItemInfo", false.into()),
        ("labelOnBottom", true.into()),
        ("textSize", 13.0.into()),
        ("iconSize", 100.0.into()),
        ("scrollPositionX", 0.0.into()),
        ("scrollPositionY", 0.0.into()),
    ])?;
    let mut store = Store::default();
    for (name, code, value) in [
        (".", *b"vSrn", Value::Long(1)),
        (".", *b"vstl", Value::Type(*b"icnv")),
        (".", *b"bwsp", window),
        (".", *b"icvp", options),
        ("CueThread.app", *b"Iloc", icon(114, 117)),
        ("Applications", *b"Iloc", icon(406, 117)),
    ] {
        store.set(Record {
            name: name.to_owned(),
            code,
            value,
        })?;
    }
    let bytes = store.to_bytes()?;
    ensure!(
        Store::parse(&bytes)?.records().eq(store.records()),
        "Finder layout verification failed"
    );
    let mut output = tempfile::NamedTempFile::new_in(volume)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        output
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o644))?;
    }
    output.write_all(&bytes)?;
    output.as_file().sync_all()?;
    output.persist(volume.join(".DS_Store"))?;
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn write(volume: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let volume = volume.canonicalize()?;
    let root = volume.metadata()?;
    let file = volume.join(BACKGROUND).symlink_metadata()?;
    ensure!(
        root.is_dir() && file.is_file() && file.len() > 0 && file.dev() == root.dev(),
        "Expected a regular, non-empty background image on the mounted volume"
    );
    let folder = volume
        .file_name()
        .and_then(|s| s.to_str())
        .context("Missing volume folder name")?;
    let bytes = alias(folder, FileId::read(&root)?, FileId::read(&file)?)?;
    write_store(&volume, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Cursor};

    #[test]
    fn finder_layout_and_alias_survive_serialization() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let file = |id| FileId {
            cnid: CatalogNodeId(id),
            created: HfsTimestamp(252_043_936_123_456),
        };
        write_store(tmp.path(), alias("mount", file(2), file(27))?)?;
        let store = Store::parse(&fs::read(tmp.path().join(".DS_Store"))?)?;
        assert_eq!(store.records().count(), 6);
        assert_eq!(store.get(".", b"vSrn"), Some(&Value::Long(1)));
        assert_eq!(store.get(".", b"vstl"), Some(&Value::Type(*b"icnv")));
        assert_eq!(store.get("CueThread.app", b"Iloc"), Some(&icon(114, 117)));
        assert_eq!(store.get("Applications", b"Iloc"), Some(&icon(406, 117)));
        let settings = |key| -> Result<Dictionary> {
            let Some(Value::Blob(bytes)) = store.get(".", key) else {
                anyhow::bail!("Missing plist")
            };
            ensure!(bytes.starts_with(b"bplist00"));
            Plist::from_reader(Cursor::new(bytes))?
                .into_dictionary()
                .context("Expected dictionary")
        };
        let window = settings(b"bwsp")?;
        assert_eq!(
            window["WindowBounds"],
            Plist::from("{{260, 180}, {520, 330}}")
        );
        assert_eq!(window["ShowSidebar"], Plist::Boolean(false));
        let options = settings(b"icvp")?;
        assert_eq!(options["textSize"], Plist::Real(13.0));
        assert_eq!(options["iconSize"], Plist::Real(100.0));
        let record = AliasRecord::from_bytes(options["backgroundImageAlias"].as_data().unwrap())?;
        assert_eq!(record.header.volume_name, VOLUME.as_bytes());
        assert_eq!(record.header.target_name, BACKGROUND.as_bytes());
        assert_eq!(record.header.parent_catalog_node_id, CatalogNodeId(2));
        assert_eq!(record.header.target_catalog_node_id, CatalogNodeId(27));
        assert!(record.extras().any(|e| e.data() == MOUNT.as_bytes()));
        assert!(record.extras().any(|e| e.data() == b"/.background.tiff"));
        Ok(())
    }
}
