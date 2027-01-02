//! The Hunt hosted service. One binary, a data directory, no database.
//! Routes (everything but `/healthz` and the list of projects at `/` is under
//! `/p/{project}`), see `docs/hosted.md`:
//!
//! - `PUT|GET|HEAD /media/{sha256}`: content-addressed screenshots
//! - `PUT|GET|HEAD /videos/{sha256}`: Scenario Videos, deleted after `--video-days`
//! - `PUT /runs/{id}`, `GET /runs`, `GET /runs/{id}` (page), `GET /runs/{id}/run.json`
//! - `GET /map`, `GET /map.json`: the Experience Map of the main branch
//! - `GET /runs/{id}/overview.svg|png`: the Run Overview image
//! - `GET /runs/{id}/tapes/{n}` and `.../compare`: a Tape and its Recording against main's
//!
//! Topcoat serves the pages (`html`) and the bundled assets; the JSON and
//! media API are axum handlers mounted as Topcoat routes.

pub mod assets;
pub mod html;
pub mod map;
pub mod model;
pub mod overview;
pub mod store;
pub mod triage;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Json, Router};
use hunt_remote::wire::{Receipt, Upload, is_hash, is_name};
use sha2::{Digest, Sha256};
use topcoat::asset::{AssetBundle, RouterBuilderAssetExt};
use topcoat::router::{Method, tower::TowerRoute};

use crate::store::{Store, now_ms, sha256_hex};

#[derive(clap::Args, Debug, Clone)]
pub struct ServeArgs {
    /// Address to listen on (port 0 picks a free one).
    #[arg(long, env = "HUNT_SERVER_LISTEN", default_value = "127.0.0.1:7430")]
    pub listen: SocketAddr,
    /// Where media and runs are stored.
    #[arg(long, env = "HUNT_SERVER_DATA", default_value = "hunt-data")]
    pub data: PathBuf,
    /// A project and its token, `NAME=TOKEN`. The token reads and writes.
    #[arg(
        long = "project",
        env = "HUNT_SERVER_PROJECTS",
        value_delimiter = ',',
        value_name = "NAME=TOKEN"
    )]
    pub projects: Vec<String>,
    /// A token that may only read the project, `NAME=TOKEN`, for people who
    /// browse the Experience Map.
    #[arg(
        long = "viewer",
        env = "HUNT_SERVER_VIEWERS",
        value_delimiter = ',',
        value_name = "NAME=TOKEN"
    )]
    pub viewers: Vec<String>,
    /// A file with one project per line: `NAME TOKEN [VIEWER-TOKEN]`. `#` starts a comment.
    #[arg(long, env = "HUNT_SERVER_PROJECTS_FILE")]
    pub projects_file: Option<PathBuf>,
    /// The branch the Experience Map is built from.
    #[arg(long, env = "HUNT_SERVER_MAIN_BRANCH", default_value = "main")]
    pub main_branch: String,
    /// Delete Scenario Videos this many days after they were uploaded.
    /// `0` keeps them.
    #[arg(long, env = "HUNT_SERVER_VIDEO_DAYS", default_value_t = 30)]
    pub video_days: u32,
    /// A font file for the PNG Run Overview (the SVG needs none). Repeatable.
    /// System font directories are loaded as well.
    #[arg(long = "font", env = "HUNT_SERVER_FONT", value_delimiter = ',')]
    pub fonts: Vec<PathBuf>,
    /// The pages' stylesheets, scripts and fonts: a directory, or the bundle
    /// of this release as a file (`hunt-assets-<sha256>.tar.gz`). Without it
    /// a release fetches its bundle once and keeps it under
    /// `$XDG_DATA_HOME/hunt/assets`, or `$CRAM_DATA_HOME/hunt/assets` if
    /// that is set.
    #[arg(long, env = "HUNT_SERVER_ASSETS", value_name = "DIR|FILE")]
    pub assets: Option<PathBuf>,
    /// Where a release fetches its bundle from: `<URL>/<version>/hunt-assets-<sha256>.tar.gz`.
    #[arg(long, env = "HUNT_SERVER_ASSETS_URL", value_name = "URL", default_value = assets::BASE_URL)]
    pub assets_url: String,
    /// Fetch the pages' assets if they are not here yet, and exit. For a
    /// container image or a machine that will have no network later.
    #[arg(long)]
    pub fetch_assets: bool,
}

struct Auth {
    token: String,
    viewer: Option<String>,
}

pub struct AppState {
    store: Store,
    projects: HashMap<String, Auth>,
    main_branch: String,
    /// How long videos are kept. `None` is forever.
    video_keep: Option<Duration>,
    fonts: Arc<resvg::usvg::fontdb::Database>,
}

