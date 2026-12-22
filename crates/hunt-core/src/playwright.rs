//! The Playwright Browser Adapter: a Node.js process that runs
//! `playwright_adapter.mjs` with the project's own Playwright. One process
//! serves the run; every Scenario gets its own browser context. Requests and
//! answers are JSON, one per line, in agent-browser's command vocabulary.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, oneshot};

use crate::browser::BrowserConfig;

const ADAPTER: &str = include_str!("playwright_adapter.mjs");

type Answer = oneshot::Sender<Result<Value, String>>;
type Waiting = Arc<StdMutex<HashMap<u64, Answer>>>;

fn lock(waiting: &Waiting) -> std::sync::MutexGuard<'_, HashMap<u64, Answer>> {
    // The map is whole after every change, so a panic elsewhere cannot spoil it.
    waiting
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct Process {
    stdin: ChildStdin,
    next: u64,
    waiting: Waiting,
    /// Killed when dropped, which closes its browsers.
    _child: Child,
}

pub struct Playwright {
    command: Vec<String>,
    options: Value,
    root: PathBuf,
    process: Mutex<Option<Process>>,
}

impl Playwright {
    pub fn new(config: &BrowserConfig, root: &Path) -> Self {
        Playwright {
            command: config.command(),
            options: json!({
                "root": root,
                "engine": config.engine.unwrap_or_default().name(),
                "args": config.args,
            }),
            root: root.to_path_buf(),
            process: Mutex::new(None),
        }
    }

    fn start(&self) -> Result<Process, String> {
        let (program, base) = self.command.split_first().ok_or("empty browser command")?;
        let mut child = Command::new(program)
            .args(base)
            .args(["--input-type=module", "-e", ADAPTER, "--"])
            .arg(self.options.to_string())
            .current_dir(&self.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("cannot run {program} for Playwright: {e}"))?;
        let stdin = child.stdin.take().ok_or("no stdin")?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let waiting = Waiting::default();
        let answers = waiting.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(answer) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let id = answer.get("id").and_then(Value::as_u64).unwrap_or(0);
                if let Some(done) = lock(&answers).remove(&id) {
                    let _ = done.send(match answer.get("error").and_then(Value::as_str) {
                        Some(e) => Err(e.to_string()),
                        None => Ok(answer.get("data").cloned().unwrap_or(Value::Null)),
                    });
                }
            }
            // Dropping the senders fails every call that still waits.
            lock(&answers).clear();
        });
        Ok(Process {
            stdin,
            next: 0,
            waiting,
            _child: child,
        })
    }

    /// Runs one command in `session` and returns its data.
    pub async fn exec(&self, session: &str, args: &[String]) -> Result<Value, String> {
        let gone = "the Playwright Adapter stopped (its output is above)";
        let answer = {
            let mut guard = self.process.lock().await;
            if guard.is_none() {
                *guard = Some(self.start()?);
            }
            let process = guard.as_mut().ok_or(gone)?;
            process.next += 1;
            let (done, answer) = oneshot::channel();
            lock(&process.waiting).insert(process.next, done);
            let line =
                json!({ "id": process.next, "session": session, "args": args }).to_string() + "\n";
            if process.stdin.write_all(line.as_bytes()).await.is_err() {
                *guard = None;
                return Err(gone.into());
            }
            answer
        };
        answer.await.map_err(|_| gone.to_string())?
    }
}
