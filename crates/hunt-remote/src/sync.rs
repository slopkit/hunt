//! Glue between a local project and the hosted service.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use hunt_core::config::Config;
use hunt_core::snapshots::{IMAGE_PREFIX, sha256_hex};

use crate::client::Client;
use crate::wire::{ScreenUpload, TapeUpload, Upload, VideoUpload, is_hash};

/// Every image hash the committed `.snap` files refer to: the Baseline's media.
pub fn baseline_hashes(config: &Config) -> Result<BTreeSet<String>> {
    let features = config.features_path();
    let dir = if features.is_dir() {
        features
    } else {
        features.parent().unwrap_or(Path::new(".")).to_path_buf()
    };
    let pattern = dir.join("**/*.snap");
    let pattern = pattern.to_str().context("path is not UTF-8")?;
    let mut hashes = BTreeSet::new();
    for entry in glob::glob(pattern)? {
        let path = entry?;
        if path.components().any(|c| c.as_os_str() == "node_modules") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(entries) = hunt_core::snapshots::parse(&text) else {
            continue;
        };
        for value in entries.values() {
            if let Some(h) = value.trim().strip_prefix(IMAGE_PREFIX) {
                if is_hash(h) {
                    hashes.insert(h.to_string());
                }
            }
        }
    }
    Ok(hashes)
}

fn media_dir(config: &Config) -> PathBuf {
    config.root.join(&config.snapshots.media)
}

fn media_file(config: &Config, hash: &str) -> PathBuf {
    media_dir(config).join(format!("{hash}.png"))
}

#[derive(Debug, Default)]
pub struct FetchReport {
    pub fetched: usize,
    pub missing: Vec<String>,
}

/// Downloads Baseline images the local media store lacks, so screenshots can
/// be verified on this machine. Images the service lacks are reported, and
/// stay "unverified" in the run.
pub fn fetch_missing(config: &Config, client: &Client) -> Result<FetchReport> {
    let mut report = FetchReport::default();
    for hash in baseline_hashes(config)? {
        let path = media_file(config, &hash);
        if path.is_file() {
            continue;
        }
        match client.get_media(&hash)? {
            Some(bytes) => {
                if sha256_hex(&bytes) != hash {
                    bail!("the service sent the wrong bytes for media {hash}");
                }
                std::fs::create_dir_all(media_dir(config))?;
                // Write then rename, so a parallel run never reads half a file.
                let tmp = path.with_extension("png.part");
                std::fs::write(&tmp, &bytes)?;
                std::fs::rename(&tmp, &path)?;
                report.fetched += 1;
            }
            None => report.missing.push(hash),
        }
    }
    Ok(report)
}

/// Uploads every Baseline image that exists locally and that the service does
/// not have. Returns how many were sent.
pub fn push_baseline_media(config: &Config, client: &Client) -> Result<usize> {
    let mut sent = 0;
    for hash in baseline_hashes(config)? {
        if push_one(client, &hash, &media_file(config, &hash))? {
            sent += 1;
        }
    }
    Ok(sent)
}

fn push_one(client: &Client, hash: &str, path: &Path) -> Result<bool> {
    if !path.is_file() || client.has_media(hash)? {
        return Ok(false);
    }
    client.put_media(hash, &std::fs::read(path)?)?;
    Ok(true)
}

/// The run's list of Scenario Videos, next to `screens.json`.
const VIDEOS_FILE: &str = "videos.json";

/// Sends Scenario Videos to the service and notes them in the run's artifacts, so
/// `hunt upload` can name them. The files stay where they are: deleting them
/// is up to the caller. Returns how many were sent.
pub fn push_videos(
    client: &Client,
    artifacts: &Path,
    videos: &[(String, PathBuf)],
) -> Result<usize> {
    let mut sent = Vec::new();
    let mut result = Ok(());
    for (scenario_id, path) in videos {
        let bytes =
            std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
        let hash = sha256_hex(&bytes);
        if let Err(e) = client.put_video(&hash, bytes) {
            result = Err(e);
            break;
        }
        sent.push(VideoUpload {
            scenario_id: scenario_id.clone(),
            hash,
        });
    }
    if !sent.is_empty() {
        std::fs::create_dir_all(artifacts)?;
        std::fs::write(
            artifacts.join(VIDEOS_FILE),
            serde_json::to_vec_pretty(&sent)?,
        )?;
    }
    result.map(|()| sent.len())
}