impl ServeArgs {
    pub fn into_state(self) -> Result<Arc<AppState>> {
        let mut projects: HashMap<String, Auth> = HashMap::new();
        let mut add = |name: &str, token: &str, viewer: Option<&str>| -> Result<()> {
            if !is_name(name) {
                bail!("bad project name {name:?}: use letters, digits, - _ .");
            }
            if token.len() < 8 {
                bail!("the token of project {name} is shorter than 8 characters");
            }
            let a = projects.entry(name.to_string()).or_insert(Auth {
                token: token.to_string(),
                viewer: None,
            });
            if let Some(v) = viewer {
                a.viewer = Some(v.to_string());
            }
            Ok(())
        };
        for p in &self.projects {
            let (n, t) = p
                .split_once('=')
                .with_context(|| format!("--project wants NAME=TOKEN, got {p:?}"))?;
            add(n.trim(), t.trim(), None)?;
        }
        if let Some(file) = &self.projects_file {
            let text = std::fs::read_to_string(file)
                .with_context(|| format!("cannot read {}", file.display()))?;
            for line in text
                .lines()
                .map(|l| l.split('#').next().unwrap_or("").trim())
                .filter(|l| !l.is_empty())
            {
                let mut w = line.split_whitespace();
                let (n, t) = (
                    w.next().unwrap_or(""),
                    w.next().context("a project line wants NAME TOKEN")?,
                );
                add(n, t, w.next())?;
            }
        }
        for v in &self.viewers {
            let (n, t) = v
                .split_once('=')
                .with_context(|| format!("--viewer wants NAME=TOKEN, got {v:?}"))?;
            let a = projects
                .get_mut(n.trim())
                .with_context(|| format!("--viewer for unknown project {n}"))?;
            a.viewer = Some(t.trim().to_string());
        }
        if projects.is_empty() {
            bail!("no projects: pass --project NAME=TOKEN (or --projects-file)");
        }
        let video_keep =
            (self.video_days > 0).then(|| Duration::from_secs(u64::from(self.video_days) * 86_400));
        let mut fonts = resvg::usvg::fontdb::Database::new();
        fonts.load_system_fonts();
        for f in &self.fonts {
            fonts
                .load_font_file(f)
                .with_context(|| format!("cannot load font {}", f.display()))?;
        }
        Ok(Arc::new(AppState {
            store: Store::open(self.data)?,
            projects,
            main_branch: self.main_branch,
            video_keep,
            fonts: Arc::new(fonts),
        }))
    }
}

/// Binds, prints the address, and serves until the process stops.
pub async fn serve(args: ServeArgs) -> Result<()> {
    let listen = args.listen;
    // Not in `spawn_blocking`: the allocator would give the catalog another
    // arena, and every page then took 1 to 5 % more CPU time.
    let bundle = assets::load(args.assets.as_deref(), &args.assets_url)?;
    if args.fetch_assets {
        println!("the pages' assets are in {}", bundle.dir().display());
        return Ok(());
    }
    let state = args.into_state()?;
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .with_context(|| format!("cannot listen on {listen}"))?;
    println!("hunt-server listening on http://{}", listener.local_addr()?);
    use std::io::Write;
    std::io::stdout().flush().ok();
    topcoat::serve(listener, router(state, bundle)).await?;
    Ok(())
}

/// The API: JSON and media, for `hunt upload` and scripts.
fn api(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route(
            "/p/{project}/media/{hash}",
            put(put_media)
                .get(get_media)
                .layer(DefaultBodyLimit::max(64 << 20)),
        )
        .route(
            "/p/{project}/videos/{hash}",
            put(put_video)
                .get(get_video)
                .layer(DefaultBodyLimit::max(256 << 20)),
        )
        .route("/p/{project}/runs", get(list_runs))
        .route(
            "/p/{project}/runs/{id}",
            put(put_run).layer(DefaultBodyLimit::max(256 << 20)),
        )
        .route("/p/{project}/runs/{id}/run.json", get(run_json))
        .route("/p/{project}/runs/{id}/map.json", get(run_map_json))
        .route("/p/{project}/runs/{id}/overview.svg", get(overview_svg))
        .route("/p/{project}/runs/{id}/overview.png", get(overview_png))
        .route("/p/{project}/map.json", get(map_json))
        .with_state(state)
}

/// Pages from `html`, the API from [`api`], and the asset bundle.
pub fn router(state: Arc<AppState>, assets: AssetBundle) -> topcoat::router::Router {
    let api = api(state.clone());
    let read = || vec![Method::GET, Method::HEAD];
    let mut b = topcoat::router::Router::builder()
        .with(state)
        .assets(assets)
        .layout(html::shell)
        .page(html::projects_page)
        .page(html::project_page)
        .page(html::run_page)
        .page(html::tape_page)
        .page(html::tape_compare_page)
        .page(html::map_page)
        .route(TowerRoute::new(
            vec![Method::GET, Method::HEAD, Method::PUT],
            "/p/{project}/media/{hash}",
            api.clone(),
        ))
        .route(TowerRoute::new(
            vec![Method::GET, Method::HEAD, Method::PUT],
            "/p/{project}/videos/{hash}",
            api.clone(),
        ))
        .route(TowerRoute::new(
            Method::PUT,
            "/p/{project}/runs/{run_id}",
            api.clone(),
        ));
    for path in [
        "/healthz",
        "/p/{project}/runs",
        "/p/{project}/runs/{run_id}/run.json",
        "/p/{project}/runs/{run_id}/map.json",
        "/p/{project}/runs/{run_id}/overview.svg",
        "/p/{project}/runs/{run_id}/overview.png",
        "/p/{project}/map.json",
    ] {
        b = b.route(TowerRoute::new(read(), path, api.clone()));
    }
    b.build()
}

type Query1 = Query<HashMap<String, String>>;

fn err(code: StatusCode, msg: impl Into<String>) -> Response {
    (code, msg.into()).into_response()
}

