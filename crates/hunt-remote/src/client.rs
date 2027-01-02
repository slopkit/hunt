use std::io::Read;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};

use crate::wire::{Receipt, Upload};

/// A blocking client for one project on a hosted service.
pub struct Client {
    base: String,
    project: String,
    token: String,
    /// Built on first use: `reqwest::blocking` must not be set up on an async
    /// thread, and callers make clients there but send from `spawn_blocking`.
    http: std::sync::OnceLock<reqwest::blocking::Client>,
}

impl Client {
    pub fn new(url: &str, project: &str, token: &str) -> Self {
        Self {
            base: url.trim_end_matches('/').to_string(),
            project: project.to_string(),
            token: token.to_string(),
            http: std::sync::OnceLock::new(),
        }
    }

    /// From `[server]` in hunt.toml and the token environment variable.
    /// `Ok(None)` when no server is configured or the token is not set (the
    /// message says why, for the caller to print as a warning).
    pub fn from_config(config: &hunt_core::config::Config) -> Result<Option<Self>, String> {
        let Some(s) = &config.server else { return Ok(None) };
        match std::env::var(&s.token_env) {
            Ok(token) if !token.trim().is_empty() => Ok(Some(Self::new(&s.url, &s.project, token.trim()))),
            _ => Err(format!(
                "[server] is configured but ${} is not set; not using {}",
                s.token_env, s.url
            )),
        }
    }

    pub fn project_url(&self) -> String {
        format!("{}/p/{}", self.base, self.project)
    }

    /// A path the service returned (`/p/...`) as a full URL.
    pub fn absolute(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    fn media_url(&self, hash: &str) -> String {
        format!("{}/media/{hash}", self.project_url())
    }

    fn http(&self) -> &reqwest::blocking::Client {
        self.http.get_or_init(|| {
            http_client().expect("the HTTP client's TLS backend is available")
        })
    }

    fn auth(&self) -> String {
        format!("Bearer {}", self.token)
    }

    pub fn has_media(&self, hash: &str) -> Result<bool> {
        let r = self
            .http()
            .head(self.media_url(hash))
            .header("authorization", self.auth())
            .send()
            .context("cannot reach the hosted service")?;
        match r.status().as_u16() {
            200 => Ok(true),
            404 => Ok(false),
            s => bail!("HEAD media {hash}: HTTP {s}"),
        }
    }

    pub fn put_media(&self, hash: &str, bytes: &[u8]) -> Result<()> {
        let r = self
            .http()
            .put(self.media_url(hash))
            .header("authorization", self.auth())
            .header("content-type", "image/png")
            .body(bytes.to_vec())
            .send()
            .context("cannot reach the hosted service")?;
        if !r.status().is_success() {
            bail!("PUT media {hash}: HTTP {} {}", r.status().as_u16(), r.text().unwrap_or_default());
        }
        Ok(())
    }

    /// Stores a Scenario Video (MP4). Videos are the service's only copy,
    /// and it deletes them after its retention time.
    pub fn put_video(&self, hash: &str, bytes: Vec<u8>) -> Result<()> {
        let r = self
            .http()
            .put(format!("{}/videos/{hash}", self.project_url()))
            .header("authorization", self.auth())
            .header("content-type", "video/mp4")
            .body(bytes)
            .send()
            .context("cannot reach the hosted service")?;
        match r.status().as_u16() {
            200..=299 => Ok(()),
            404 | 405 => bail!("this hosted service does not store videos; it needs hunt 0.4.0 or newer"),
            s => bail!("PUT video {hash}: HTTP {s} {}", r.text().unwrap_or_default()),
        }
    }

    /// `Ok(None)` when the service does not have it.
    pub fn get_media(&self, hash: &str) -> Result<Option<Vec<u8>>> {
        let r = self
            .http()
            .get(self.media_url(hash))
            .header("authorization", self.auth())
            .send()
            .context("cannot reach the hosted service")?;
        match r.status().as_u16() {
            200 => Ok(Some(read_limited(r, 256 << 20)?)),
            404 => Ok(None),
            s => bail!("GET media {hash}: HTTP {s}"),
        }
    }

    pub fn upload_run(&self, upload: &Upload) -> Result<Receipt> {
        let body = serde_json::to_vec(upload)?;
        let url = format!("{}/runs/{}", self.project_url(), upload.run_id);
        let r = self
            .http()
            .put(url)
            .header("authorization", self.auth())
            .header("content-type", "application/json")
            .body(body)
            .send()
            .context("cannot reach the hosted service")?;
        if !r.status().is_success() {
            bail!("PUT run: HTTP {} {}", r.status().as_u16(), r.text().unwrap_or_default());
        }
        Ok(r.json()?)
    }
}

impl Client {
    /// GET a project path (`runs?branch=main`) as text. `Ok(None)` on 404.
    pub fn get_text(&self, path: &str) -> Result<Option<String>> {
        let url = format!("{}/{}", self.project_url(), path.trim_start_matches('/'));
        let r = self
            .http()
            .get(url)
            .header("authorization", self.auth())
            .send()
            .context("cannot reach the hosted service")?;
        match r.status().as_u16() {
            200 => Ok(Some(String::from_utf8(read_limited(r, 64 << 20)?)?)),
            404 => Ok(None),
            s => bail!("GET {path}: HTTP {s}"),
        }
    }
}

fn http_client() -> reqwest::Result<reqwest::blocking::Client> {
    crate::ensure_crypto_provider();
    // Status codes are answers, not errors (callers read them); 120 s
    // for a whole request; proxies from the environment.
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(120))
        .user_agent(concat!("hunt/", env!("CARGO_PKG_VERSION")))
        .build()
}

