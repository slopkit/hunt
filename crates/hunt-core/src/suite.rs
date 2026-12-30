//! Loading `.feature` files into runnable Scenarios.
//!
//! Each Gherkin Scenario becomes one [`ScenarioRun`]; a Scenario Outline becomes
//! one per Examples row. Background Steps are prepended, as in Cucumber.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use gherkin::{Background, Examples, Feature, GherkinEnv, Scenario, Step, StepType};
use serde::Serialize;

/// A Feature file and the Scenarios it produced.
#[derive(Debug, Clone, Serialize)]
pub struct FeatureFile {
    pub path: PathBuf,
    pub name: String,
    pub tags: Vec<String>,
    pub scenarios: Vec<ScenarioRun>,
}

/// One concrete Scenario to run: Background Steps plus the Scenario's own,
/// with Outline placeholders already filled in.
#[derive(Debug, Clone, Serialize)]
pub struct ScenarioRun {
    /// Stable id: `<feature path>:<line>` (the Examples row line for Outlines).
    pub id: String,
    pub feature: String,
    pub name: String,
    /// Feature, Rule, Scenario and Examples tags, without the leading `@`.
    pub tags: Vec<String>,
    pub line: usize,
    /// Line of the Scenario (or Scenario Outline) keyword: `line`, except for
    /// an Outline row, where `line` is the Examples row.
    pub scenario_line: usize,
    pub steps: Vec<StepRun>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StepRun {
    /// The keyword as written (`Given `, `And `, ...).
    pub keyword: String,
    /// The effective type after resolving `And`/`But`.
    #[serde(rename = "type")]
    pub ty: StepKind,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc_string: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table: Option<Vec<Vec<String>>>,
    pub line: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StepKind {
    Given,
    When,
    Then,
}

impl From<StepType> for StepKind {
    fn from(t: StepType) -> Self {
        match t {
            StepType::Given => StepKind::Given,
            StepType::When => StepKind::When,
            StepType::Then => StepKind::Then,
        }
    }
}

/// Finds every `.feature` file under `root` (or `root` itself if it is a file).
pub fn discover(root: &Path) -> Result<Vec<PathBuf>> {
    if root.is_file() {
        return Ok(vec![root.to_path_buf()]);
    }
    let pattern = root.join("**/*.feature");
    let pattern = pattern.to_str().context("feature path is not UTF-8")?;
    let mut files: Vec<PathBuf> = glob::glob(pattern)
        .context("bad feature glob")?
        .filter_map(Result::ok)
        .collect();
    files.sort();
    Ok(files)
}

/// Keeps the Scenarios of the given Feature files and directories. `file:line`
/// names the Scenario there: an Examples row, or whatever the line is part of.
/// Relative paths are looked up in `dir`. One that names nothing is an error.
pub fn pick(scenarios: Vec<ScenarioRun>, paths: &[String], dir: &Path) -> Result<Vec<ScenarioRun>> {
    if paths.is_empty() {
        return Ok(scenarios);
    }
    let real = |p: &str| Path::new(p).canonicalize();
    let files: Vec<PathBuf> = scenarios
        .iter()
        .map(|s| {
            let file =
                s.id.rsplit_once(':')
                    .map_or(s.id.as_str(), |(file, _)| file);
            real(file).unwrap_or_else(|_| file.into())
        })
        .collect();
    let mut keep = vec![false; scenarios.len()];
    for path in paths {
        let (name, line) = match path.rsplit_once(':') {
            Some((name, line)) if line.parse::<usize>().is_ok() => (name, line.parse().ok()),
            _ => (path.as_str(), None),
        };
        let place = dir.join(name);
        let place = place
            .canonicalize()
            .with_context(|| format!("cannot find {}", place.display()))?;
        let mut here: Vec<usize> = (0..scenarios.len())
            .filter(|&i| files[i].starts_with(&place))
            .collect();
        if let Some(line) = line {
            let row = here.iter().any(|&i| scenarios[i].line == line);
            let start = here
                .iter()
                .map(|&i| scenarios[i].scenario_line)
                .filter(|&l| l <= line)
                .max();
            here.retain(|&i| {
                if row {
                    scenarios[i].line == line
                } else {
                    Some(scenarios[i].scenario_line) == start
                }
            });
        }
        anyhow::ensure!(!here.is_empty(), "no Scenario in {path}");
        for i in here {
            keep[i] = true;
        }
    }
    Ok(scenarios
        .into_iter()
        .zip(keep)
        .filter_map(|(s, keep)| keep.then_some(s))
        .collect())
}

/// Parses one `.feature` file.
pub fn load(path: &Path) -> Result<FeatureFile> {
    let env = GherkinEnv::default();
    let feature = Feature::parse_path(path, env)
        .with_context(|| format!("cannot parse {}", path.display()))?;
    Ok(compile(path, &feature))
}

/// Parses `.feature` source text (used by tests and Explorations).
pub fn load_str(path: &Path, source: &str) -> Result<FeatureFile> {
    let feature = Feature::parse(source, GherkinEnv::default())
        .with_context(|| format!("cannot parse {}", path.display()))?;
    Ok(compile(path, &feature))
}

fn compile(path: &Path, feature: &Feature) -> FeatureFile {
    let display = path.display().to_string();
    let feature_tags = strip(&feature.tags);
    let mut scenarios = Vec::new();

    let mut add = |background: Option<&Background>,
                   extra_background: Option<&Background>,
                   scenario: &Scenario,
                   inherited: &[String]| {
        let mut tags = inherited.to_vec();
        tags.extend(strip(&scenario.tags));
        let prefix: Vec<&Step> = background
            .into_iter()
            .chain(extra_background)
            .flat_map(|b| b.steps.iter())
            .collect();

        if scenario.examples.is_empty() {
            scenarios.push(ScenarioRun {
                id: format!("{display}:{}", scenario.position.line),
                feature: feature.name.clone(),
                name: scenario.name.clone(),
                tags,
                line: scenario.position.line,
                scenario_line: scenario.position.line,
                steps: prefix
                    .iter()
                    .copied()
                    .chain(scenario.steps.iter())
                    .map(|s| step(s, None))
                    .collect(),
            });
            return;
        }

        for examples in &scenario.examples {
            for (header, row, line) in rows(examples) {
                let mut row_tags = tags.clone();
                row_tags.extend(strip(&examples.tags));
                let values: Vec<(&str, &str)> = header
                    .iter()
                    .map(String::as_str)
                    .zip(row.iter().map(String::as_str))
                    .collect();
                scenarios.push(ScenarioRun {
                    id: format!("{display}:{line}"),
                    feature: feature.name.clone(),
                    name: substitute(&scenario.name, &values),
                    tags: row_tags,
                    line,
                    scenario_line: scenario.position.line,
                    steps: prefix
                        .iter()
                        .copied()
                        .chain(scenario.steps.iter())
                        .map(|s| step(s, Some(&values)))
                        .collect(),
                });
            }
        }
    };

    for scenario in &feature.scenarios {
        add(feature.background.as_ref(), None, scenario, &feature_tags);
    }
    for rule in &feature.rules {
        let mut rule_tags = feature_tags.clone();
        rule_tags.extend(strip(&rule.tags));
        for scenario in &rule.scenarios {
            add(
                feature.background.as_ref(),
                rule.background.as_ref(),
                scenario,
                &rule_tags,
            );
        }
    }

    FeatureFile {
        path: path.to_path_buf(),
        name: feature.name.clone(),
        tags: feature_tags,
        scenarios,
    }
}

/// Header plus each data row with its source line.
fn rows(examples: &Examples) -> Vec<(&Vec<String>, &Vec<String>, usize)> {
    let Some(table) = &examples.table else {
        return Vec::new();
    };
    let Some((header, body)) = table.rows.split_first() else {
        return Vec::new();
    };
    // The parser does not keep per-row positions; rows are one per line after
    // the header.
    body.iter()
        .enumerate()
        .map(|(i, row)| (header, row, table.position.line + 1 + i))
        .collect()
}

fn step(s: &Step, values: Option<&[(&str, &str)]>) -> StepRun {
    let fill = |text: &str| match values {
        Some(v) => substitute(text, v),
        None => text.to_string(),
    };
    StepRun {
        keyword: s.keyword.clone(),
        ty: s.ty.into(),
        text: fill(&s.value),
        doc_string: s.docstring.as_deref().map(|d| fill(trim_doc_string(d))),
        table: s.table.as_ref().map(|t| {
            t.rows
                .iter()
                .map(|r| r.iter().map(|c| fill(c)).collect())
                .collect()
        }),
        line: s.position.line,
    }
}

/// The parser keeps the newline after the opening and before the closing
/// delimiter; Cucumber does not.
fn trim_doc_string(d: &str) -> &str {
    let d = d
        .strip_prefix("\r\n")
        .or_else(|| d.strip_prefix('\n'))
        .unwrap_or(d);
    d.strip_suffix("\r\n")
        .or_else(|| d.strip_suffix('\n'))
        .unwrap_or(d)
}

fn substitute(text: &str, values: &[(&str, &str)]) -> String {
    let mut out = text.to_string();
    for (name, value) in values {
        out = out.replace(&format!("<{name}>"), value);
    }
    out
}

fn strip(tags: &[String]) -> Vec<String> {
    tags.iter()
        .map(|t| t.trim_start_matches('@').to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = r#"@billing
Feature: Upgrade

  Background:
    Given an Account "Ada"

  @smoke
  Scenario: Card accepted
    When I upgrade with card "4242"
    Then I see the "Upgrade success" screen

  Scenario: Note
    When I write:
      """
      hello
      """

  Scenario Outline: Card <outcome>
    When I upgrade with card "<card>"
    Then I see the "<screen>" screen

    @declines
    Examples:
      | outcome  | card | screen           |
      | declined | 0002 | Upgrade declined |
      | expired  | 0069 | Upgrade declined |
"#;

    #[test]
    fn compiles_background_tags_and_outlines() {
        let f = load_str(Path::new("upgrade.feature"), SRC).unwrap();
        assert_eq!(f.scenarios.len(), 4);
        assert_eq!(f.scenarios[1].steps[1].doc_string.as_deref(), Some("hello"));

        let first = &f.scenarios[0];
        assert_eq!(first.tags, vec!["billing", "smoke"]);
        assert_eq!(first.steps.len(), 3);
        assert_eq!(first.steps[0].text, r#"an Account "Ada""#);
        assert_eq!(first.steps[0].ty, StepKind::Given);

        let declined = &f.scenarios[2];
        assert_eq!(declined.name, "Card declined");
        assert_eq!(declined.tags, vec!["billing", "declines"]);
        assert_eq!(declined.steps[1].text, r#"I upgrade with card "0002""#);
        assert_eq!(
            declined.steps[2].text,
            r#"I see the "Upgrade declined" screen"#
        );
        assert_ne!(declined.id, f.scenarios[3].id);
    }

    #[test]
    fn picks_scenarios_by_file_and_line() {
        let dir = std::env::temp_dir().join(format!("hunt-pick-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("more")).unwrap();
        std::fs::write(dir.join("a.feature"), SRC).unwrap();
        std::fs::write(dir.join("more/b.feature"), SRC).unwrap();
        let all: Vec<ScenarioRun> = discover(&dir)
            .unwrap()
            .iter()
            .flat_map(|f| load(f).unwrap().scenarios)
            .collect();
        let names = |paths: &[&str]| -> Vec<String> {
            let paths: Vec<String> = paths.iter().map(|p| (*p).into()).collect();
            pick(all.clone(), &paths, &dir)
                .unwrap()
                .iter()
                .map(|s| s.name.clone())
                .collect()
        };
        assert_eq!(names(&[]).len(), 8);
        assert_eq!(names(&["more"]).len(), 4);
        assert_eq!(names(&["a.feature", "a.feature:8"]).len(), 4);
        // A Step's line, the Outline's own line, and one of its rows.
        assert_eq!(names(&["a.feature:9"]), ["Card accepted"]);
        assert_eq!(names(&["a.feature:18"]).len(), 2);
        assert_eq!(names(&["a.feature:26"]), ["Card expired"]);
        for wrong in ["c.feature", "a.feature:1"] {
            assert!(pick(all.clone(), &[wrong.into()], &dir).is_err(), "{wrong}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
