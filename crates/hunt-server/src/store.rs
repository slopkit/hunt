//! The file store: media by content hash and runs, per project, under one
//! data directory.
//!
//! ```text
//! <data>/projects/<project>/media/<sha256>.png
//! <data>/projects/<project>/videos/<sha256>.mp4
//! <data>/projects/<project>/runs/<run id>/{run.json,messages.ndjson,map.json}
//! ```
//!
//! Media is only ever added, because a Baseline may name it. Videos are not
//! part of any Baseline and are deleted after a retention time.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

use crate::model::RunRecord;

pub struct Store {
    root: PathBuf,
    /// Run records by project, newest upload first; loaded on first use.
    cache: Mutex<HashMap<String, Vec<Arc<RunRecord>>>>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl Store {
    pub fn open(root: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(root.join("projects"))
            .with_context(|| format!("cannot create {}", root.display()))?;
        Ok(Self {
            root,
            cache: Mutex::new(HashMap::new()),
        })
    }

    fn project_dir(&self, project: &str) -> PathBuf {
        self.root.join("projects").join(project)
    }

    pub fn media_path(&self, project: &str, hash: &str) -> PathBuf {
        self.project_dir(project)
            .join("media")
            .join(format!("{hash}.png"))
    }

    fn run_dir(&self, project: &str, id: &str) -> PathBuf {
        self.project_dir(project).join("runs").join(id)
    }

    pub fn has_media(&self, project: &str, hash: &str) -> bool {
        self.media_path(project, hash).is_file()
    }

    pub fn read_media(&self, project: &str, hash: &str) -> Option<Vec<u8>> {
        std::fs::read(self.media_path(project, hash)).ok()
    }

    /// Stores `bytes` under `hash` (which the caller has checked).
    pub fn put_media(&self, project: &str, hash: &str, bytes: &[u8]) -> Result<()> {
        let path = self.media_path(project, hash);
        if path.is_file() {
            return Ok(());
        }
        write_atomic(&path, bytes)
    }

    pub fn video_path(&self, project: &str, hash: &str) -> PathBuf {
        self.project_dir(project)
            .join("videos")
            .join(format!("{hash}.mp4"))
    }

    /// Stores a video under `hash` (which the caller has checked). Storing it
    /// again starts its retention time over.
    pub fn put_video(&self, project: &str, hash: &str, bytes: &[u8]) -> Result<()> {
        write_atomic(&self.video_path(project, hash), bytes)
    }

    /// Deletes the project's videos stored longer than `keep` ago.
    pub fn prune_videos(&self, project: &str, keep: Duration) -> usize {
        let Ok(entries) = std::fs::read_dir(self.project_dir(project).join("videos")) else {
            return 0;
        };
        entries
            .flatten()
            .filter(|e| {
                let age = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok());
                age.is_some_and(|a| a > keep) && std::fs::remove_file(e.path()).is_ok()
            })
            .count()
    }