fn ct_eq(a: &str, b: &str) -> bool {
    let (da, db) = (Sha256::digest(a.as_bytes()), Sha256::digest(b.as_bytes()));
    da.iter()
        .zip(db.iter())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

#[derive(PartialEq, Eq)]
enum Need {
    Read,
    Write,
}

impl Auth {
    fn reads(&self, token: &str) -> bool {
        ct_eq(token, &self.token) || self.viewer.as_deref().is_some_and(|v| ct_eq(token, v))
    }
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|t| t.trim().to_string())
}

fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|c| {
            c.split(';')
                .filter_map(|kv| kv.trim().split_once('='))
                .find_map(|(k, v)| (k == name).then(|| v.to_string()))
        })
}

/// The cookie the list of projects sets. It is sent to every project, so
/// one token that opens several is given once.
const TOKEN_COOKIE: &str = "hunt_token";

/// The request's token and the names of the projects it opens, sorted. A
/// `?token=` goes before the cookie, so a new token replaces an old one.
fn open_projects(
    s: &AppState,
    headers: &HeaderMap,
    q: &HashMap<String, String>,
) -> Option<(String, Vec<String>)> {
    [
        bearer(headers),
        q.get("token").cloned(),
        cookie(headers, TOKEN_COOKIE),
    ]
    .into_iter()
    .flatten()
    .find_map(|token| {
        let mut names: Vec<String> = s
            .projects
            .iter()
            .filter(|(_, auth)| auth.reads(&token))
            .map(|(name, _)| name.clone())
            .collect();
        names.sort();
        (!names.is_empty()).then_some((token, names))
    })
}

/// A bearer token, or for reads also a cookie (the project's, or the one from
/// the list of projects) or `?token=`.
fn authorize(
    s: &AppState,
    project: &str,
    headers: &HeaderMap,
    q: &HashMap<String, String>,
    need: Need,
) -> Result<Option<String>, Response> {
    let denied = || {
        err(
            StatusCode::UNAUTHORIZED,
            "a valid project token is required (Authorization: Bearer <token>)",
        )
    };
    let Some(auth) = s.projects.get(project) else {
        return Err(denied());
    };
    let mut candidates = vec![bearer(headers)];
    if need == Need::Read {
        candidates.push(cookie(headers, &format!("{TOKEN_COOKIE}_{project}")));
        candidates.push(cookie(headers, TOKEN_COOKIE));
        candidates.push(q.get("token").cloned());
    }
    for token in candidates.into_iter().flatten() {
        if ct_eq(&token, &auth.token) || (need == Need::Read && auth.reads(&token)) {
            return Ok(Some(token));
        }
    }
    Err(denied())
}

macro_rules! check {
    ($s:expr, $p:expr, $h:expr, $q:expr, $need:expr) => {
        match authorize(&$s, &$p, &$h, &$q, $need) {
            Ok(t) => t,
            Err(r) => return r,
        }
    };
}

fn safe_headers(
    content_type: &'static str,
    cache: &'static str,
) -> [(header::HeaderName, &'static str); 4] {
    [
        (header::CONTENT_TYPE, content_type),
        (header::CACHE_CONTROL, cache),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; img-src data:; style-src 'unsafe-inline'; sandbox",
        ),
    ]
}

async fn put_media(
    State(s): State<Arc<AppState>>,
    Path((project, hash)): Path<(String, String)>,
    headers: HeaderMap,
    q: Query1,
    body: Bytes,
) -> Response {
    check!(s, project, headers, q.0, Need::Write);
    if !is_hash(&hash) {
        return err(
            StatusCode::BAD_REQUEST,
            "the media name must be the lowercase hex sha256 of the bytes",
        );
    }
    if sha256_hex(&body) != hash {
        return err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "the bytes do not hash to the name",
        );
    }
    match s.store.put_media(&project, &hash, &body) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
    }
}

async fn get_media(
    State(s): State<Arc<AppState>>,
    Path((project, hash)): Path<(String, String)>,
    headers: HeaderMap,
    q: Query1,
) -> Response {
    check!(s, project, headers, q.0, Need::Read);
    if !is_hash(&hash) {
        return err(StatusCode::BAD_REQUEST, "bad media name");
    }
    match s.store.read_media(&project, &hash) {
        Some(bytes) => {
            let kind = if bytes.starts_with(b"\x89PNG") {
                "image/png"
            } else {
                "application/x-asciicast"
            };
            (
                safe_headers(kind, "private, max-age=31536000, immutable"),
                bytes,
            )
                .into_response()
        }
        None => err(StatusCode::NOT_FOUND, "no such media"),
    }
}

async fn put_video(
    State(s): State<Arc<AppState>>,
    Path((project, hash)): Path<(String, String)>,
    headers: HeaderMap,
    q: Query1,
    body: Bytes,
) -> Response {
    check!(s, project, headers, q.0, Need::Write);
    if !is_hash(&hash) {
        return err(
            StatusCode::BAD_REQUEST,
            "the video name must be the lowercase hex sha256 of the bytes",
        );
    }
    if sha256_hex(&body) != hash {
        return err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "the bytes do not hash to the name",
        );
    }
    if let Some(keep) = s.video_keep {
        s.store.prune_videos(&project, keep);
    }
    match s.store.put_video(&project, &hash, &body) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
    }
}

