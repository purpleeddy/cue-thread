//! Shared frontend and strict checkpoint reader for the catalog's Qwen3-ASR
//! models. The numerical backend receives validated shapes and tensor bytes.
#![forbid(unsafe_code)]

mod checkpoint;
mod mel;
mod vocabulary;
pub use checkpoint::{Architecture, Dtype, Shard};
pub use mel::{BINS, Mel, MelCache};
pub use vocabulary::{
    ASR_TEXT, BILINGUAL, END_OF_TEXT, IM_END, LANGUAGE, PREFIX, SUFFIX, Vocabulary,
    incomplete_header, language_tokens, other_language,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

// Read the local file in blocks. serde_json's streaming reader would issue a
// read syscall per byte on an unbuffered file, even for a multi-MB vocabulary.
fn read_json<T: serde::de::DeserializeOwned>(path: &std::path::Path, limit: usize) -> Result<T> {
    use std::io::Read;
    if path.is_symlink() || !path.is_file() {
        return Err("Missing local Qwen metadata".into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err("Qwen metadata exceeds size limit".into());
    }
    Ok(serde_json::from_slice(&bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn metadata_rejects_extra_bytes_even_after_a_valid_prefix() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.json");
        fs::write(&path, br#""ok""#).unwrap();
        assert_eq!(read_json::<String>(&path, 4).unwrap(), "ok");
        fs::write(&path, br#""ok" "#).unwrap();
        assert!(read_json::<String>(&path, 4).is_err());
        fs::write(&path, br#""ok"1"#).unwrap();
        assert!(read_json::<String>(&path, 100).is_err());
        #[cfg(unix)]
        {
            let link = root.path().join("link");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            fs::write(&path, "42").unwrap();
            assert!(read_json::<usize>(&link, 100).is_err());
        }
    }
}
