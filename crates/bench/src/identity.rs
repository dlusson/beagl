//! Engine, harness, suite, and worker identities for versioned reports.
//!
//! All hashing uses the reviewed RustCrypto `sha2` crate (SHA-256). Files are
//! hashed through a single opened handle with before/after identity checks
//! (device, inode, length, mtime) so a concurrently-modified file is detected
//! instead of silently hashed. No hash is invented and no shell-out is used
//! for hashing.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub mod git;
pub use git::{GitProof, HarnessIdentity};

/// Report/harness schema version implemented by this crate.
pub const REPORT_SCHEMA: &str = "beagl-puzzle-report";
pub const REPORT_SCHEMA_VERSION: u32 = 2;
pub const HARNESS_VERSION: &str = concat!("bench/", env!("CARGO_PKG_VERSION"));

const HEX: &[u8; 16] = b"0123456789abcdef";

pub fn to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    to_hex(&Sha256::digest(bytes))
}

/// Identity snapshot of an opened file, compared before and after hashing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileIdentity {
    pub len: u64,
    pub modified_ms: u128,
    #[cfg(unix)]
    pub dev: u64,
    #[cfg(unix)]
    pub ino: u64,
}

impl FileIdentity {
    fn from_metadata(metadata: &std::fs::Metadata) -> Self {
        let modified_ms = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |duration| duration.as_millis());
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Self {
                len: metadata.len(),
                modified_ms,
                dev: metadata.dev(),
                ino: metadata.ino(),
            }
        }
        #[cfg(not(unix))]
        {
            Self {
                len: metadata.len(),
                modified_ms,
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HashedFile {
    pub sha256: String,
    pub size: u64,
    pub identity: FileIdentity,
}

#[derive(Debug)]
pub enum IdentityError {
    Io(std::io::Error),
    ChangedDuringRead(PathBuf),
}

impl std::fmt::Display for IdentityError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "identity I/O error: {error}"),
            Self::ChangedDuringRead(path) => write!(
                formatter,
                "file {} changed while being hashed",
                path.display()
            ),
        }
    }
}

impl std::error::Error for IdentityError {}

impl From<std::io::Error> for IdentityError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// Hash a file through one handle, verifying the file identity is unchanged
/// before and after the read (and that the byte count matches the length).
pub fn hash_file_stable(path: &Path) -> Result<HashedFile, IdentityError> {
    let mut file = File::open(path)?;
    let before = FileIdentity::from_metadata(&file.metadata()?);
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 65_536];
    let mut total: u64 = 0;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        total += read as u64;
    }
    let after = FileIdentity::from_metadata(&file.metadata()?);
    if before != after || total != before.len {
        return Err(IdentityError::ChangedDuringRead(path.to_path_buf()));
    }
    Ok(HashedFile {
        sha256: to_hex(&hasher.finalize()),
        size: total,
        identity: before,
    })
}

/// Engine binary identity: UCI name plus executable SHA-256 and size.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineIdentity {
    pub name: String,
    pub path: String,
    pub executable_sha256: String,
    pub executable_size: u64,
    pub available: bool,
    pub error: String,
}

impl EngineIdentity {
    pub fn measure(name: &str, path: &Path) -> Result<Self, IdentityError> {
        let hashed = hash_file_stable(path)?;
        Ok(Self {
            name: name.to_owned(),
            path: path.display().to_string(),
            executable_sha256: hashed.sha256,
            executable_size: hashed.size,
            available: true,
            error: String::new(),
        })
    }

    pub fn unavailable(name: &str, error: impl Into<String>) -> Self {
        Self {
            name: name.to_owned(),
            path: String::new(),
            executable_sha256: String::new(),
            executable_size: 0,
            available: false,
            error: error.into(),
        }
    }
}

/// Suite identity: content SHA-256, puzzle count, and exact PuzzleId-set digest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SuiteIdentity {
    pub name: String,
    pub sha256: String,
    pub size: u64,
    pub puzzle_count: u64,
    pub id_set_digest: String,
    pub available: bool,
    pub error: String,
}

impl SuiteIdentity {
    pub fn measure(
        name: &str,
        path: &Path,
        ids: &std::collections::BTreeSet<String>,
    ) -> Result<Self, IdentityError> {
        let hashed = hash_file_stable(path)?;
        Ok(Self {
            name: name.to_owned(),
            sha256: hashed.sha256,
            size: hashed.size,
            puzzle_count: ids.len() as u64,
            id_set_digest: id_set_digest(ids),
            available: true,
            error: String::new(),
        })
    }
}

