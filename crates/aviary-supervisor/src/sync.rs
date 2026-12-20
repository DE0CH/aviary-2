use std::io::Cursor;
use std::path::Path;

use bytes::Bytes;
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;

/// Packages workspace files + native harness session files into a gzipped tar archive
/// for continuous externalized persistence outside disposable EC2 compute.
pub fn snapshot_state_archive(
    workspace_dir: &Path,
    session_state_dir: &Path,
) -> anyhow::Result<Bytes> {
    let buf = Vec::new();
    let encoder = GzEncoder::new(buf, Compression::fast());
    let mut tar = tar::Builder::new(encoder);

    if workspace_dir.exists() {
        tar.append_dir_all("workspace", workspace_dir)?;
    }
    if session_state_dir.exists() {
        tar.append_dir_all("session", session_state_dir)?;
    }

    let encoder = tar.into_inner()?;
    let finished = encoder.finish()?;
    Ok(Bytes::from(finished))
}

/// Restores externalized workspace + native harness session state onto a fresh sandbox.
pub fn restore_state_archive(
    data: &[u8],
    workspace_dir: &Path,
    session_state_dir: &Path,
) -> anyhow::Result<()> {
    let decoder = GzDecoder::new(Cursor::new(data));
    let mut archive = tar::Archive::new(decoder);

    for entry in archive.entries()? {
        let mut entry = entry?;
        let rel = entry.path()?.into_owned();
        let mut comps = rel.components();
        let Some(first) = comps.next() else {
            continue;
        };
        let rest = comps.as_path();
        if rest.as_os_str().is_empty() {
            continue;
        }
        let target_base = match first.as_os_str().to_str() {
            Some("workspace") => workspace_dir,
            Some("session") => session_state_dir,
            _ => continue,
        };
        let target = target_base.join(rest);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        entry.unpack(&target)?;
    }
    Ok(())
}
