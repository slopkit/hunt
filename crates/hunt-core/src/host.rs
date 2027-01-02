//! Spawning and talking to a Step Host.

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, mpsc, oneshot};

use crate::protocol::{InitializeResult, Message, PROTOCOL_VERSION, RpcError};

/// Answers requests the Step Host sends to the core (browser, snapshots, ...).
pub trait CoreServices: Send + Sync + 'static {
    fn handle(
        &self,
        method: &str,
        params: Value,
    ) -> impl std::future::Future<Output = Result<Value, RpcError>> + Send;
}

/// Services available before any browser or snapshot support exists.
pub struct BasicServices;

impl CoreServices for BasicServices {
    async fn handle(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        match method {
            "log" => {
                let msg = params.get("message").and_then(Value::as_str).unwrap_or("");
                eprintln!("  │ {msg}");
                Ok(Value::Null)
            }
            other => Err(RpcError {
                code: RpcError::METHOD_NOT_FOUND,
                message: format!("hunt core does not provide {other:?} yet"),
                data: None,
            }),
        }
    }
}

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>>;

pub struct StepHost {
    child: Child,
    out: mpsc::UnboundedSender<Message>,
    pending: Pending,
    next_id: AtomicU64,
    pub info: InitializeResult,
}

impl StepHost {
    /// Starts `command` (e.g. `["node", ".../host.js"]`) in `cwd` and
    /// initializes it with the given step files.
    pub async fn start<S: CoreServices>(
        command: &[String],
        cwd: &Path,
        step_files: &[std::path::PathBuf],
        env: &[(String, String)],
        services: Arc<S>,
    ) -> Result<Self> {
        let (program, args) = command
            .split_first()
            .ok_or_else(|| anyhow!("empty Step Host command"))?;
        let mut child = Command::new(program)
            .args(args)
            .current_dir(cwd)
            .envs(env.iter().cloned())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("cannot start Step Host {command:?}"))?;

        let mut stdin = child.stdin.take().context("no stdin")?;
        let stdout = child.stdout.take().context("no stdout")?;
        let (out, mut out_rx) = mpsc::unbounded_channel::<Message>();
        let pending: Pending = Arc::default();

        tokio::spawn(async move {
            while let Some(msg) = out_rx.recv().await {
                let mut line = serde_json::to_vec(&msg).expect("serializable");
                line.push(b'\n');
                if stdin.write_all(&line).await.is_err() || stdin.flush().await.is_err() {
                    break;
                }
            }
        });

        let reader_pending = pending.clone();
        let reply = out.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(msg) = serde_json::from_str::<Message>(&line) else {
                    eprintln!("hunt: Step Host wrote a non-protocol line to stdout: {line}");
                    continue;
                };
                match (&msg.method, &msg.id) {
                    // Request or notification from the host.
                    // Notifications are handled in order, before any later
                    // response, so a Step's `log` lines are in before it ends.
                    (Some(method), None) => {
                        let params = msg.params.unwrap_or(Value::Null);
                        let _ = services.handle(method, params).await;
                    }
                    (Some(method), id) => {
                        let services = services.clone();
                        let reply = reply.clone();
                        let method = method.clone();
                        let id = id.clone();
                        let params = msg.params.unwrap_or(Value::Null);
                        tokio::spawn(async move {
                            let result = services.handle(&method, params).await;
                            if let Some(id) = id {
                                let _ = reply.send(Message::response(id, result));
                            }
                        });
                    }
                    // Response to one of our requests.
                    (None, Some(id)) => {
                        let Some(id) = id.as_u64() else { continue };
                        if let Some(tx) = reader_pending.lock().await.remove(&id) {
                            let _ = tx.send(match msg.error {
                                // What a hook threw. Its own words say it best.
                                Some(e) if e.code == RpcError::INTERNAL => Err(anyhow!(e.message)),
                                Some(e) => {
                                    Err(anyhow!("Step Host error {}: {}", e.code, e.message))
                                }
                                None => Ok(msg.result.unwrap_or(Value::Null)),
                            });
                        }
                    }
                    (None, None) => {}
                }
            }
            // Host exited: fail everything still waiting.
            for (_, tx) in reader_pending.lock().await.drain() {
                let _ = tx.send(Err(anyhow!("Step Host exited")));
            }
        });

        let mut host = StepHost {
            child,
            out,
            pending,
            next_id: AtomicU64::new(1),
            info: InitializeResult {
                protocol_version: String::new(),
                runtime: String::new(),
                definitions: Vec::new(),
            },
        };

        let files: Vec<String> = step_files.iter().map(|p| p.display().to_string()).collect();
        let init = host
            .request(
                "initialize",
                json!({ "protocolVersion": PROTOCOL_VERSION, "stepFiles": files }),
                Duration::from_secs(60),
            )
            .await
            .context("Step Host failed to initialize")?;
        let info: InitializeResult =
            serde_json::from_value(init).context("bad initialize result")?;
        if major(&info.protocol_version) != major(PROTOCOL_VERSION) {
            bail!(
                "Step Host speaks protocol {} but hunt speaks {}",
                info.protocol_version,
                PROTOCOL_VERSION
            );
        }
        host.info = info;
        Ok(host)
    }

    pub async fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        self.out
            .send(Message::request(id, method, params))
            .map_err(|_| anyhow!("Step Host is not running"))?;
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(anyhow!("Step Host dropped request {method}")),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                Err(anyhow!("{method} timed out after {timeout:?}"))
            }
        }
    }

    pub async fn shutdown(mut self) -> Result<()> {
        let _ = self
            .request("shutdown", Value::Null, Duration::from_secs(5))
            .await;
        match tokio::time::timeout(Duration::from_secs(5), self.child.wait()).await {
            Ok(_) => Ok(()),
            Err(_) => {
                self.child.kill().await.ok();
                Ok(())
            }
        }
    }
}

fn major(v: &str) -> &str {
    v.split('.').next().unwrap_or(v)
}
