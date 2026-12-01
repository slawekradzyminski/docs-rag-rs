//! The index as a file: every source of the corpus, already chunked. The image is built with
//! one (`docs-rag snapshot` in the Dockerfile, so the index comes from CI), and every command
//! that reads the index loads it into PostgreSQL first when the database does not hold that
//! snapshot yet. The fingerprint is the SHA-256 of the file.

use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use crate::corpus::Source;
use crate::index::{self, IndexStats};

/// Bumped when the file layout changes.
pub const FORMAT: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub format: u32,
    /// The `docs-rag` version that wrote it.
    pub written_by: String,
    pub sources: Vec<Source>,
}

pub fn write(path: &Path, sources: Vec<Source>) -> Result<String, String> {
    let snapshot = Snapshot {
        format: FORMAT,
        written_by: env!("CARGO_PKG_VERSION").to_owned(),
        sources,
    };
    let bytes = serde_json::to_vec(&snapshot).map_err(|e| e.to_string())?;
    std::fs::write(path, &bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(fingerprint(&bytes))
}

pub fn fingerprint(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// The snapshot's sources and fingerprint.
pub fn read(path: &Path) -> Result<(Vec<Source>, String), String> {
    let bytes = std::fs::read(path)
        .map_err(|e| format!("cannot read the snapshot {}: {e}", path.display()))?;
    let snapshot: Snapshot = serde_json::from_slice(&bytes)
        .map_err(|e| format!("invalid snapshot {}: {e}", path.display()))?;
    if snapshot.format != FORMAT {
        return Err(format!(
            "snapshot {} has format {}, this docs-rag reads format {FORMAT}",
            path.display(),
            snapshot.format
        ));
    }
    Ok((snapshot.sources, fingerprint(&bytes)))
}

/// Loads the snapshot unless the index already holds it; `None` when nothing changed.
pub async fn ensure(pool: &PgPool, path: &Path) -> Result<Option<IndexStats>, String> {
    let (sources, fingerprint) = read(path)?;
    if index::loaded_snapshot(pool)
        .await
        .map_err(|e| e.to_string())?
        .as_deref()
        == Some(fingerprint.as_str())
    {
        return Ok(None);
    }
    index::load_snapshot(pool, &sources, &fingerprint)
        .await
        .map_err(|e| format!("cannot load the snapshot: {e}"))
}