/// GET a public file, at most `limit` bytes. `started` runs when the answer
/// begins, with its size if the server names one. After a lost connection, a
/// timeout (30 s for each try), a 429 or a 5xx it tries again, once for each of
/// `waits`; `again` runs before such a wait. Blocking, like [`Client`]. Errors
/// leave the URL to the caller.
pub fn download(
    url: &str,
    limit: u64,
    waits: &[Duration],
    started: impl Fn(Option<u64>),
    again: impl Fn(&anyhow::Error, Duration),
) -> Result<Vec<u8>> {
    // Without the system's CA certificates there is no client, not even for HTTP.
    let http = http_client()?;
    let mut waits = waits.iter();
    loop {
        let (error, may_pass) = match http.get(url).timeout(Duration::from_secs(30)).send() {
            Ok(r) if r.status().as_u16() == 200 => {
                started(r.content_length());
                match read_limited(r, limit) {
                    Err(e) if e.is::<std::io::Error>() => (e, true),
                    done => return done,
                }
            }
            Ok(r) => {
                let status = r.status().as_u16();
                (anyhow!("HTTP {status}"), status == 429 || status >= 500)
            }
            Err(e) => {
                let may_pass = e.is_request() && !tls_refused(&e);
                (e.without_url().into(), may_pass)
            }
        };
        match waits.next() {
            Some(&wait) if may_pass => {
                again(&error, wait);
                std::thread::sleep(wait);
            }
            _ => return Err(error),
        }
    }
}

/// Whether `e` is a certificate or an answer that rustls does not accept. It
/// comes as `InvalidData`, inside other I/O errors whose `source()` skips it.
fn tls_refused(e: &reqwest::Error) -> bool {
    let mut next = std::error::Error::source(e);
    while let Some(e) = next {
        next = match e.downcast_ref::<std::io::Error>() {
            Some(io) if io.kind() == std::io::ErrorKind::InvalidData => return true,
            Some(io) => io.get_ref().map(|e| e as &dyn std::error::Error),
            None => e.source(),
        };
    }
    false
}