    pub fn put_run(
        &self,
        run: RunRecord,
        messages: Option<&str>,
        map: Option<&serde_json::Value>,
    ) -> Result<Arc<RunRecord>> {
        let dir = self.run_dir(&run.project, &run.id);
        std::fs::create_dir_all(&dir)?;
        match messages {
            Some(m) => write_atomic(&dir.join("messages.ndjson"), m.as_bytes())?,
            None => {
                let _ = std::fs::remove_file(dir.join("messages.ndjson"));
            }
        }
        match map {
            Some(m) => write_atomic(&dir.join("map.json"), &serde_json::to_vec(m)?)?,
            None => {
                let _ = std::fs::remove_file(dir.join("map.json"));
            }
        }
        write_atomic(&dir.join("run.json"), &serde_json::to_vec_pretty(&run)?)?;
        let run = Arc::new(run);
        let mut cache = self.cache.lock().unwrap();
        let runs = cache
            .entry(run.project.clone())
            .or_insert_with(|| self.load(&run.project));
        runs.retain(|r| r.id != run.id);
        runs.push(run.clone());
        runs.sort_by(|a, b| {
            b.uploaded_at_ms
                .cmp(&a.uploaded_at_ms)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(run)
    }

    fn load(&self, project: &str) -> Vec<Arc<RunRecord>> {
        let mut runs = Vec::new();
        if let Ok(entries) = std::fs::read_dir(self.project_dir(project).join("runs")) {
            for e in entries.flatten() {
                if let Ok(bytes) = std::fs::read(e.path().join("run.json")) {
                    if let Ok(run) = serde_json::from_slice::<RunRecord>(&bytes) {
                        runs.push(Arc::new(run));
                    }
                }
            }
        }
        runs.sort_by(|a, b| {
            b.uploaded_at_ms
                .cmp(&a.uploaded_at_ms)
                .then_with(|| a.id.cmp(&b.id))
        });
        runs
    }

    /// All runs of a project, newest upload first.
    pub fn runs(&self, project: &str) -> Vec<Arc<RunRecord>> {
        let mut cache = self.cache.lock().unwrap();
        cache
            .entry(project.to_string())
            .or_insert_with(|| self.load(project))
            .clone()
    }

    pub fn run(&self, project: &str, id: &str) -> Option<Arc<RunRecord>> {
        self.runs(project).into_iter().find(|r| r.id == id)
    }

    /// The Mapping Run's `map.json` as uploaded.
    pub fn read_run_map(&self, project: &str, id: &str) -> Option<Vec<u8>> {
        std::fs::read(self.run_dir(project, id).join("map.json")).ok()
    }

    /// Its Screens and the ways between them. What each Step covered is many megabytes, and not read.
    pub fn read_run_graph(&self, project: &str, id: &str) -> Option<serde_json::Value> {
        #[derive(serde::Deserialize)]
        struct Graph {
            #[serde(default)]
            nodes: serde_json::Value,
            #[serde(default)]
            edges: serde_json::Value,
        }
        let Graph { nodes, edges } =
            serde_json::from_slice(&self.read_run_map(project, id)?).ok()?;
        Some(serde_json::json!({ "nodes": nodes, "edges": edges }))
    }
}

fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().context("no parent directory")?;
    std::fs::create_dir_all(dir)?;
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let tmp = dir.join(format!(
        ".tmp-{}-{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Status;

    fn run(id: &str, at: u64) -> RunRecord {
        RunRecord {
            id: id.into(),
            project: "p".into(),
            branch: "main".into(),
            commit: "c".into(),
            environment: None,
            uploaded_at_ms: at,
            scenarios: vec![],
            screens: vec![],
            videos: vec![],
            tapes: vec![],
            has_messages: false,
            has_map: false,
        }
    }

    #[test]
    fn old_videos_are_pruned_and_media_is_not() {
        let dir = std::env::temp_dir().join(format!("hunt-store-video-{}", std::process::id()));
        let store = Store::open(dir.clone()).unwrap();
        store.put_media("p", "m", b"png").unwrap();
        store.put_video("p", "old", b"mp4").unwrap();
        store.put_video("p", "new", b"mp4").unwrap();
        let old = std::fs::File::options()
            .write(true)
            .open(store.video_path("p", "old"))
            .unwrap();
        old.set_modified(std::time::SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
        assert_eq!(store.prune_videos("p", Duration::from_secs(60)), 1);
        assert!(!store.video_path("p", "old").exists());
        assert!(store.video_path("p", "new").exists());
        assert!(store.has_media("p", "m"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn media_and_runs_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("hunt-store-{}", std::process::id()));
        let store = Store::open(dir.clone()).unwrap();
        let bytes = b"png-ish";
        let hash = sha256_hex(bytes);
        assert!(!store.has_media("p", &hash));
        store.put_media("p", &hash, bytes).unwrap();
        assert!(store.has_media("p", &hash));
        assert!(!store.has_media("q", &hash), "media is per project");
        store.put_run(run("a", 1), Some("{}"), None).unwrap();
        store
            .put_run(run("b", 2), None, Some(&serde_json::json!({"nodes": []})))
            .unwrap();
        store.put_run(run("a", 3), None, None).unwrap(); // replaced
        let reopened = Store::open(dir.clone()).unwrap();
        let ids: Vec<_> = reopened.runs("p").iter().map(|r| r.id.clone()).collect();
        assert_eq!(ids, ["a", "b"]);
        assert!(reopened.read_run_map("p", "b").is_some());
        assert_eq!(reopened.run("p", "a").unwrap().status(), Status::Unknown);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