/// The byte range a `Range` header asks for, as `(first, last)`. Players ask
/// for one range at a time; anything else is `None`, and gets the whole file.
fn byte_range(header: &str, len: usize) -> Option<(usize, usize)> {
    let (first, last) = header.strip_prefix("bytes=")?.split_once('-')?;
    let end = len.checked_sub(1)?;
    let (first, last) = match (first, last) {
        ("", n) => (len.saturating_sub(n.parse().ok()?), end),
        (f, "") => (f.parse().ok()?, end),
        (f, l) => (f.parse().ok()?, l.parse::<usize>().ok()?.min(end)),
    };
    (first <= last).then_some((first, last))
}

async fn get_video(
    State(s): State<Arc<AppState>>,
    Path((project, hash)): Path<(String, String)>,
    headers: HeaderMap,
    q: Query1,
) -> Response {
    check!(s, project, headers, q.0, Need::Read);
    if !is_hash(&hash) {
        return err(StatusCode::BAD_REQUEST, "bad video name");
    }
    let Ok(bytes) = std::fs::read(s.store.video_path(&project, &hash)) else {
        return err(StatusCode::NOT_FOUND, "no such video; videos expire");
    };
    let common = (
        safe_headers("video/mp4", "private, max-age=86400"),
        [(header::ACCEPT_RANGES, "bytes")],
    );
    // Safari plays a video only from a server that answers ranges.
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|r| byte_range(r, bytes.len()));
    match range {
        Some((first, last)) => {
            let content_range = format!("bytes {first}-{last}/{}", bytes.len());
            let part = Bytes::from(bytes).slice(first..=last);
            (
                StatusCode::PARTIAL_CONTENT,
                common,
                [(header::CONTENT_RANGE, content_range)],
                part,
            )
                .into_response()
        }
        None => (common, bytes).into_response(),
    }
}

async fn put_run(
    State(s): State<Arc<AppState>>,
    Path((project, id)): Path<(String, String)>,
    headers: HeaderMap,
    q: Query1,
    body: Bytes,
) -> Response {
    check!(s, project, headers, q.0, Need::Write);
    if !is_name(&id) {
        return err(StatusCode::BAD_REQUEST, "bad run id");
    }
    let up: Upload = match serde_json::from_slice(&body) {
        Ok(u) => u,
        Err(e) => return err(StatusCode::BAD_REQUEST, format!("invalid upload: {e}")),
    };
    if up.run_id != id {
        return err(StatusCode::BAD_REQUEST, "run_id does not match the URL");
    }
    let missing: Vec<&str> = up
        .screens
        .iter()
        .filter_map(|sc| sc.hash.as_deref())
        .chain(up.tapes.iter().filter_map(|t| t.cast.as_deref()))
        .filter(|h| !is_hash(h) || !s.store.has_media(&project, h))
        .collect();
    if !missing.is_empty() {
        return err(
            StatusCode::CONFLICT,
            format!("upload these media first: {}", missing.join(", ")),
        );
    }
    let record = model::ingest(&project, &up, now_ms());
    if let Err(e) = s
        .store
        .put_run(record, up.messages.as_deref(), up.map.as_ref())
    {
        return err(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}"));
    }
    let base = format!("/p/{project}");
    Json(Receipt {
        run_id: id.clone(),
        run_url: format!("{base}/runs/{id}"),
        overview_svg: format!("{base}/runs/{id}/overview.svg"),
        overview_png: format!("{base}/runs/{id}/overview.png"),
        map_url: format!("{base}/map"),
    })
    .into_response()
}

async fn list_runs(
    State(s): State<Arc<AppState>>,
    Path(project): Path<String>,
    headers: HeaderMap,
    q: Query1,
) -> Response {
    check!(s, project, headers, q.0, Need::Read);
    let branch = q.0.get("branch");
    let runs: Vec<_> = s
        .store
        .runs(&project)
        .iter()
        .filter(|r| branch.is_none_or(|b| *b == r.branch))
        .map(|r| {
            serde_json::json!({
                "id": r.id, "branch": r.branch, "commit": r.commit, "uploaded_at_ms": r.uploaded_at_ms,
                "status": r.status(), "totals": r.totals(), "has_map": r.has_map,
            })
        })
        .collect();
    Json(runs).into_response()
}

async fn run_json(
    State(s): State<Arc<AppState>>,
    Path((project, id)): Path<(String, String)>,
    headers: HeaderMap,
    q: Query1,
) -> Response {
    check!(s, project, headers, q.0, Need::Read);
    match s.store.run(&project, &id) {
        Some(r) => {
            Json(serde_json::json!({ "run": &*r, "status": r.status(), "totals": r.totals() }))
                .into_response()
        }
        None => err(StatusCode::NOT_FOUND, "no such run"),
    }
}

async fn run_map_json(
    State(s): State<Arc<AppState>>,
    Path((project, id)): Path<(String, String)>,
    headers: HeaderMap,
    q: Query1,
) -> Response {
    check!(s, project, headers, q.0, Need::Read);
    match s.store.read_run_map(&project, &id) {
        Some(m) => ([(header::CONTENT_TYPE, "application/json")], m).into_response(),
        None => err(StatusCode::NOT_FOUND, "this run has no map.json"),
    }
}

pub(crate) fn build_map(
    s: &AppState,
    project: &str,
    q: &HashMap<String, String>,
) -> map::ExperienceMap {
    let branch = q
        .get("branch")
        .cloned()
        .unwrap_or_else(|| s.main_branch.clone());
    map::build(project, &branch, &s.store.runs(project), |r| {
        s.store.read_run_graph(project, &r.id)
    })
}

