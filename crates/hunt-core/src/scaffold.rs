//! Scaffolding a product's Hunt suite: `hunt init`, `hunt create scenario`
//! and `hunt create step`.
//!
//! The paths in `hunt.toml` decide where new files go, so a created Step
//! definition always matches the `steps` globs and a created Scenario always
//! lands under the `features` directory the suite already reads.

use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::config::Config;

/// Answers to the questions `hunt init` asks about the project.
#[derive(Debug, Clone)]
pub struct InitOptions {
    /// The Step Host command, e.g. `["node"]` or `["deno", "run", "-A"]`.
    pub runtime: Vec<String>,
    /// Directory (relative to `hunt.toml`) holding `.feature` files.
    pub features: String,
    /// Glob for Step definition files.
    pub steps: String,
    /// The Hosted Service runs are uploaded to, if any.
    pub server: Option<ServerOption>,
}

#[derive(Debug, Clone)]
pub struct ServerOption {
    pub url: String,
    pub project: String,
}

impl Default for InitOptions {
    fn default() -> Self {
        Self {
            runtime: vec!["node".into()],
            features: "features".into(),
            steps: "steps/**/*.ts".into(),
            server: None,
        }
    }
}

/// A file `hunt create` would write.
#[derive(Debug, Clone)]
pub struct Created {
    pub path: PathBuf,
    pub contents: String,
}

/// The text of a new `hunt.toml`.
pub fn hunt_toml(options: &InitOptions) -> String {
    let runtime = options
        .runtime
        .iter()
        .map(|part| toml_string(part))
        .collect::<Vec<_>>()
        .join(", ");
    let mut out = String::new();
    out.push_str(
        "# hunt.toml: where the Features, Step definitions and Step Host live.\n\
         # Everything is relative to this file. Edit it as the suite grows.\n\n",
    );
    out.push_str(&format!("features = {}\n", toml_string(&options.features)));
    out.push_str(&format!("steps = [{}]\n", toml_string(&options.steps)));
    out.push_str(&format!("runtime = [{runtime}]\n"));
    out.push_str(
        "\n\
         # Step Hosts that run Scenarios in parallel (`hunt run --workers`).\n\
         # workers = 1\n\
         \n\
         # Where screenshots and other run artifacts go.\n\
         # artifacts = \".hunt/runs\"\n\
         \n\
         # Read-only databases Steps can query with ctx.db.\n\
         # [data_sources.app]\n\
         # url_env = \"APP_DATABASE_URL\"\n\n",
    );
    match &options.server {
        Some(server) => {
            out.push_str("# The Hosted Service that stores runs and screenshots.\n");
            out.push_str("[server]\n");
            out.push_str(&format!("url = {}\n", toml_string(&server.url)));
            out.push_str(&format!("project = {}\n", toml_string(&server.project)));
            out.push_str("# token_env = \"HUNT_TOKEN\"\n");
        }
        None => out.push_str(
            "# The Hosted Service that stores runs and screenshots.\n\
             # [server]\n\
             # url = \"https://hunt.example.com\"\n\
             # project = \"shop\"\n\
             # token_env = \"HUNT_TOKEN\"\n",
        ),
    }
    out
}

/// A new `.feature` file with one Scenario, at `<features>/<name>.feature`.
pub fn scenario(config: &Config, name: &str) -> Result<Created> {
    let mut parts = name_parts(name)?;
    strip_extension(&mut parts, "feature", name)?;
    let features = config.features_path();
    if config
        .features
        .extension()
        .is_some_and(|ext| ext == "feature")
        || features.is_file()
    {
        bail!(
            "features = {} in hunt.toml is a file; `hunt create scenario` writes a new file under a directory",
            config.features.display()
        );
    }

    let (file, dirs) = parts.split_last().expect("a name has at least one part");
    let mut path = features;
    for dir in dirs {
        path.push(dir);
    }
    path.push(format!("{file}.feature"));

    // As with an Exploration promoted by `hunt explore --save`, the file
    // starts with one Feature holding one Scenario of the same name.
    let scenario = humanized(file);
    let phrase = lower_first(&scenario);
    let contents = format!("Feature: {scenario}\n\n  Scenario: {scenario}\n    Given a {phrase}\n");
    Ok(Created { path, contents })
}

/// A new Tape at `<tapes>/<name>.tape`: a VHS script with Hunt's expectations.
pub fn tape(config: &Config, name: &str) -> Result<Created> {
    let mut parts = name_parts(name)?;
    strip_extension(&mut parts, "tape", name)?;
    let (file, dirs) = parts.split_last().expect("a name has at least one part");
    let mut path = config.tapes_path();
    for dir in dirs {
        path.push(dir);
    }
    path.push(format!("{file}.tape"));
    let contents = hunt_terminal::tape::template(&humanized(file));
    Ok(Created { path, contents })
}

