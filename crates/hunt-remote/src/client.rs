use anyhow::{Context, Result, bail};

use crate::wire::{Receipt, Upload};

/// A blocking client for one project on a hosted service.
pub struct Client {
    base: String,
    project: String,
    token: String,
    agent: ureq::Agent,
}

impl Client {
    pub fn new(url: &str, project: &str, token: &str) -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(std::time::Duration::from_secs(120)))
            .build()
            .into();
        Self {
            base: url.trim_end_matches('/').to_string(),
            project: project.to_string(),
            token: token.to_string(),
            agent,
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

    fn auth(&self) -> String {
        format!("Bearer {}", self.token)
    }

    pub fn has_media(&self, hash: &str) -> Result<bool> {
        let r = self
            .agent
            .head(&self.media_url(hash))
            .header("authorization", self.auth())
            .call()
            .context("cannot reach the hosted service")?;
        match r.status().as_u16() {
            200 => Ok(true),
            404 => Ok(false),
            s => bail!("HEAD media {hash}: HTTP {s}"),
        }
    }

    pub fn put_media(&self, hash: &str, bytes: &[u8]) -> Result<()> {
        let mut r = self
            .agent
            .put(&self.media_url(hash))
            .header("authorization", self.auth())
            .header("content-type", "image/png")
            .send(bytes)
            .context("cannot reach the hosted service")?;
        if !r.status().is_success() {
            bail!("PUT media {hash}: HTTP {} {}", r.status().as_u16(), r.body_mut().read_to_string().unwrap_or_default());
        }
        Ok(())
    }

    /// `Ok(None)` when the service does not have it.
    pub fn get_media(&self, hash: &str) -> Result<Option<Vec<u8>>> {
        let mut r = self
            .agent
            .get(&self.media_url(hash))
            .header("authorization", self.auth())
            .call()
            .context("cannot reach the hosted service")?;
        match r.status().as_u16() {
            200 => Ok(Some(r.body_mut().with_config().limit(256 << 20).read_to_vec()?)),
            404 => Ok(None),
            s => bail!("GET media {hash}: HTTP {s}"),
        }
    }

    pub fn upload_run(&self, upload: &Upload) -> Result<Receipt> {
        let body = serde_json::to_vec(upload)?;
        let url = format!("{}/runs/{}", self.project_url(), upload.run_id);
        let mut r = self
            .agent
            .put(&url)
            .header("authorization", self.auth())
            .header("content-type", "application/json")
            .send(&body[..])
            .context("cannot reach the hosted service")?;
        if !r.status().is_success() {
            bail!("PUT run: HTTP {} {}", r.status().as_u16(), r.body_mut().read_to_string().unwrap_or_default());
        }
        Ok(r.body_mut().read_json()?)
    }
}

impl Client {
    /// GET a project path (`runs?branch=main`) as text. `Ok(None)` on 404.
    pub fn get_text(&self, path: &str) -> Result<Option<String>> {
        let url = format!("{}/{}", self.project_url(), path.trim_start_matches('/'));
        let mut r = self
            .agent
            .get(&url)
            .header("authorization", self.auth())
            .call()
            .context("cannot reach the hosted service")?;
        match r.status().as_u16() {
            200 => Ok(Some(r.body_mut().with_config().limit(64 << 20).read_to_string()?)),
            404 => Ok(None),
            s => bail!("GET {path}: HTTP {s}"),
        }
    }
}