async fn map_json(
    State(s): State<Arc<AppState>>,
    Path(project): Path<String>,
    headers: HeaderMap,
    q: Query1,
) -> Response {
    check!(s, project, headers, q.0, Need::Read);
    Json(build_map(&s, &project, &q.0)).into_response()
}

/// The SVG of a run. It carries its own thumbnails, so it needs no token:
/// the run id is the capability, and the image can sit in a merge request.
fn overview_for(s: &AppState, project: &str, id: &str) -> Option<String> {
    let run = s.store.run(project, id)?;
    let main: Vec<_> = s
        .store
        .runs(project)
        .into_iter()
        .filter(|r| {
            r.branch == s.main_branch && r.id != run.id && r.uploaded_at_ms <= run.uploaded_at_ms
        })
        .collect();
    let baseline = |key: &str| {
        main.iter().find_map(|r| {
            r.screens
                .iter()
                .find(|sc| sc.key() == key && sc.hash.is_some())
                .and_then(|sc| sc.hash.clone())
        })
    };
    let image = |hash: &str| s.store.read_media(project, hash);
    let changes = overview::changes(&run, baseline, image);
    let all = s.store.runs(project);
    let earlier = triage::earlier_main(&run, &all, &s.main_branch);
    let t = triage::triage(&run, &earlier);
    let recordings: Vec<Option<usize>> = run
        .tapes
        .iter()
        .map(|tp| {
            triage::recording_diff(tp, &earlier, |h| s.store.read_media(project, h))
                .map(|d| d.differences)
        })
        .collect();
    Some(overview::svg(
        &run,
        &html::date(run.uploaded_at_ms),
        &changes,
        &t,
        &recordings,
    ))
}

async fn overview_svg(
    State(s): State<Arc<AppState>>,
    Path((project, id)): Path<(String, String)>,
) -> Response {
    if !s.projects.contains_key(&project) {
        return err(StatusCode::NOT_FOUND, "no such run");
    }
    match overview_for(&s, &project, &id) {
        Some(svg) => (safe_headers("image/svg+xml", "public, max-age=300"), svg).into_response(),
        None => err(StatusCode::NOT_FOUND, "no such run"),
    }
}

