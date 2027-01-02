//! Where the pages' stylesheets, scripts and fonts come from.
//!
//! A build of this checkout has them in `assets` next to the binary. A release
//! does not carry them: it knows the SHA-256 of its bundle, fetches that file
//! at the first `hunt serve` and keeps it, unpacked, in a directory named
//! after the hash. Later starts read the directory and need no network.
//! docs/adr/2027-01-01-assets-on-demand-adr.md has the reasons.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use topcoat::asset::AssetBundle;

use crate::store::sha256_hex;

/// The project's package registry, where CI puts a release and its bundle.
pub const BASE_URL: &str =
    "https://gitlab.techtailors.net/api/v4/projects/slopkit%2Fhunt/packages/generic/hunt";

/// The bundle has 0.6 MB; anything near this is not one.
const MAX_BYTES: u64 = 32 << 20;

/// The waits before the second and the third try. With 30 s for each try the
/// fetch ends within 2 minutes: the one-line VM install gives a new release 3
/// to run well, and else goes back to the old one.
const WAITS: [Duration; 2] = [Duration::from_secs(3), Duration::from_secs(15)];

const PIN_LABEL: &str = "hunt-asset-bundle-sha256:";

/// The label and the SHA-256 of the release's bundle. The bundle is made from
/// the built binary, so its hash cannot be compiled in: nix/assets-on-demand.nix
/// writes it over the zeros afterwards. Zeros mean a build that is no release.
static PIN: [u8; 89] = *b"hunt-asset-bundle-sha256:\
    0000000000000000000000000000000000000000000000000000000000000000";

/// The hash in `pin`, unless it is still the zeros.
fn pinned(pin: &[u8]) -> Option<&str> {
    let hash = std::str::from_utf8(pin).ok()?.strip_prefix(PIN_LABEL)?;
    hash.bytes().any(|b| b != b'0').then_some(hash)
}

/// The assets of this binary: from `path` if given, else from `assets` next to
/// the binary, else the release's bundle from the cache or `base_url`.
pub fn load(path: Option<&Path>, base_url: &str) -> Result<AssetBundle> {
    if let Some(dir) = path.filter(|p| p.is_dir()) {
        return AssetBundle::load_dir(dir)
            .with_context(|| format!("no asset bundle in {}", dir.display()));
    }
    if path.is_none() {
        match AssetBundle::load() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            found => return found.context("the assets next to the binary"),
        }
    }
    // black_box: the optimizer must not read the zeros at compile time. The
    // flake check `hunt-slim-assets` fails if it ever does.
    let Some(hash) = pinned(std::hint::black_box(&PIN)) else {
        bail!(
            "no assets for the pages: this build is not a release, so build them with `hunt-assets <this binary> <its directory>/assets`, or pass --assets DIR"
        );
    };
    let cache = data_home()
        .context("no directory for the pages' assets: set HOME, XDG_DATA_HOME or CRAM_DATA_HOME")?
        .join("hunt/assets");
    let Some(file) = path else {
        return cached(&cache, hash, || fetch(base_url, hash));
    };
    // Checked at every start, also when the cache has the bundle.
    let bytes = std::fs::read(file).with_context(|| format!("cannot read {}", file.display()))?;
    verify(&bytes, hash).with_context(|| file.display().to_string())?;
    cached(&cache, hash, || Ok(bytes))
}

/// The directory cram takes, in cram's order. cram writes there whenever it
/// starts a release, so the bundle can be kept there too.
fn data_home() -> Option<PathBuf> {
    let dir = |name| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    dir("CRAM_DATA_HOME")
        .or_else(|| dir("XDG_DATA_HOME"))
        .or_else(|| Some(std::env::home_dir()?.join(".local/share")))
}

fn verify(bytes: &[u8], hash: &str) -> Result<()> {
    let got = sha256_hex(bytes);
    if got != hash {
        bail!("the pages' assets are not those of this release: SHA-256 {got}, want {hash}");
    }
    Ok(())
}

fn fetch(base_url: &str, hash: &str) -> Result<Vec<u8>> {
    let url = format!(
        "{}/{}/hunt-assets-{hash}.tar.gz",
        base_url.trim_end_matches('/'),
        env!("CARGO_PKG_VERSION")
    );
    let started = |size: Option<u64>| {
        let size = size.map_or(String::new(), |b| format!(" ({} kB)", b.div_ceil(1000)));
        eprintln!("hunt: fetching the pages' assets{size}, once for this version: {url}");
    };
    let again = |why: &anyhow::Error, wait: Duration| {
        let wait = wait.as_secs();
        eprintln!("hunt: cannot fetch the pages' assets ({why:#}), trying again in {wait} s");
    };
    // The HTTP client blocks, and must not be set up on an async thread.
    std::thread::scope(|s| {
        s.spawn(|| hunt_remote::download(&url, MAX_BYTES, &WAITS, started, again))
            .join()
            .expect("the download does not panic")
    })
    .with_context(|| {
        format!(
            "cannot fetch the pages' assets from {url} (on a machine without a network, pass that file with --assets FILE)"
        )
    })
}

/// The bundle `hash` from `cache`, put there from `archive` if it is missing.
fn cached(
    cache: &Path,
    hash: &str,
    archive: impl FnOnce() -> Result<Vec<u8>>,
) -> Result<AssetBundle> {
    let dir = cache.join(hash);
    if let Some(bundle) = complete(&dir) {
        return Ok(bundle);
    }
    let bytes = archive()?;
    verify(&bytes, hash)?;
    // Unpacked beside its place and renamed into it, so no other start ever
    // sees half of it. The count keeps two threads that read the same
    // nanosecond out of each other's directory.
    static UNPACKED: AtomicUsize = AtomicUsize::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let tmp = cache.join(format!(
        ".{}-{nanos}-{}",
        std::process::id(),
        UNPACKED.fetch_add(1, Ordering::Relaxed)
    ));
    let placed = unpack(&bytes, &tmp)
        .with_context(|| format!("cannot write the pages' assets to {}", tmp.display()))
        .and_then(|()| place(&tmp, &dir));
    let _ = std::fs::remove_dir_all(&tmp);
    placed?;
    complete(&dir).with_context(|| format!("{} is not complete", dir.display()))
}