/// A new Step definition file under the directory of the first `steps` glob.
pub fn step(config: &Config, name: &str) -> Result<Created> {
    let mut parts = name_parts(name)?;
    let pattern = config
        .steps
        .first()
        .context("steps in hunt.toml is empty; add a Step definition glob first")?;
    let base = glob_base(pattern);

    let file = parts.pop().expect("a name has at least one part");
    let extension = explicit_extension(&file)
        .map(|ext| ext.to_string())
        .unwrap_or_else(|| glob_extension(pattern).to_string());
    let file = if explicit_extension(&file).is_some() {
        file
    } else {
        format!("{file}.{extension}")
    };
    let mut path = PathBuf::from(base);
    if !path.is_absolute() {
        path = config.root.join(path);
    }
    for dir in &parts {
        path.push(dir);
    }
    path.push(&file);

    if !matches_steps(config, &path)? {
        bail!(
            "{} would not be loaded: it matches none of the steps globs in hunt.toml ({})",
            path.display(),
            config.steps.join(", ")
        );
    }

    let phrase = lower_first(&humanized(&stem(&file)));
    let label = parts
        .iter()
        .chain(std::iter::once(&file))
        .cloned()
        .collect::<Vec<_>>()
        .join("/");
    let contents = format!(
        "import {{ Given }} from \"@slopkit/hunt\";\n\n\
         // Step definitions for {label}.\n\
         Given({}, () => {{\n  throw new Error({});\n}});\n",
        ts_string(&format!("a {phrase}")),
        ts_string(&format!("TODO: implement \"a {phrase}\"")),
    );
    Ok(Created { path, contents })
}

fn name_parts(name: &str) -> Result<Vec<String>> {
    let name = name.trim();
    if name.is_empty() {
        bail!("the name is empty");
    }
    let path = Path::new(name);
    if path.is_absolute() {
        bail!("the name must be relative, not {name}");
    }
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => {
                let part = part.to_str().context("the name is not UTF-8")?;
                if part.is_empty() {
                    bail!("the name has an empty path component");
                }
                parts.push(part.to_string());
            }
            _ => bail!("the name must not contain `.` or `..`: {name}"),
        }
    }
    if parts.is_empty() {
        bail!("the name is empty");
    }
    Ok(parts)
}

fn strip_extension(parts: &mut [String], extension: &str, name: &str) -> Result<()> {
    let last = parts.last_mut().expect("a name has at least one part");
    if let Some(stripped) = last.strip_suffix(&format!(".{extension}")) {
        if stripped.is_empty() {
            bail!("the name is only an extension: {name}");
        }
        *last = stripped.to_string();
    }
    Ok(())
}

/// The literal directory before the first glob metacharacter, relative to the
/// config root. `steps/**/*.ts` gives `steps`; `**/*.ts` gives ``.
fn glob_base(pattern: &str) -> &str {
    let literal = pattern.split(['*', '?', '[']).next().unwrap_or_default();
    match literal.rsplit_once('/') {
        Some((dir, "")) => dir,
        Some((dir, _)) => dir,
        None => "",
    }
}

fn glob_extension(pattern: &str) -> &str {
    match Path::new(pattern).extension().and_then(|ext| ext.to_str()) {
        Some(ext) if JS_EXTENSIONS.contains(&ext) => ext,
        _ => "ts",
    }
}

const JS_EXTENSIONS: [&str; 6] = ["ts", "tsx", "js", "jsx", "mjs", "cjs"];

fn explicit_extension(name: &str) -> Option<&str> {
    let ext = Path::new(name).extension()?.to_str()?;
    JS_EXTENSIONS.contains(&ext).then_some(ext)
}

