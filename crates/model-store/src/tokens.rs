//! Preserve the v2 worker's confirmation format. Token inputs are nested
//! arrays of paths, pinned hashes, file identities and profile identifiers.
use std::io::{self, Write};

use serde::Serialize;
use serde_json::ser::{Formatter, Serializer};
use sha2::{Digest, Sha256};

use super::{Result, STALE};

struct Preview;

impl Formatter for Preview {
    fn begin_array_value<W: Write + ?Sized>(&mut self, out: &mut W, first: bool) -> io::Result<()> {
        if !first {
            out.write_all(b", ")?;
        }
        Ok(())
    }

    fn write_string_fragment<W: Write + ?Sized>(
        &mut self,
        out: &mut W,
        text: &str,
    ) -> io::Result<()> {
        // Legacy previews use ASCII JSON, including escaped UTF-16 surrogate pairs.
        for unit in text.encode_utf16() {
            if unit < 0x7f {
                out.write_all(&[unit as u8])?;
            } else {
                write!(out, "\\u{unit:04x}")?;
            }
        }
        Ok(())
    }
}

pub(super) fn token(data: impl Serialize) -> Result<String> {
    let mut hash = Sha256::new();
    data.serialize(&mut Serializer::with_formatter(&mut hash, Preview))
        .map_err(|_| STALE)?;
    Ok(format!("{:x}", hash.finalize()))
}