/// The newest run directory in the artifacts directory that has something to
/// upload.
pub fn latest_run(config: &Config) -> Result<String> {
    let dir = config.root.join(&config.artifacts);
    let mut best: Option<(std::time::SystemTime, String)> = None;
    for entry in std::fs::read_dir(&dir).with_context(|| format!("no runs in {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        if !path.join("screens.json").is_file()
            && !path.join("messages.ndjson").is_file()
            && !has_tapes(&path)
        {
            continue;
        }
        let modified = entry.metadata()?.modified()?;
        if best.as_ref().is_none_or(|(t, _)| modified > *t) {
            best = Some((modified, entry.file_name().to_string_lossy().into_owned()));
        }
    }
    best.map(|(_, id)| id).with_context(|| {
        format!(
            "no run with screens.json, messages.ndjson or Tapes in {}",
            dir.display()
        )
    })
}

/// The `result.json` of every Tape run under a run directory: `tapes/<tape>/`
/// from `hunt tape run`, `<scenario>/tapes/<step>-<tape>/` from Steps.
fn tape_results(dir: &Path) -> Vec<PathBuf> {
    let Some(base) = dir.to_str() else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = ["tapes/*/result.json", "*/tapes/*/result.json"]
        .iter()
        .filter_map(|p| glob::glob(&format!("{}/{p}", glob::Pattern::escape(base))).ok())
        .flatten()
        .flatten()
        .collect();
    found.sort();
    found
}

fn has_tapes(dir: &Path) -> bool {
    !tape_results(dir).is_empty()
}

/// Reads the Tape runs under `dir` into uploads, adding each Recording to
/// `media`.
fn tape_uploads(dir: &Path, media: &mut Vec<(String, PathBuf)>) -> Result<Vec<TapeUpload>> {
    let mut tapes = Vec::new();
    for result in tape_results(dir) {
        let run: hunt_terminal::TapeRun = serde_json::from_slice(&std::fs::read(&result)?)
            .with_context(|| format!("invalid {}", result.display()))?;
        let tape_dir = result.parent().unwrap_or(dir);
        let key = tape_dir
            .strip_prefix(dir)
            .unwrap_or(tape_dir)
            .to_string_lossy()
            .replace('\\', "/");
        // The recorded path may be from another machine (a CI artifact);
        // the file sits next to result.json either way.
        let cast_file = run
            .cast
            .as_ref()
            .and_then(|c| c.file_name())
            .map(|n| tape_dir.join(n))
            .filter(|p| p.is_file());
        let cast = match cast_file {
            Some(path) => {
                let h = sha256_hex(&std::fs::read(&path)?);
                media.push((h.clone(), path));
                Some(h)
            }
            None => None,
        };
        tapes.push(TapeUpload {
            key,
            name: run.name,
            tape: run.tape.to_string_lossy().into_owned(),
            passed: run.passed,
            error: run.error,
            duration_ms: run.duration_ms,
            commands: run.commands,
            expectations: run.expectations,
            cast,
        });
    }
    Ok(tapes)
}

pub struct RunFiles {
    pub upload: Upload,
    /// Screenshots to store: hash and file.
    pub media: Vec<(String, PathBuf)>,
}

pub struct RunMeta {
    pub branch: Option<String>,
    pub commit: Option<String>,
    pub environment: Option<String>,
    pub messages: Option<PathBuf>,
    pub map: Option<PathBuf>,
}

/// Reads a run's artifacts into an upload.
pub fn build_upload(config: &Config, run_id: &str, meta: RunMeta) -> Result<RunFiles> {
    let dir = config.root.join(&config.artifacts).join(run_id);
    if !dir.is_dir() {
        bail!(
            "no run {run_id} in {}",
            dir.parent().unwrap_or(&dir).display()
        );
    }
    read_run(config, run_id, meta)
}

/// The same for a run that may have left nothing but `meta.messages`: one
/// without a browser has no Screens and so no directory.
pub fn read_run(config: &Config, run_id: &str, meta: RunMeta) -> Result<RunFiles> {
    let dir = config.root.join(&config.artifacts).join(run_id);
    let mut screens = Vec::new();
    let mut media = Vec::new();
    let screens_file = dir.join("screens.json");
    if screens_file.is_file() {
        let raw: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(&screens_file)?)
            .with_context(|| format!("invalid {}", screens_file.display()))?;
        for r in raw {
            let text = |k: &str| r.get(k).and_then(|v| v.as_str()).map(String::from);
            let mut hash = None;
            if let Some(path) = text("screenshot")
                .map(PathBuf::from)
                .filter(|p| p.is_file())
            {
                let h = sha256_hex(&std::fs::read(&path)?);
                media.push((h.clone(), path));
                hash = Some(h);
            }
            screens.push(ScreenUpload {
                scenario_id: text("scenario_id")
                    .context("screens.json entry without scenario_id")?,
                step: r.get("step").and_then(|v| v.as_u64()).unwrap_or(0) as usize,
                screen: text("screen").context("screens.json entry without screen")?,
                state: text("state"),
                outcome: text("outcome"),
                hash,
            });
        }
    }
    let messages_path = meta.messages.unwrap_or_else(|| dir.join("messages.ndjson"));
    let messages = std::fs::read_to_string(&messages_path).ok();
    let map_path = meta.map.unwrap_or_else(|| dir.join("map.json"));
    let map = match std::fs::read(&map_path) {
        Ok(bytes) => Some(
            serde_json::from_slice(&bytes)
                .with_context(|| format!("invalid {}", map_path.display()))?,
        ),
        Err(_) => None,
    };
    let videos_path = dir.join(VIDEOS_FILE);
    let videos: Vec<VideoUpload> = match std::fs::read(&videos_path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| format!("invalid {}", videos_path.display()))?,
        Err(_) => Vec::new(),
    };
    let tapes = tape_uploads(&dir, &mut media)?;
    let (git_branch, git_commit) = git_info(&config.root);
    Ok(RunFiles {
        upload: Upload {
            run_id: run_id.to_string(),
            branch: meta
                .branch
                .or(git_branch)
                .unwrap_or_else(|| "unknown".into()),
            commit: meta
                .commit
                .or(git_commit)
                .unwrap_or_else(|| "unknown".into()),
            environment: meta.environment,
            messages,
            screens,
            videos,
            map,
            tapes,
        },
        media,
    })
}