fn matches_steps(config: &Config, path: &Path) -> Result<bool> {
    // `glob`'s default `matches` lets `*` cross `/`; the `glob` walker does
    // not, and neither should a check for a file it will load.
    let options = glob::MatchOptions {
        require_literal_separator: true,
        ..Default::default()
    };
    for pattern in &config.steps {
        let full = config.root.join(pattern);
        let full = full.to_str().context("a steps glob is not UTF-8")?;
        let pattern =
            glob::Pattern::new(full).with_context(|| format!("bad steps glob {pattern}"))?;
        if pattern.matches_path_with(path, options) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn stem(file: &str) -> String {
    Path::new(file)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(file)
        .to_string()
}

fn humanized(part: &str) -> String {
    let spaced = part.replace(['-', '_'], " ");
    let words = spaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let words = if words.is_empty() {
        part.to_string()
    } else {
        words
    };
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn ts_string(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn toml_string(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(root: &str, features: &str, steps: &[&str]) -> Config {
        let steps = steps
            .iter()
            .map(|s| format!("\"{s}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let text = format!("features = \"{features}\"\nsteps = [{steps}]\n");
        let mut config: Config = toml::from_str(&text).unwrap();
        config.root = PathBuf::from(root);
        config
    }

    #[test]
    fn writes_a_hunt_toml_that_parses() {
        let options = InitOptions {
            runtime: vec!["deno".into(), "run".into(), "-A".into()],
            features: "spec".into(),
            steps: "spec/steps/**/*.ts".into(),
            server: Some(ServerOption {
                url: "https://hunt.example.com".into(),
                project: "shop".into(),
            }),
        };
        let text = hunt_toml(&options);
        let parsed: Config = toml::from_str(&text).unwrap();
        assert_eq!(parsed.features, PathBuf::from("spec"));
        assert_eq!(parsed.steps, ["spec/steps/**/*.ts"]);
        assert_eq!(parsed.runtime, ["deno", "run", "-A"]);
        let server = parsed.server.unwrap();
        assert_eq!(server.url, "https://hunt.example.com");
        assert_eq!(server.project, "shop");
    }

    #[test]
    fn a_new_scenario_takes_its_name_from_the_path() {
        let config = config("/project", "features", &["steps/**/*.ts"]);
        let created = scenario(&config, "auth/sign-up.feature").unwrap();
        assert_eq!(
            created.path,
            PathBuf::from("/project/features/auth/sign-up.feature")
        );
        assert!(created.contents.starts_with("Feature: Sign up\n\n"));
        assert!(created.contents.contains("  Scenario: Sign up\n"));
        assert!(created.contents.contains("    Given a sign up\n"));
    }

    #[test]
    fn a_scenario_refuses_to_escape_the_features_directory() {
        let config = config("/project", "features", &["steps/**/*.ts"]);
        assert!(scenario(&config, "../outside").is_err());
        assert!(scenario(&config, "/outside").is_err());
        assert!(scenario(&config, ".").is_err());
        assert!(scenario(&config, ".feature").is_err());
    }

    #[test]
    fn a_scenario_refuses_a_features_file() {
        let config = config("/project", "features/all.feature", &["steps/**/*.ts"]);
        let err = scenario(&config, "login").unwrap_err().to_string();
        assert!(err.contains("is a file"), "{err}");
    }

    #[test]
    fn a_new_step_follows_the_step_glob() {
        let config = config("/project", "features", &["src/steps/**/*.js"]);
        let created = step(&config, "auth/login").unwrap();
        assert_eq!(
            created.path,
            PathBuf::from("/project/src/steps/auth/login.js")
        );
        assert!(created.contents.contains("Given(\"a login\""));
        assert!(
            created
                .contents
                .contains("Step definitions for auth/login.js")
        );
    }

    #[test]
    fn a_new_step_keeps_an_explicit_extension() {
        let config = config("/project", "features", &["steps/**/*.ts"]);
        let created = step(&config, "auth/login.ts").unwrap();
        assert_eq!(created.path, PathBuf::from("/project/steps/auth/login.ts"));
    }

    #[test]
    fn a_new_step_must_match_a_step_glob() {
        let config = config("/project", "features", &["steps/*.ts"]);
        let err = step(&config, "auth/login").unwrap_err().to_string();
        assert!(err.contains("would not be loaded"), "{err}");
    }

    #[test]
    fn a_new_step_refuses_to_escape_the_steps_directory() {
        let config = config("/project", "features", &["steps/**/*.ts"]);
        assert!(step(&config, "../outside").is_err());
        assert!(step(&config, "/outside").is_err());
        assert!(step(&config, "..").is_err());
    }

    #[test]
    fn glob_bases_and_extensions() {
        assert_eq!(glob_base("steps/**/*.ts"), "steps");
        assert_eq!(glob_base("src/steps/foo*.ts"), "src/steps");
        assert_eq!(glob_base("**/*.ts"), "");
        assert_eq!(glob_extension("steps/**/*.ts"), "ts");
        assert_eq!(glob_extension("steps/**/*.mjs"), "mjs");
        assert_eq!(glob_extension("steps/**/*"), "ts");
    }
}
