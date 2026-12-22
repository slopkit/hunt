//! `hunt-assets BINARY OUT-DIR`: bundles the assets a Hunt binary declares
//! (`asset!` in hunt-server's pages) into OUT-DIR, which the server loads at
//! start. Run it where the sources are, right after the build: the binary
//! records the source paths. Packaging puts OUT-DIR at `bin/assets`, next to
//! the binary, where the server looks by default.

use std::process::ExitCode;

use topcoat_asset::{Bundler, BundlerConfig};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [binary, out] = args.as_slice() else {
        eprintln!("usage: hunt-assets BINARY OUT-DIR");
        return ExitCode::from(2);
    };
    let bytes = match std::fs::read(binary) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("hunt-assets: cannot read {binary}: {e}");
            return ExitCode::from(2);
        }
    };
    // Remote assets are downloaded through this cache. Builds without a home
    // directory (Nix) get one in the temporary directory.
    let cache = std::env::var_os("HUNT_ASSETS_CACHE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("hunt-assets-cache"));
    match Bundler::new(&BundlerConfig::new().cache_dir(cache)).bundle(&bytes, out) {
        Ok(()) => {
            println!("hunt-assets: bundled the assets of {binary} into {out}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("hunt-assets: {e}");
            ExitCode::FAILURE
        }
    }
}