/// Branch and commit from CI variables, else from git.
fn git_info(root: &Path) -> (Option<String>, Option<String>) {
    let env = |names: &[&str]| {
        names
            .iter()
            .find_map(|n| std::env::var(n).ok().filter(|v| !v.is_empty()))
    };
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty() && s != "HEAD")
    };
    (
        env(&["CI_COMMIT_REF_NAME", "GITHUB_REF_NAME", "PILE_BRANCH"])
            .or_else(|| git(&["rev-parse", "--abbrev-ref", "HEAD"])),
        env(&["CI_COMMIT_SHA", "GITHUB_SHA", "PILE_COMMIT"])
            .or_else(|| git(&["rev-parse", "HEAD"])),
    )
}

/// Stores the run's screenshots and Baseline media, then the run itself.
pub fn upload(
    client: &Client,
    files: &RunFiles,
    config: &Config,
) -> Result<(crate::wire::Receipt, usize)> {
    let mut sent = 0;
    let mut seen = BTreeSet::new();
    for (hash, path) in &files.media {
        if seen.insert(hash.clone()) && push_one(client, hash, path)? {
            sent += 1;
        }
    }
    sent += push_baseline_media(config, client)?;
    Ok((client.upload_run(&files.upload)?, sent))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(name: &str) -> (PathBuf, Config) {
        let dir =
            std::env::temp_dir().join(format!("hunt-remote-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("features/__snapshots__")).unwrap();
        std::fs::write(
            dir.join("hunt.toml"),
            "[server]\nurl = \"http://localhost:1\"\nproject = \"p\"\ntoken_env = \"HUNT_TEST_NO_SUCH_TOKEN\"\n",
        )
        .unwrap();
        let hash = "ab".repeat(32);
        std::fs::write(
            dir.join("features/__snapshots__/a.feature.snap"),
            format!("// Hunt Snapshot v1\n\nexports[`S › screen home`] = `\nimage sha256:{hash}\n`;\n\nexports[`S › data`] = `\n{{}}\n`;\n"),
        )
        .unwrap();
        let config = Config::read(&dir.join("hunt.toml")).unwrap();
        (dir, config)
    }

    #[test]
    fn finds_the_images_the_snap_files_refer_to() {
        let (dir, config) = project("hashes");
        let hashes = baseline_hashes(&config).unwrap();
        assert_eq!(hashes.into_iter().collect::<Vec<_>>(), ["ab".repeat(32)]);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn no_token_means_no_client_and_a_warning() {
        let (dir, config) = project("token");
        let warning = Client::from_config(&config).err().expect("a warning");
        assert!(warning.contains("HUNT_TEST_NO_SUCH_TOKEN"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn builds_an_upload_from_a_run_directory() {
        let (dir, config) = project("upload");
        let run = dir.join(".hunt/runs/r1");
        std::fs::create_dir_all(&run).unwrap();
        let shot = run.join("home.png");
        std::fs::write(&shot, b"pixels").unwrap();
        std::fs::write(
            run.join("screens.json"),
            serde_json::json!([
                {"scenario_id": "/x/features/a.feature:3", "step": 1, "screen": "home", "state": null, "screenshot": shot, "outcome": "written"},
                {"scenario_id": "/x/features/a.feature:3", "step": 2, "screen": "gone", "state": "empty", "screenshot": null, "outcome": null},
            ])
            .to_string(),
        )
        .unwrap();
        std::fs::write(run.join("map.json"), r#"{"nodes":[]}"#).unwrap();
        std::fs::write(
            run.join("videos.json"),
            r#"[{"scenario_id":"/x/features/a.feature:3","hash":"h"}]"#,
        )
        .unwrap();
        let meta = RunMeta {
            branch: Some("main".into()),
            commit: Some("abc".into()),
            environment: None,
            messages: None,
            map: None,
        };
        let files = build_upload(&config, "r1", meta).unwrap();
        assert_eq!(files.upload.screens.len(), 2);
        assert_eq!(
            files.upload.screens[0].hash.as_deref(),
            Some(sha256_hex(b"pixels").as_str())
        );
        assert_eq!(files.upload.screens[1].hash, None);
        assert!(files.upload.messages.is_none());
        assert!(
            files.upload.map.is_some(),
            "map.json is picked up when present"
        );
        assert_eq!(files.upload.videos[0].hash, "h");
        assert_eq!(files.media.len(), 1);
        assert_eq!(latest_run(&config).unwrap(), "r1");
        std::fs::remove_dir_all(dir).ok();
    }
}
