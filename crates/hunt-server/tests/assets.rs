//! A release without its assets, as nix/assets-on-demand.nix makes one: the
//! built binary with the SHA-256 of its bundle written over the zeros. It
//! fetches the bundle from a local HTTP server, once.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

struct Release {
    dir: PathBuf,
    binary: PathBuf,
    bundle: Vec<u8>,
    hash: String,
}

fn release() -> Release {
    let dir = std::env::temp_dir().join(format!("hunt-release-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut binary = std::fs::read(env!("CARGO_BIN_EXE_hunt-server")).unwrap();

    let assets = dir.join("assets-of-the-build");
    let config = topcoat_asset::BundlerConfig::new().cache_dir(dir.join("bundler"));
    topcoat_asset::Bundler::new(&config)
        .bundle(&binary, &assets)
        .unwrap();
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(gz);
    tar.append_dir_all("", &assets).unwrap();
    let bundle = tar.into_inner().unwrap().finish().unwrap();
    let hash: String = Sha256::digest(&bundle)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();

    let zeros = format!("hunt-asset-bundle-sha256:{}", "0".repeat(64)).into_bytes();
    let places: Vec<usize> = binary
        .windows(zeros.len())
        .enumerate()
        .filter_map(|(i, w)| (w == zeros).then_some(i))
        .collect();
    assert_eq!(places.len(), 1, "one place for the hash");
    let end = places[0] + zeros.len();
    binary[end - 64..end].copy_from_slice(hash.as_bytes());

    // In a directory of its own: nothing is next to the binary of a release.
    let path = dir.join("bin/hunt-server");
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_hunt-server"), &path).unwrap();
    std::fs::write(&path, binary).unwrap();
    Release {
        dir,
        binary: path,
        bundle,
        hash,
    }
}

/// Answers with the first of `statuses`, then the next, and the last from then
/// on, always with `body`, and notes the paths asked for.
fn serve(statuses: &'static [&str], body: Vec<u8>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/hunt/", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    std::thread::spawn(move || {
        for (i, stream) in listener.incoming().enumerate() {
            let mut stream = stream.unwrap();
            let (mut head, mut buf) = (Vec::new(), [0u8; 4096]);
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buf).unwrap() {
                    0 => break,
                    n => head.extend_from_slice(&buf[..n]),
                }
            }
            let head = String::from_utf8_lossy(&head).to_string();
            let path = head.split(' ').nth(1).unwrap_or("").to_string();
            log.lock().unwrap().push(path);
            let _ = write!(
                stream,
                "HTTP/1.1 {}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                statuses[i.min(statuses.len() - 1)],
                body.len()
            );
            let _ = stream.write_all(&body);
        }
    });
    (url, asked)
}

fn fetch(release: &Release, home: &Path, url: &str, more: &[&str]) -> Output {
    Command::new(&release.binary)
        .env("CRAM_DATA_HOME", home)
        // cram's own variable comes first. Nothing can be written here.
        .env("XDG_DATA_HOME", "/dev/null")
        .env_remove("HUNT_SERVER_ASSETS")
        .env("HUNT_SERVER_ASSETS_URL", url)
        .env("NO_PROXY", "127.0.0.1")
        .arg("--fetch-assets")
        .args(more)
        .output()
        .unwrap()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).to_string()
}

#[test]
fn a_release_fetches_its_assets_once_and_takes_no_others() {
    let release = release();
    let nowhere = "http://127.0.0.1:1";
    let file = format!("hunt-assets-{}.tar.gz", release.hash);

    // On a system without CA certificates it stops, and names the file.
    let home = release.dir.join("home");
    let out = Command::new(&release.binary)
        .arg("--fetch-assets")
        .env("CRAM_DATA_HOME", &home)
        .env_remove("HUNT_SERVER_ASSETS")
        .env("SSL_CERT_FILE", release.dir.join("none.pem"))
        .env_remove("SSL_CERT_DIR")
        .env_remove("NIX_SSL_CERT_FILE")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("CA certificates"), "{}", stderr(&out));
    assert!(stderr(&out).contains(&file), "{}", stderr(&out));
    assert!(stderr(&out).contains("--assets FILE"), "{}", stderr(&out));

    // A missing file and a wrong one. Neither gets better by asking again.
    let statuses: [&'static [&str]; 2] = [&["404 Not Found"], &["200 OK"]];
    for (statuses, want) in statuses
        .into_iter()
        .zip(["HTTP 404", "not those of this release"])
    {
        let (url, asked) = serve(statuses, b"other".to_vec());
        let out = fetch(&release, &home, &url, &[]);
        assert_eq!(out.status.code(), Some(2));
        assert!(stderr(&out).contains(want), "{}", stderr(&out));
        assert_eq!(asked.lock().unwrap().len(), 1);
        assert!(!home.join("hunt/assets").join(&release.hash).exists());
    }

    // The first start fetches, tries again after a 502, and says both.
    let (url, asked) = serve(&["502 Bad Gateway", "200 OK"], release.bundle.clone());
    let out = fetch(&release, &home, &url, &[]);
    assert!(out.status.success(), "{}", stderr(&out));
    let said = stderr(&out);
    let said: Vec<&str> = said.lines().collect();
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(
        said[0].contains("(HTTP 502), trying again in 3 s"),
        "{said:?}"
    );
    assert!(said[1].contains(" kB)"), "{said:?}");
    let path = format!("/hunt/{}/{file}", env!("CARGO_PKG_VERSION"));
    assert_eq!(*asked.lock().unwrap(), [path.clone(), path]);

    // Later ones need no network.
    let out = fetch(&release, &home, nowhere, &[]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stderr(&out), "");

    // A machine that never has one gets the file by hand.
    let path = release.dir.join(&file);
    std::fs::write(&path, &release.bundle).unwrap();
    let home = release.dir.join("offline");
    let args = ["--assets", path.to_str().unwrap()];
    let out = fetch(&release, &home, nowhere, &args);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(home.join("hunt/assets").join(&release.hash).is_dir());

    // A wrong or missing file is refused, although the cache is filled now.
    std::fs::write(&path, "other").unwrap();
    for want in ["not those of this release", "cannot read"] {
        let out = fetch(&release, &home, nowhere, &args);
        assert_eq!(out.status.code(), Some(2));
        assert!(stderr(&out).contains(want), "{}", stderr(&out));
        let _ = std::fs::remove_file(&path);
    }

    std::fs::remove_dir_all(&release.dir).unwrap();
}