/// Diagnostic identity of one worker. Workers share the engine binary
/// identity recorded in [`EngineIdentity`]; this only distinguishes workers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerIdentity {
    pub index: u32,
    pub engine_name: String,
}

/// Digest over an exact, sorted PuzzleId set using an unambiguous
/// length-prefixed encoding (u64 little-endian length + raw id bytes).
pub fn id_set_digest(ids: &std::collections::BTreeSet<String>) -> String {
    let mut hasher = Sha256::new();
    for id in ids {
        hasher.update((id.len() as u64).to_le_bytes());
        hasher.update(id.as_bytes());
    }
    to_hex(&hasher.finalize())
}

/// Reproduce the historical canonical per-PuzzleId parity hash:
/// `sha256(json.dumps(puzzle_results, sort_keys=True, separators=(",", ":")))`.
///
/// Keys are emitted in sorted order with JSON string escaping and lowercase
/// `true`/`false`, matching Python for the ASCII Lichess PuzzleId alphabet.
pub fn canonical_boolean_map_sha256(map: &BTreeMap<String, bool>) -> String {
    let mut canonical = String::from("{");
    for (index, (key, value)) in map.iter().enumerate() {
        if index > 0 {
            canonical.push(',');
        }
        canonical.push_str(&serde_json::to_string(key).unwrap_or_else(|_| "\"\"".to_owned()));
        canonical.push(':');
        canonical.push_str(if *value { "true" } else { "false" });
    }
    canonical.push('}');
    sha256_hex(canonical.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn sha256_known_answers() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn canonical_boolean_map_matches_python() {
        // Known-answer vectors computed with CPython json.dumps(sort_keys=True,
        // separators=(",", ":")) + hashlib.sha256.
        let mut single = BTreeMap::new();
        single.insert("a".to_owned(), true);
        assert_eq!(
            canonical_boolean_map_sha256(&single),
            "5daa0644c4a1c43ea018f7f1ef2944b90e0165ef1f2d5669ca89e5d4f69ac597"
        );
        let mut two = BTreeMap::new();
        two.insert("a".to_owned(), true);
        two.insert("b".to_owned(), false);
        assert_eq!(
            canonical_boolean_map_sha256(&two),
            "cf5ce5d22cc0da3c5aa620a9652583597ad367d1e69a668b4ddceecaf010d5a8"
        );
        let mut three = BTreeMap::new();
        three.insert("00008".to_owned(), true);
        three.insert("00sHx".to_owned(), false);
        three.insert("zzz".to_owned(), true);
        assert_eq!(
            canonical_boolean_map_sha256(&three),
            "ad41eeb6600fb2a0ed50d7d80c189dac3862262785e2176edc375626e83f86f6"
        );
        assert_eq!(
            canonical_boolean_map_sha256(&BTreeMap::new()),
            "44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a"
        );
    }

    #[test]
    fn id_set_digest_known_answers_and_order_independence() {
        let ab: BTreeSet<String> = ["a".to_owned(), "b".to_owned()].into_iter().collect();
        assert_eq!(
            id_set_digest(&ab),
            "cf6ab613e3942391f88ed698557e1680f160bd10e88c6b668c50360c10930e2b"
        );
        let ids: BTreeSet<String> = ["00008".to_owned(), "00sHx".to_owned()]
            .into_iter()
            .collect();
        assert_eq!(
            id_set_digest(&ids),
            "6da6322283872b259954d3c9a2b376e025848f52d76c95b8f83fd145998c36fc"
        );
        // Insertion order does not matter; membership does.
        let reversed: BTreeSet<String> = ["b".to_owned(), "a".to_owned()].into_iter().collect();
        assert_eq!(id_set_digest(&ab), id_set_digest(&reversed));
        let different: BTreeSet<String> = ["a".to_owned(), "c".to_owned()].into_iter().collect();
        assert_ne!(id_set_digest(&ab), id_set_digest(&different));
    }

    #[test]
    fn hash_file_stable_detects_content_and_size() {
        let dir = std::env::temp_dir().join(format!("beagl-id-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("blob.bin");
        std::fs::write(&path, b"abc").unwrap();
        let hashed = hash_file_stable(&path).unwrap();
        assert_eq!(
            hashed.sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(hashed.size, 3);
        std::fs::write(&path, b"abcd").unwrap();
        let changed = hash_file_stable(&path).unwrap();
        assert_ne!(hashed.sha256, changed.sha256);
        assert_eq!(changed.size, 4);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