async fn overview_png(
    State(s): State<Arc<AppState>>,
    Path((project, id)): Path<(String, String)>,
) -> Response {
    if !s.projects.contains_key(&project) {
        return err(StatusCode::NOT_FOUND, "no such run");
    }
    let Some(svg) = overview_for(&s, &project, &id) else {
        return err(StatusCode::NOT_FOUND, "no such run");
    };
    let fonts = s.fonts.clone();
    match tokio::task::spawn_blocking(move || overview::png(&svg, &fonts)).await {
        Ok(Some(png)) => (safe_headers("image/png", "public, max-age=300"), png).into_response(),
        _ => err(
            StatusCode::NOT_IMPLEMENTED,
            "no font is available for the PNG: start hunt-server with --font FILE, or use overview.svg",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;
    use topcoat::router::{Body, Router};

    /// The pages' asset bundle, built once from this test binary.
    fn bundle() -> AssetBundle {
        static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        let dir = DIR.get_or_init(|| {
            let dir =
                std::env::temp_dir().join(format!("hunt-server-assets-{}", std::process::id()));
            let exe = std::fs::read(std::env::current_exe().unwrap()).unwrap();
            let config = topcoat_asset::BundlerConfig::new().cache_dir(dir.with_extension("cache"));
            topcoat_asset::Bundler::new(&config)
                .bundle(&exe, &dir)
                .unwrap();
            dir
        });
        AssetBundle::load_dir(dir).unwrap()
    }

    fn app() -> (Router, PathBuf) {
        app_with(&["shop=writer-token"], &["shop=viewer-token"])
    }

    fn app_with(projects: &[&str], viewers: &[&str]) -> (Router, PathBuf) {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("hunt-server-test-{}-{n}", std::process::id()));
        let args = ServeArgs {
            listen: "127.0.0.1:0".parse().unwrap(),
            data: dir.clone(),
            projects: projects.iter().map(|p| p.to_string()).collect(),
            viewers: viewers.iter().map(|v| v.to_string()).collect(),
            projects_file: None,
            main_branch: "main".into(),
            video_days: 30,
            fonts: vec![],
            assets: None,
            assets_url: assets::BASE_URL.into(),
            fetch_assets: false,
        };
        (router(args.into_state().unwrap(), bundle()), dir)
    }

    async fn call(
        app: &Router,
        method: &str,
        uri: &str,
        token: Option<&str>,
        body: Vec<u8>,
    ) -> (StatusCode, Vec<u8>) {
        let (status, _, body) = call_full(app, method, uri, token, body).await;
        (status, body)
    }

    async fn call_full(
        app: &Router,
        method: &str,
        uri: &str,
        token: Option<&str>,
        body: Vec<u8>,
    ) -> (StatusCode, HeaderMap, Vec<u8>) {
        let mut req = Request::builder().method(method).uri(uri);
        if let Some(t) = token {
            req = req.header("authorization", format!("Bearer {t}"));
        }
        let resp = app.handle(req.body(Body::from(body)).unwrap()).await;
        let (parts, body) = resp.into_parts();
        let bytes = http_body_util::BodyExt::collect(body)
            .await
            .unwrap()
            .to_bytes()
            .to_vec();
        (parts.status, parts.headers, bytes)
    }

    #[tokio::test]
    async fn media_is_content_addressed_and_needs_a_token() {
        let (app, dir) = app();
        let bytes = b"not really a png".to_vec();
        let hash = sha256_hex(&bytes);
        let uri = format!("/p/shop/media/{hash}");
        assert_eq!(
            call(&app, "PUT", &uri, None, bytes.clone()).await.0,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            call(&app, "PUT", &uri, Some("viewer-token"), bytes.clone())
                .await
                .0,
            StatusCode::UNAUTHORIZED,
            "viewers cannot write"
        );
        assert_eq!(
            call(
                &app,
                "PUT",
                &uri,
                Some("writer-token"),
                b"other bytes".to_vec()
            )
            .await
            .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            call(&app, "HEAD", &uri, Some("writer-token"), vec![])
                .await
                .0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            call(&app, "PUT", &uri, Some("writer-token"), bytes.clone())
                .await
                .0,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            call(&app, "HEAD", &uri, Some("writer-token"), vec![])
                .await
                .0,
            StatusCode::OK
        );
        let (status, got) = call(&app, "GET", &uri, Some("viewer-token"), vec![]).await;
        assert_eq!((status, got), (StatusCode::OK, bytes));
        assert_eq!(
            call(
                &app,
                "GET",
                &format!("/p/other/media/{hash}"),
                Some("writer-token"),
                vec![]
            )
            .await
            .0,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            call(
                &app,
                "GET",
                "/p/shop/media/..%2Fx",
                Some("writer-token"),
                vec![]
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn reads_the_ranges_players_ask_for() {
        assert_eq!(byte_range("bytes=0-", 10), Some((0, 9)));
        assert_eq!(byte_range("bytes=2-3", 10), Some((2, 3)));
        assert_eq!(byte_range("bytes=2-99", 10), Some((2, 9)));
        assert_eq!(byte_range("bytes=-4", 10), Some((6, 9)));
        assert_eq!(byte_range("bytes=10-", 10), None);
        assert_eq!(byte_range("bytes=0-", 0), None);
        assert_eq!(byte_range("bytes=0-1,4-5", 10), None);
    }

    #[tokio::test]
    async fn videos_need_a_token_and_show_on_the_run_until_they_expire() {
        let (app, dir) = app();
        let bytes = b"not really an mp4".to_vec();
        let hash = sha256_hex(&bytes);
        let uri = format!("/p/shop/videos/{hash}");
        assert_eq!(
            call(&app, "PUT", &uri, Some("viewer-token"), bytes.clone())
                .await
                .0,
            StatusCode::UNAUTHORIZED,
            "viewers cannot write"
        );
        assert_eq!(
            call(&app, "PUT", &uri, Some("writer-token"), b"other".to_vec())
                .await
                .0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            call(&app, "PUT", &uri, Some("writer-token"), bytes.clone())
                .await
                .0,
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            call(&app, "GET", &uri, None, vec![]).await.0,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            call(&app, "GET", &uri, Some("viewer-token"), vec![]).await,
            (StatusCode::OK, bytes)
        );
        let req = Request::builder()
            .uri(&uri)
            .header("authorization", "Bearer viewer-token")
            .header("range", "bytes=4-9");
        let (parts, body) = app
            .handle(req.body(Body::from(Vec::new())).unwrap())
            .await
            .into_parts();
        assert_eq!(parts.status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(parts.headers["content-range"], "bytes 4-9/17");
        assert_eq!(
            http_body_util::BodyExt::collect(body)
                .await
                .unwrap()
                .to_bytes(),
            "really"
        );

        let upload = serde_json::json!({
            "run_id": "r1", "branch": "main", "commit": "abc1234",
            "videos": [{"scenario_id": "f.feature:1", "hash": hash}],
        });
        let (status, _) = call(
            &app,
            "PUT",
            "/p/shop/runs/r1",
            Some("writer-token"),
            serde_json::to_vec(&upload).unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let page = |body: Vec<u8>| String::from_utf8(body).unwrap();
        assert!(
            page(
                call(&app, "GET", "/p/shop/runs/r1", Some("viewer-token"), vec![])
                    .await
                    .1
            )
            .contains(&format!("src=\"{uri}\""))
        );
        std::fs::remove_file(dir.join(format!("projects/shop/videos/{hash}.mp4"))).unwrap();
        assert!(
            page(
                call(&app, "GET", "/p/shop/runs/r1", Some("viewer-token"), vec![])
                    .await
                    .1
            )
            .contains("has expired")
        );
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn a_run_needs_its_media_first_and_then_shows_on_the_map() {
        let (app, dir) = app();
        let hash = sha256_hex(b"shot");
        let upload = serde_json::json!({
            "run_id": "r1", "branch": "main", "commit": "abc1234",
            "screens": [{"scenario_id": "f.feature:1", "step": 0, "screen": "home", "outcome": "written", "hash": hash}],
        });
        let body = serde_json::to_vec(&upload).unwrap();
        let (status, text) = call(
            &app,
            "PUT",
            "/p/shop/runs/r1",
            Some("writer-token"),
            body.clone(),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::CONFLICT,
            "{}",
            String::from_utf8_lossy(&text)
        );
        call(
            &app,
            "PUT",
            &format!("/p/shop/media/{hash}"),
            Some("writer-token"),
            b"shot".to_vec(),
        )
        .await;
        let (status, receipt) = call(
            &app,
            "PUT",
            "/p/shop/runs/r1",
            Some("writer-token"),
            body.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(String::from_utf8_lossy(&receipt).contains("/p/shop/runs/r1/overview.svg"));
        assert_eq!(
            call(&app, "PUT", "/p/shop/runs/r2", Some("writer-token"), body)
                .await
                .0,
            StatusCode::BAD_REQUEST,
            "id must match the URL"
        );

        let (_, map) = call(
            &app,
            "GET",
            "/p/shop/map.json",
            Some("viewer-token"),
            vec![],
        )
        .await;
        let map: serde_json::Value = serde_json::from_slice(&map).unwrap();
        assert_eq!(map["screens"][0]["name"], "home");
        assert_eq!(map["screens"][0]["states"][0]["screenshot"], hash);
        // The Run Overview needs no token; the run id is the capability.
        let (status, svg) = call(&app, "GET", "/p/shop/runs/r1/overview.svg", None, vec![]).await;
        assert_eq!(status, StatusCode::OK);
        assert!(String::from_utf8_lossy(&svg).starts_with("<svg"));
        assert_eq!(
            call(&app, "GET", "/p/shop/runs/nope/overview.svg", None, vec![])
                .await
                .0,
            StatusCode::NOT_FOUND
        );
        let png = call(&app, "GET", "/p/shop/runs/r1/overview.png", None, vec![])
            .await
            .0;
        assert!(
            png == StatusCode::OK || png == StatusCode::NOT_IMPLEMENTED,
            "PNG renders when a system font exists, else 501"
        );
        std::fs::remove_dir_all(dir).ok();
    }

    fn put_run_json(id: &str, branch: &str, scenarios: &[(&str, &str)]) -> Vec<u8> {
        // Cucumber messages: one Pickle and its TestCase per Scenario.
        let children: Vec<_> = (0..scenarios.len()).map(|n| serde_json::json!({"scenario": {"id": format!("a{n}"), "location": {"line": 3 + n * 4}}})).collect();
        let mut lines =
            vec![serde_json::json!({"gherkinDocument": {"feature": {"children": children}}})];
        for (n, (name, status)) in scenarios.iter().enumerate() {
            lines.push(serde_json::json!({"pickle": {"id": format!("p{n}"), "uri": "f.feature", "name": name, "astNodeIds": [format!("a{n}")], "steps": [{"id": format!("ps{n}"), "text": "I pay", "type": "Action", "astNodeIds": []}]}}));
            lines.push(serde_json::json!({"testCase": {"id": format!("tc{n}"), "pickleId": format!("p{n}"), "testSteps": [{"id": format!("ts{n}"), "pickleStepId": format!("ps{n}")}]}}));
            lines.push(serde_json::json!({"testCaseStarted": {"id": format!("tcs{n}"), "testCaseId": format!("tc{n}"), "attempt": 0, "timestamp": {"seconds": 0, "nanos": 0}}}));
            lines.push(serde_json::json!({"testStepFinished": {"testCaseStartedId": format!("tcs{n}"), "testStepId": format!("ts{n}"), "testStepResult": {"status": status, "duration": {"seconds": 0, "nanos": 5_000_000}}, "timestamp": {"seconds": 0, "nanos": 0}}}));
        }
        let messages: String = lines.iter().map(|l| format!("{l}\n")).collect();
        serde_json::to_vec(&serde_json::json!({"run_id": id, "branch": branch, "commit": format!("{id}0000000"), "messages": messages, "screens": []})).unwrap()
    }

    async fn get_with_cookie(app: &Router, uri: &str, cookie: &str) -> (StatusCode, String) {
        let req = Request::builder().uri(uri).header("cookie", cookie);
        let resp = app.handle(req.body(Body::from(vec![])).unwrap()).await;
        let (parts, body) = resp.into_parts();
        let bytes = http_body_util::BodyExt::collect(body)
            .await
            .unwrap()
            .to_bytes();
        (parts.status, String::from_utf8(bytes.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn the_projects_page_lists_what_the_token_opens() {
        let (app, dir) = app_with(
            &[
                "docs=writer-token",
                "shop=writer-token",
                "till=writer-token",
                "secret=another-writer",
            ],
            &[
                "docs=viewer-token",
                "shop=viewer-token",
                "till=viewer-token",
            ],
        );
        for (project, id, branch, status) in [
            ("shop", "s1", "main", "FAILED"),
            ("shop", "s2", "feat", "PASSED"),
            ("docs", "d1", "main", "PASSED"),
        ] {
            let uri = format!("/p/{project}/runs/{id}");
            let body = put_run_json(id, branch, &[("Checkout", status)]);
            let (code, _) = call(&app, "PUT", &uri, Some("writer-token"), body).await;
            assert_eq!(code, StatusCode::OK);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        for uri in ["/", "/?token=not-a-token"] {
            let (code, body) = call(&app, "GET", uri, None, vec![]).await;
            assert_eq!(code, StatusCode::UNAUTHORIZED);
            assert!(!String::from_utf8_lossy(&body).contains("shop"));
        }

        let (code, headers, page) =
            call_full(&app, "GET", "/?token=viewer-token", None, vec![]).await;
        let page = String::from_utf8(page).unwrap();
        assert_eq!(code, StatusCode::OK, "{page}");
        let set = headers
            .get("set-cookie")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        assert!(
            set.starts_with("hunt_token=viewer-token; Path=/;") && set.contains("HttpOnly"),
            "{set}"
        );
        assert!(!page.contains("secret"), "only what the token opens");
        // shop fails on main, so it leads although docs uploaded last; its
        // latest run is the newest of any branch.
        let at = |needle: &str| page.find(needle).unwrap_or_else(|| panic!("no {needle}"));
        assert!(at("/p/shop/runs/s2") < at("/p/docs/runs/d1"));
        assert!(!page.contains("/p/shop/runs/s1"));
        assert!(at("/p/docs/runs/d1") < at("No runs yet"));
        assert!(at("No runs yet") < at("href=\"/p/till/\""));

        // The cookie opens the list and every project on it, for reading only.
        let cookie = "hunt_token=viewer-token";
        assert_eq!(get_with_cookie(&app, "/", cookie).await.0, StatusCode::OK);
        let (code, page) = get_with_cookie(&app, "/p/shop/", cookie).await;
        assert_eq!(code, StatusCode::OK);
        assert!(page.contains(">Projects</a>"), "a way back to the list");
        assert_eq!(
            get_with_cookie(&app, "/p/secret/", cookie).await.0,
            StatusCode::UNAUTHORIZED
        );
        let req = Request::builder()
            .method("PUT")
            .uri("/p/shop/runs/s3")
            .header("cookie", "hunt_token=writer-token");
        let body = Body::from(put_run_json("s3", "main", &[]));
        assert_eq!(
            app.handle(req.body(body).unwrap()).await.status(),
            StatusCode::UNAUTHORIZED
        );

        // A reader with only a project's own cookie has no list to go back to.
        let (code, page) = get_with_cookie(&app, "/p/shop/", "hunt_token_shop=viewer-token").await;
        assert_eq!(code, StatusCode::OK);
        assert!(!page.contains(">Projects</a>"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn the_run_page_leads_with_new_failures() {
        let (app, dir) = app();
        let ok = |s: StatusCode| assert_eq!(s, StatusCode::OK);
        ok(call(
            &app,
            "PUT",
            "/p/shop/runs/m1",
            Some("writer-token"),
            put_run_json(
                "m1",
                "main",
                &[("Old bug", "FAILED"), ("Checkout", "PASSED")],
            ),
        )
        .await
        .0);
        std::thread::sleep(std::time::Duration::from_millis(5));
        ok(call(
            &app,
            "PUT",
            "/p/shop/runs/f1",
            Some("writer-token"),
            put_run_json(
                "f1",
                "feat",
                &[("Old bug", "FAILED"), ("Checkout", "FAILED")],
            ),
        )
        .await
        .0);

        assert_eq!(
            call(&app, "GET", "/p/shop/runs/f1", None, vec![]).await.0,
            StatusCode::UNAUTHORIZED
        );
        let (status, headers, page) = call_full(
            &app,
            "GET",
            "/p/shop/runs/f1?token=viewer-token",
            None,
            vec![],
        )
        .await;
        let page = String::from_utf8(page).unwrap();
        assert_eq!(status, StatusCode::OK, "{page}");
        let cookie = headers
            .get("set-cookie")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        assert!(
            cookie.starts_with("hunt_token_shop=viewer-token;") && cookie.contains("HttpOnly"),
            "{cookie}"
        );
        let new = page.find("New failures").expect("a New failures section");
        let known = page
            .find("Known failures")
            .expect("a Known failures section");
        assert!(new < known, "new failures come first");
        assert!(page[new..known].contains("Checkout") && page[known..].contains("Old bug"));
        assert!(page.contains("<vk-navbar"), "SlopKit UI chrome");

        // The stylesheet the layout links is served from the bundle.
        let css = page
            .split("href=\"")
            .map(|s| s.split('"').next().unwrap_or(""))
            .find(|h| h.ends_with(".css") && h.starts_with('/'))
            .expect("a bundled stylesheet");
        let (status, body) = call(&app, "GET", css, None, vec![]).await;
        assert_eq!(status, StatusCode::OK, "{css}");
        assert!(!body.is_empty());

        assert_eq!(
            call(&app, "GET", "/p/shop/?token=viewer-token", None, vec![])
                .await
                .0,
            StatusCode::OK
        );
        assert_eq!(
            call(&app, "GET", "/p/shop/map?token=viewer-token", None, vec![])
                .await
                .0,
            StatusCode::OK
        );
        assert_eq!(
            call(
                &app,
                "GET",
                "/p/shop/runs/nope?token=viewer-token",
                None,
                vec![]
            )
            .await
            .0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            call(
                &app,
                "GET",
                "/p/shop/runs/f1/tapes/0?token=viewer-token",
                None,
                vec![]
            )
            .await
            .0,
            StatusCode::NOT_FOUND
        );
        let (_, svg) = call(&app, "GET", "/p/shop/runs/f1/overview.svg", None, vec![]).await;
        let svg = String::from_utf8(svg).unwrap();
        assert!(
            svg.contains("1 new failure<") && svg.contains("also failing on main"),
            "{svg}"
        );
        std::fs::remove_dir_all(dir).ok();
    }
}