/// The body, refusing more than `limit` bytes.
fn read_limited(r: reqwest::blocking::Response, limit: u64) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    r.take(limit + 1).read_to_end(&mut out)?;
    if out.len() as u64 > limit {
        bail!("the response body is larger than request limit: {limit}");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A one-shot HTTP server: answers the first request with `reply` and
    /// hands back the request head it was sent.
    fn server_replying(reply: Vec<u8>) -> (String, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buf = [0u8; 4096];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&buf[..n]);
            }
            let _ = stream.write_all(&reply);
            String::from_utf8_lossy(&request).to_string()
        });
        (url, handle)
    }

    #[test]
    fn statuses_are_answers_not_errors() {
        let (url, server) = server_replying(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n".to_vec());
        let client = Client::new(&url, "shop", "secret");
        assert!(!client.has_media("abc").unwrap());
        let request = server.join().unwrap().to_ascii_lowercase();
        assert!(request.starts_with("head /p/shop/media/abc http/1.1\r\n"), "{request}");
        assert!(request.contains("\r\nauthorization: bearer secret\r\n"), "{request}");

        let (url, _) = server_replying(b"HTTP/1.1 500 Internal Server Error\r\ncontent-length: 4\r\n\r\nboom".to_vec());
        let err = Client::new(&url, "shop", "secret").put_media("abc", b"png").unwrap_err();
        assert_eq!(err.to_string(), "PUT media abc: HTTP 500 boom");
    }

    #[test]
    fn get_text_reads_the_body_and_maps_404() {
        let (url, _) = server_replying(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n[]".to_vec());
        assert_eq!(Client::new(&url, "shop", "t").get_text("/runs").unwrap().as_deref(), Some("[]"));
        let (url, _) = server_replying(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n".to_vec());
        assert_eq!(Client::new(&url, "shop", "t").get_text("runs").unwrap(), None);
    }

    #[test]
    fn bodies_over_the_limit_are_refused() {
        let (url, _) = server_replying(b"HTTP/1.1 200 OK\r\ncontent-length: 5\r\n\r\nhello".to_vec());
        let r = Client::new(&url, "shop", "t").http().get(&url).send().unwrap();
        let err = read_limited(r, 4).unwrap_err();
        assert_eq!(err.to_string(), "the response body is larger than request limit: 4");
    }

    /// Downloads from a server that gives `replies` in turn and then goes
    /// away: the result, and how many times it tried again (at most twice).
    fn downloading(scheme: &str, replies: &[&'static str]) -> (Result<Vec<u8>, String>, u32) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("{scheme}://{}", listener.local_addr().unwrap());
        let replies = replies.to_vec();
        std::thread::spawn(move || {
            for reply in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0u8; 4096]);
                let _ = write!(stream, "HTTP/1.1 {reply}");
            }
        });
        let again = std::cell::Cell::new(0);
        let waits = [Duration::from_millis(1); 2];
        let got = download(&url, 9, &waits, |_| {}, |_, _| again.set(again.get() + 1));
        (got.map_err(|e| format!("{e:#}")), again.get())
    }

    #[test]
    fn a_download_is_tried_again_when_the_fault_may_pass() {
        const OK: &str = "200 OK\r\nconnection: close\r\ncontent-length: 2\r\n\r\nok";
        const CUT: &str = "200 OK\r\nconnection: close\r\ncontent-length: 2\r\n\r\no";
        const BAD: &str = "502 Bad Gateway\r\nconnection: close\r\ncontent-length: 0\r\n\r\n";
        const MANY: &str = "429 Too Many Requests\r\nconnection: close\r\ncontent-length: 0\r\n\r\n";
        const NONE: &str = "404 Not Found\r\nconnection: close\r\ncontent-length: 0\r\n\r\n";
        const LONG: &str = "200 OK\r\nconnection: close\r\ncontent-length: 10\r\n\r\n0123456789";

        assert_eq!(downloading("http", &[BAD, MANY, OK]), (Ok(b"ok".to_vec()), 2));
        assert_eq!(downloading("http", &[CUT, OK]), (Ok(b"ok".to_vec()), 1));
        assert_eq!(downloading("http", &[BAD, BAD, BAD]), (Err("HTTP 502".into()), 2));
        let (got, again) = downloading("http", &[]);
        assert!(got.unwrap_err().contains("error sending request"));
        assert_eq!(again, 2, "nobody listens");

        assert_eq!(downloading("http", &[NONE]), (Err("HTTP 404".into()), 0));
        assert_eq!(downloading("http", &[LONG]).1, 0, "too long");
        // An answer that is no TLS fails like a certificate nobody vouches for.
        assert_eq!(downloading("https", &[OK]).1, 0);
    }

    /// Callers make clients on async threads and send from `spawn_blocking`.
    #[test]
    fn can_be_made_on_an_async_thread() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let (url, _) = server_replying(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok".to_vec());
        let text = runtime.block_on(async move {
            let client = Client::new(&url, "shop", "t");
            let (text, client) = tokio::task::spawn_blocking(move || (client.get_text("x").unwrap(), client))
                .await
                .unwrap();
            drop(client);
            text
        });
        assert_eq!(text.as_deref(), Some("ok"));
    }

    /// A real HTTPS request: ring as the provider, the OS trust store as the
    /// roots. `cargo test -p hunt-remote -- --ignored` (needs the network).
    #[test]
    #[ignore]
    fn reaches_the_public_hosted_service_over_https() {
        let client = Client::new("https://hunt-server.slopkit.dev", "hunt", "not-a-token");
        let err = client.get_text("runs").unwrap_err();
        assert!(err.to_string().contains("HTTP 401"), "{err:#}");
    }
}