/// The bundle in `dir`, if every file it names is there. A file may be missing
/// or empty after a cleaner or a power cut; then the bundle is fetched again.
fn complete(dir: &Path) -> Option<AssetBundle> {
    let bundle = AssetBundle::load_dir(dir).ok()?;
    let whole = bundle
        .catalog()
        .assets()
        .all(|a| std::fs::metadata(dir.join(a.name())).is_ok_and(|m| m.len() > 0));
    whole.then_some(bundle)
}

/// Writes the files of a checked bundle into the new directory `dir`. They are
/// all at its top level.
fn unpack(archive: &[u8], dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut files = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    for file in files.entries()? {
        let mut file = file?;
        let path = file.path()?.into_owned();
        let name = path.file_name().context("a file without a name")?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        std::fs::write(dir.join(name), bytes)?;
    }
    Ok(())
}

/// Renames `tmp` to `dir`. A start that ran at the same time may have been
/// faster; its directory is as good. An incomplete one is moved away first.
fn place(tmp: &Path, dir: &Path) -> Result<()> {
    if std::fs::rename(tmp, dir).is_ok() || complete(dir).is_some() {
        return Ok(());
    }
    let old = tmp.with_extension("old");
    let _ = std::fs::rename(dir, &old);
    let renamed = std::fs::rename(tmp, dir);
    let _ = std::fs::remove_dir_all(&old);
    match renamed {
        Err(_) if complete(dir).is_some() => Ok(()),
        r => r.with_context(|| format!("cannot write {}", dir.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = "version = 1\n\n[[assets]]\nid = 1\nfile = \"a-1.css\"\nhash = \"1\"\ncontent_type = \"text/css\"\n";

    fn bundle(css: &str) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut tar = tar::Builder::new(gz);
        for (name, text) in [("a-1.css", css), ("manifest.toml", MANIFEST)] {
            let mut header = tar::Header::new_ustar();
            header.set_size(text.len() as u64);
            tar.append_data(&mut header, name, text.as_bytes()).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    fn cache(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hunt-assets-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect()
    }

    fn not_asked() -> Result<Vec<u8>> {
        panic!("the cache has it")
    }

    #[test]
    fn a_build_that_is_no_release_has_no_pin() {
        assert_eq!(pinned(&PIN), None);
        let hash = sha256_hex(b"x");
        let pin = format!("{PIN_LABEL}{hash}");
        assert_eq!(pin.len(), PIN.len());
        assert_eq!(pinned(pin.as_bytes()), Some(hash.as_str()));
    }

    #[test]
    fn a_bundle_is_fetched_once() {
        let (cache, bytes) = (cache("once"), bundle("a{}"));
        let hash = sha256_hex(&bytes);
        let first = cached(&cache, &hash, || Ok(bytes)).unwrap();
        assert_eq!(first.dir(), cache.join(&hash));
        assert_eq!(
            std::fs::read_to_string(first.dir().join("a-1.css")).unwrap(),
            "a{}"
        );
        cached(&cache, &hash, not_asked).unwrap();
        assert_eq!(names(&cache), [hash], "nothing else is left");
        std::fs::remove_dir_all(&cache).unwrap();
    }

    #[test]
    fn another_file_is_refused_and_leaves_nothing() {
        let (cache, bytes) = (cache("wrong"), bundle("a{}"));
        let hash = sha256_hex(&bytes);
        // Cut short, one bit off, and a good bundle of another release.
        let mut flipped = bytes.clone();
        flipped[40] ^= 1;
        for other in [bytes[..bytes.len() - 1].to_vec(), flipped, bundle("b{}")] {
            let e = cached(&cache, &hash, || Ok(other)).unwrap_err().to_string();
            assert!(e.contains("not those of this release"), "{e}");
        }
        assert!(cached(&cache, &hash, || bail!("offline")).is_err());
        assert_eq!(names(&cache), [""; 0]);
    }

    #[test]
    fn a_damaged_cache_is_fetched_again() {
        let (cache, bytes) = (cache("damaged"), bundle("a{}"));
        let hash = sha256_hex(&bytes);
        let css = cache.join(&hash).join("a-1.css");
        cached(&cache, &hash, || Ok(bytes.clone())).unwrap();
        std::fs::write(&css, "").unwrap();
        cached(&cache, &hash, || Ok(bytes.clone())).unwrap();
        std::fs::remove_file(&css).unwrap();
        cached(&cache, &hash, || Ok(bytes)).unwrap();
        assert_eq!(std::fs::read_to_string(&css).unwrap(), "a{}");
        assert_eq!(names(&cache), [hash]);
        std::fs::remove_dir_all(&cache).unwrap();
    }

    #[test]
    fn starts_at_the_same_time_all_get_it() {
        let (cache, bytes) = (cache("race"), bundle("a{}"));
        let hash = sha256_hex(&bytes);
        let barrier = std::sync::Barrier::new(8);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    let found = cached(&cache, &hash, || {
                        barrier.wait();
                        Ok(bytes.clone())
                    });
                    assert_eq!(found.unwrap().catalog().assets().count(), 1);
                });
            }
        });
        assert_eq!(names(&cache), [hash]);
        std::fs::remove_dir_all(&cache).unwrap();
    }
}
