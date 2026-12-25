//! Downloading model files into the local Hugging Face cache, laid out the way `hf download`
//! does (`blobs/` named by checksum, `snapshots/<revision>/` links, `refs/main`), so other tools
//! share them. Large files are checked against the SHA-256 the Hub publishes.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::runtime::Progress;

/// The cache folder downloads go to: the first one that exists, else the usual one.
pub fn cache_dir() -> PathBuf {
    let dirs = crate::ocr::hf_cache_dirs();
    dirs.iter().find(|d| d.exists()).cloned().or_else(|| dirs.last().cloned()).unwrap_or_else(|| std::env::temp_dir().join("huggingface"))
}

#[derive(Debug, Clone, PartialEq)]
pub struct RemoteFile {
    pub name: String,
    pub size: u64,
    /// SHA-256 of a large (LFS) file; its blob is named by it.
    pub sha256: Option<String>,
    /// Git blob id of a small file; its blob is named by it.
    pub blob_id: String,
}

/// The current revision of a repository and its files.
pub fn listing(repo: &str) -> Result<(String, Vec<RemoteFile>), String> {
    let url = format!("https://huggingface.co/api/models/{repo}?blobs=true");
    let mut resp = ureq::get(&url).header("User-Agent", "LabelDesk").call().map_err(|e| format!("Hugging Face could not be reached: {e}"))?;
    let text = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    parse_listing(&text)
}

pub fn parse_listing(text: &str) -> Result<(String, Vec<RemoteFile>), String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|_| "Hugging Face answered something unexpected".to_string())?;
    let sha = v.get("sha").and_then(|s| s.as_str()).ok_or("the repository has no revision")?.to_string();
    let files = v
        .get("siblings")
        .and_then(|s| s.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|f| {
                    Some(RemoteFile {
                        name: f.get("rfilename")?.as_str()?.to_string(),
                        size: f.pointer("/lfs/size").or_else(|| f.get("size")).and_then(|x| x.as_u64()).unwrap_or(0),
                        sha256: f.pointer("/lfs/sha256").and_then(|x| x.as_str()).map(|s| s.to_string()),
                        blob_id: f.get("blobId").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok((sha, files))
}

fn link(target: &Path, at: &Path) -> std::io::Result<()> {
    if at.exists() || at.symlink_metadata().is_ok() {
        std::fs::remove_file(at)?;
    }
    #[cfg(unix)]
    {
        let rel = pathdiff(target, at.parent().unwrap_or(Path::new(".")));
        std::os::unix::fs::symlink(rel, at)
    }
    #[cfg(not(unix))]
    {
        std::fs::copy(target, at).map(|_| ())
    }
}

/// `target` relative to `from` (both inside the cache).
#[cfg(unix)]
fn pathdiff(target: &Path, from: &Path) -> PathBuf {
    let t: Vec<_> = target.components().collect();
    let f: Vec<_> = from.components().collect();
    let common = t.iter().zip(&f).take_while(|(a, b)| a == b).count();
    let mut p = PathBuf::new();
    for _ in common..f.len() {
        p.push("..");
    }
    for c in &t[common..] {
        p.push(c.as_os_str());
    }
    p
}

/// Download `wanted` files of a repository (all its files when empty) into the cache. Files
/// already there are kept. Returns the snapshot folder.
pub fn download(repo: &str, wanted: &[&str], progress: &Mutex<Progress>) -> Result<PathBuf, String> {
    let (sha, files) = listing(repo)?;
    let files: Vec<RemoteFile> = files.into_iter().filter(|f| wanted.is_empty() || wanted.contains(&f.name.as_str())).collect();
    if files.is_empty() {
        return Err(format!("{repo} has none of {}", wanted.join(", ")));
    }
    let root = cache_dir().join(format!("models--{}", repo.replace('/', "--")));
    let (blobs, snap) = (root.join("blobs"), root.join("snapshots").join(&sha));
    std::fs::create_dir_all(&blobs).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&snap).map_err(|e| e.to_string())?;
    let total: u64 = files.iter().map(|f| f.size).sum();
    let mut before = 0u64;
    for f in &files {
        let blob_name = f.sha256.clone().unwrap_or_else(|| f.blob_id.clone());
        let blob = blobs.join(&blob_name);
        if !blob.exists() {
            progress.lock().unwrap().stage = format!("Downloading {repo}: {}", f.name);
            let url = format!("https://huggingface.co/{repo}/resolve/{sha}/{}", f.name);
            let part = Mutex::new(Progress::default());
            let tmp = blobs.join(format!("{blob_name}.incomplete"));
            // copy per-file progress into the overall one as it goes
            let r = std::thread::scope(|s| {
                let h = s.spawn(|| crate::runtime::download(&url, &tmp, f.sha256.as_deref(), &part));
                while !h.is_finished() {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    let d = part.lock().unwrap().done;
                    let mut p = progress.lock().unwrap();
                    p.done = before + d;
                    p.total = total;
                }
                h.join().unwrap_or_else(|_| Err("the download stopped".into()))
            });
            r?;
            std::fs::rename(&tmp, &blob).map_err(|e| e.to_string())?;
        }
        before += f.size;
        let at = snap.join(&f.name);
        if let Some(d) = at.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        link(&blob, &at).map_err(|e| format!("{}: {e}", at.display()))?;
    }
    std::fs::create_dir_all(root.join("refs")).map_err(|e| e.to_string())?;
    std::fs::write(root.join("refs").join("main"), &sha).map_err(|e| e.to_string())?;
    let mut p = progress.lock().unwrap();
    p.done = total;
    p.total = total;
    p.stage = format!("{repo} downloaded");
    Ok(snap)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listings_name_blobs_by_checksum() {
        let t = r#"{"sha": "e541b13", "siblings": [{"rfilename": "README.md", "blobId": "e2e70b5", "size": 6484},
            {"rfilename": "model.onnx", "blobId": "3934166", "size": 95325988, "lfs": {"sha256": "00ca8f10", "size": 95325988}}]}"#;
        let (sha, f) = parse_listing(t).unwrap();
        assert_eq!(sha, "e541b13");
        assert_eq!(f[0].sha256, None);
        assert_eq!(f[1].sha256.as_deref(), Some("00ca8f10"));
        assert_eq!(f[1].size, 95325988);
        #[cfg(unix)]
        assert_eq!(pathdiff(Path::new("/c/m/blobs/x"), Path::new("/c/m/snapshots/s/base")), PathBuf::from("../../../blobs/x"));
    }
}
