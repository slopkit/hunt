//! From what the pages of a Mapping Run used to files of the repository.
//!
//! A script or stylesheet is found by its source map, or else by its address.
//! Lines are only given when the text is the very one in the repository;
//! otherwise the file counts as a whole.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::mapping::{Coverage, FileCoverage, FunctionCov};
use crate::page_code::{Code, CodeKey, Library, Part, Recording};
use crate::source_map::SourceMap;

/// The service under which a map keeps what ran in the browser.
pub const BROWSER: &str = "browser";

/// The files that git knows, relative to the top of the repository.
pub struct Files {
    root: PathBuf,
    by_name: HashMap<String, Vec<String>>,
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .context("cannot run git")?;
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

impl Files {
    pub fn of(dir: &Path) -> Result<Files> {
        let root = PathBuf::from(git(dir, &["rev-parse", "--show-toplevel"])?.trim_end());
        let list = git(
            &root,
            &[
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
            ],
        )?;
        Ok(Self::new(root, list.split('\0').filter(|f| !f.is_empty())))
    }

    fn new<'a>(root: PathBuf, list: impl Iterator<Item = &'a str>) -> Files {
        let mut by_name: HashMap<String, Vec<String>> = HashMap::new();
        for file in list {
            let name = file.rsplit('/').next().unwrap_or(file);
            by_name
                .entry(name.to_string())
                .or_default()
                .push(file.to_string());
        }
        Files { root, by_name }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The commit that is checked out.
    pub fn commit(&self) -> Option<String> {
        git(&self.root, &["rev-parse", "HEAD"])
            .ok()
            .map(|c| c.trim_end().to_string())
    }

    /// The files that `path` can stand for. With its text, those with that very text, if there are
    /// any, also when a build gave them another name: `true`. Otherwise those whose path ends with the whole of `path`, or the other way round: `false`.
    fn find(&self, path: &str, text: Option<&str>) -> (Vec<String>, bool) {
        let mut parts: Vec<&str> = Vec::new();
        for part in path.split(['/', '\\']) {
            match part {
                "" | "." => {}
                ".." => drop(parts.pop()),
                part => parts.push(part),
            }
        }
        let named = parts.last().and_then(|name| self.by_name.get(*name));
        let named = named.map(Vec::as_slice).unwrap_or_default();
        let shared = |file: &str| {
            file.rsplit('/')
                .zip(parts.iter().rev())
                .take_while(|(a, b)| a == *b)
                .count()
        };
        if let Some(text) = text {
            let same: Vec<&String> = named
                .iter()
                .filter(|f| std::fs::read(self.root.join(f)).is_ok_and(|t| t == text.as_bytes()))
                .collect();
            if let Some(most) = same.iter().map(|f| shared(f)).max() {
                return (
                    same.into_iter()
                        .filter(|f| shared(f) == most)
                        .cloned()
                        .collect(),
                    true,
                );
            }
            // Such as `cart-3f9c2a.js` of `src/cart.js`.
            let kind = parts
                .last()
                .and_then(|name| name.rsplit_once('.'))
                .map(|(_, kind)| kind);
            let size = text.len() as u64;
            let renamed = self
                .by_name
                .iter()
                .filter(|(name, _)| size > 0 && name.rsplit_once('.').map(|(_, k)| k) == kind);
            let same: Vec<String> = renamed
                .flat_map(|(_, files)| files)
                .filter(|f| {
                    let at = self.root.join(f);
                    std::fs::metadata(&at).is_ok_and(|m| m.len() == size)
                        && std::fs::read(&at).is_ok_and(|t| t == text.as_bytes())
                })
                .cloned()
                .collect();
            if !same.is_empty() {
                return (same, true);
            }
        }
        // A server may leave out the front of a file's path, or put something in front of it.
        let whole = |f: &String| {
            shared(f) == parts.len() || (f.contains('/') && shared(f) == f.split('/').count())
        };
        (named.iter().filter(|f| whole(f)).cloned().collect(), false)
    }
}

/// Where the lines of a text start, in UTF-16 units, as browsers count.
struct Lines(Vec<u32>);

impl Lines {
    fn of(text: &str) -> Lines {
        let (mut starts, mut at) = (vec![0], 0);
        for c in text.chars() {
            at += c.len_utf16() as u32;
            if c == '\n' {
                starts.push(at);
            }
        }
        Lines(starts)
    }

    /// 1-based line and column.
    fn at(&self, offset: u32) -> (u64, u64) {
        let line = self.0.partition_point(|s| *s <= offset).max(1);
        (line as u64, u64::from(offset - self.0[line - 1]) + 1)
    }
}

/// A function or rule in a file: first and last line, 1-based.
#[derive(Debug, Clone, PartialEq)]
struct Piece {
    file: String,
    name: String,
    line: u64,
    column: Option<u64>,
    end_line: u64,
    end_column: Option<u64>,
}

/// What a script or stylesheet stands for in the repository.
#[derive(Debug, Default)]
struct Place {
    /// Files that it has, whose lines are known.
    exact: BTreeSet<String>,
    /// Files that it has, which only count as a whole.
    whole: BTreeSet<String>,
    pieces: HashMap<Part, Vec<Piece>>,
}

fn place(path: &str, code: Option<&Code>, parts: &BTreeSet<Part>, files: &Files) -> Place {
    let Some(code) = code else {
        return Place {
            whole: files.find(path, None).0.into_iter().collect(),
            ..Place::default()
        };
    };
    let lines = Lines::of(&code.text);
    let length = code.text.encode_utf16().count() as u32;
    // The code of a module outside all functions. It belongs to whoever loads the file.
    let module = |p: &Part| p.start == 0 && p.end >= length && p.name.is_empty();
    if let Some(map) = &code.map {
        let found = mapped(map, &lines, parts.iter().filter(|p| !module(p)), files);
        // The map of a module without code of its own may name no source.
        if !(found.exact.is_empty() && found.whole.is_empty()) {
            return found;
        }
    }
    let (found, exact) = files.find(path, Some(&code.text));
    if !exact {
        return Place {
            whole: found.into_iter().collect(),
            ..Place::default()
        };
    }
    let mut out = Place {
        exact: found.iter().cloned().collect(),
        ..Place::default()
    };
    for part in parts.iter().filter(|p| !module(p)) {
        let (line, column) = lines.at(part.start);
        // The end is the first unit that is no longer part of it.
        let (end_line, end_column) = lines.at(part.end.saturating_sub(1).max(part.start));
        let pieces = found.iter().map(|file| Piece {
            file: file.clone(),
            name: part.name.clone(),
            line,
            column: Some(column),
            end_line,
            end_column: Some(end_column),
        });
        out.pieces.insert(part.clone(), pieces.collect());
    }
    out
}

fn mapped<'a>(
    map: &SourceMap,
    lines: &Lines,
    parts: impl Iterator<Item = &'a Part>,
    files: &Files,
) -> Place {
    let mut out = Place::default();
    let sources: Vec<(Vec<String>, bool)> = map
        .sources
        .iter()
        .zip(&map.contents)
        .map(|(path, text)| files.find(without_scheme(path), text.as_deref()))
        .collect();
    for (found, exact) in &sources {
        let list = if *exact {
            &mut out.exact
        } else {
            &mut out.whole
        };
        list.extend(found.iter().cloned());
    }
    // Outer functions come before the ones inside them.
    let mut parts: Vec<&Part> = parts.collect();
    parts.sort_by_key(|p| (p.start, std::cmp::Reverse(p.end)));
    let mut next = parts.into_iter().peekable();
    let mut open: Vec<&Part> = Vec::new();
    // First and last line of each function in each source.
    let mut spans: HashMap<(&Part, usize), (u32, u32)> = HashMap::new();
    for token in &map.tokens {
        let Some(start) = lines.0.get(token.line as usize) else {
            continue;
        };
        let at = start + token.column;
        while let Some(part) = next.next_if(|p| p.start <= at) {
            open.push(part);
        }
        open.retain(|p| p.end > at);
        let Some(inner) = open.last() else { continue };
        let span = spans
            .entry((inner, token.source))
            .or_insert((token.source_line, token.source_line));
        *span = (span.0.min(token.source_line), span.1.max(token.source_line));
    }
    for ((part, source), (first, last)) in spans {
        let (found, exact) = &sources[source];
        if !exact {
            continue;
        }
        let pieces = out.pieces.entry(part.clone()).or_default();
        pieces.extend(found.iter().map(|file| Piece {
            file: file.clone(),
            name: part.name.clone(),
            line: u64::from(first) + 1,
            column: None,
            end_line: u64::from(last) + 1,
            end_column: None,
        }));
    }
    out
}

/// `webpack://shop/./src/a.ts` and `file:///src/a.ts` without what is in front of the path.
fn without_scheme(path: &str) -> &str {
    path.split_once("://").map_or(path, |(_, rest)| rest)
}

/// Every function and rule of a file that is known: first and last line.
pub type Outline = BTreeMap<String, BTreeSet<(u64, u64)>>;

/// What the pages used, by Scenario and Step.
#[derive(Debug, Default)]
pub struct PageCoverage {
    pub steps: HashMap<(String, usize), Coverage>,
    pub outline: Outline,
    /// Scripts and stylesheets that stand for no file, by path.
    pub unknown: BTreeSet<String>,
}

pub fn resolve(
    library: &Library,
    recordings: &HashMap<String, Recording>,
    files: &Files,
) -> PageCoverage {
    let mut out = PageCoverage::default();
    let none = BTreeSet::new();
    let mut places: HashMap<&CodeKey, Place> = HashMap::new();
    for (scenario, recording) in recordings {
        for (key, steps) in &recording.code {
            let place = places.entry(key).or_insert_with(|| {
                place(
                    &key.path,
                    library.codes.get(key).map(|c| &**c),
                    library.parts.get(key).unwrap_or(&none),
                    files,
                )
            });
            for (step, used) in steps {
                let coverage = out.steps.entry((scenario.clone(), *step)).or_default();
                let service = coverage.0.entry(BROWSER.into()).or_default();
                for file in &place.exact {
                    service.entry(file.clone()).or_insert_with(|| FileCoverage {
                        granularity: Some("function".into()),
                        functions: Vec::new(),
                    });
                }
                for file in &place.whole {
                    service.insert(
                        file.clone(),
                        FileCoverage {
                            granularity: Some("script".into()),
                            functions: Vec::new(),
                        },
                    );
                }
                for (part, count) in used {
                    for piece in place.pieces.get(part).into_iter().flatten() {
                        // A file can be there as a whole from another script: then it stays so.
                        let Some(file) = service
                            .get_mut(&piece.file)
                            .filter(|f| f.granularity.as_deref() == Some("function"))
                        else {
                            continue;
                        };
                        file.functions.push(FunctionCov {
                            name: piece.name.clone(),
                            line: Some(piece.line),
                            column: piece.column,
                            end_line: Some(piece.end_line),
                            end_column: piece.end_column,
                            count: *count,
                        });
                    }
                }
            }
        }
        for (step, paths) in &recording.files {
            for path in paths {
                for file in files.find(path, None).0 {
                    let coverage = out.steps.entry((scenario.clone(), *step)).or_default();
                    let whole = FileCoverage {
                        granularity: Some("script".into()),
                        functions: Vec::new(),
                    };
                    coverage
                        .0
                        .entry(BROWSER.into())
                        .or_default()
                        .insert(file, whole);
                }
            }
        }
    }
    for (key, place) in places {
        if place.exact.is_empty() && place.whole.is_empty() {
            out.unknown.insert(key.path.clone());
        }
        for piece in place.pieces.into_values().flatten() {
            out.outline
                .entry(piece.file)
                .or_default()
                .insert((piece.line, piece.end_line));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn repo(files: &[(&str, &str)]) -> (Dir, Files) {
        let dir =
            Dir(std::env::temp_dir().join(format!("hunt-pages-{}", crate::trace::random_hex(8))));
        for (path, text) in files {
            let path = dir.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let files = Files::new(dir.0.clone(), files.iter().map(|(p, _)| *p));
        (dir, files)
    }

    fn part(text: &str, what: &str, name: &str) -> Part {
        let start = text.find(what).unwrap() as u32;
        Part {
            start,
            end: start + what.len() as u32,
            name: name.into(),
        }
    }

    /// One script that ran in Step 2 of Scenario `s`.
    fn ran(
        path: &str,
        code: Code,
        known: Vec<Part>,
        used: Vec<Part>,
        files: &Files,
    ) -> PageCoverage {
        let key = CodeKey {
            path: path.into(),
            hash: "h".into(),
        };
        let library = Library {
            codes: HashMap::from([(key.clone(), Arc::new(code))]),
            parts: HashMap::from([(key.clone(), known.into_iter().chain(used.clone()).collect())]),
        };
        let steps = BTreeMap::from([(2, used.into_iter().map(|p| (p, 1.0)).collect())]);
        let recording = Recording {
            code: HashMap::from([(key, steps)]),
            files: BTreeMap::new(),
        };
        resolve(
            &library,
            &HashMap::from([("s".to_string(), recording)]),
            files,
        )
    }

    fn lines(c: &PageCoverage, file: &str) -> Vec<(String, u64, u64)> {
        c.steps[&("s".to_string(), 2)].0[BROWSER][file]
            .functions
            .iter()
            .map(|f| (f.name.clone(), f.line.unwrap(), f.end_line.unwrap()))
            .collect()
    }

    const TEXT: &str = "// ą 🎲\nfunction a() {\n  return 1;\n}\nfunction b() {}\n";

    #[test]
    fn a_script_that_is_a_file_has_its_lines() {
        let (_dir, files) = repo(&[("web/src/a.js", TEXT), ("other/a.js", "x")]);
        let utf16 = |p: Part| {
            let units = |at: u32| TEXT[..at as usize].encode_utf16().count() as u32;
            Part {
                start: units(p.start),
                end: units(p.end),
                name: p.name,
            }
        };
        let a = utf16(part(TEXT, "function a() {\n  return 1;\n}", "a"));
        let b = utf16(part(TEXT, "function b() {}", "b"));
        let whole = Part {
            start: 0,
            end: TEXT.encode_utf16().count() as u32,
            name: String::new(),
        };
        let c = ran(
            "/static/a.js",
            Code {
                text: TEXT.into(),
                map: None,
            },
            vec![b],
            vec![whole, a],
            &files,
        );
        assert_eq!(lines(&c, "web/src/a.js"), [("a".to_string(), 2, 4)]);
        assert_eq!(
            c.outline["web/src/a.js"],
            BTreeSet::from([(2, 4), (5, 5)]),
            "what did not run is known, too"
        );
        assert!(c.unknown.is_empty());
    }

    #[test]
    fn a_script_that_was_changed_on_its_way_counts_as_a_whole() {
        let (_dir, files) = repo(&[("src/a.ts", "let a: number"), ("src/b/a.ts", "")]);
        let c = ran(
            "/v-12/src/a.ts",
            Code {
                text: "let a".into(),
                map: None,
            },
            vec![],
            vec![],
            &files,
        );
        let found = &c.steps[&("s".to_string(), 2)].0[BROWSER];
        assert_eq!(found.keys().collect::<Vec<_>>(), ["src/a.ts"]);
        assert_eq!(found["src/a.ts"].granularity.as_deref(), Some("script"));
    }

    #[test]
    fn a_script_of_nobody_is_named() {
        let (_dir, files) = repo(&[("src/a.ts", "")]);
        let c = ran("/lib/zod.js", Code::default(), vec![], vec![], &files);
        assert_eq!(c.unknown, BTreeSet::from(["/lib/zod.js".to_string()]));
    }

    #[test]
    fn a_bundle_leads_back_to_its_sources() {
        let (_dir, files) = repo(&[
            ("ui/src/a.ts", "AAA"),
            ("ui/src/b.ts", "BBB"),
            ("docs/src/b.ts", "other"),
        ]);
        // Line 1: `f(){g(){}}x`, where g comes from b.ts.
        let text = "f(){g(){}}x";
        let token = |column, source, source_line| crate::source_map::Token {
            line: 0,
            column,
            source,
            source_line,
        };
        let map = SourceMap {
            sources: vec!["../../src/a.ts".into(), "webpack://shop/./src/b.ts".into()],
            contents: vec![Some("AAA".into()), Some("BBB".into())],
            tokens: vec![
                token(0, 0, 4),
                token(4, 1, 9),
                token(9, 0, 7),
                token(10, 0, 20),
            ],
        };
        let f = part(text, "f(){g(){}}", "f");
        let g = part(text, "g(){}", "g");
        let c = ran(
            "/assets/index-abc.js",
            Code {
                text: text.into(),
                map: Some(map),
            },
            vec![g],
            vec![f],
            &files,
        );
        assert_eq!(
            lines(&c, "ui/src/a.ts"),
            [("f".to_string(), 5, 8)],
            "line 21 is outside all functions"
        );
        assert_eq!(lines(&c, "ui/src/b.ts"), [], "g did not run");
        assert_eq!(c.outline["ui/src/b.ts"], BTreeSet::from([(10, 10)]));
        assert!(
            !c.outline.contains_key("docs/src/b.ts"),
            "the one with the same text is meant"
        );
    }

    #[test]
    fn a_source_map_that_names_nothing_leaves_the_address() {
        let text = "export {};\n";
        let (_dir, files) = repo(&[("src/shims/locales.ts", "export type A = 1;\n")]);
        let map = SourceMap {
            sources: vec![],
            contents: vec![],
            tokens: vec![],
        };
        let c = ran(
            "/src/shims/locales.ts",
            Code {
                text: text.into(),
                map: Some(map),
            },
            vec![],
            vec![],
            &files,
        );
        assert!(c.unknown.is_empty());
    }

    #[test]
    fn a_build_may_rename_a_file() {
        let text = "export const cart = 1;\n";
        let (_dir, files) = repo(&[
            ("src/cart.js", text),
            ("src/cart.css", text),
            ("src/other.js", "export const cart = 2;\n"),
        ]);
        assert_eq!(
            files.find("/assets/cart-3f9c2a.js", Some(text)),
            (vec!["src/cart.js".to_string()], true)
        );
        assert_eq!(
            files.find("/assets/cart-3f9c2a.js", Some("other();\n")),
            (vec![], false)
        );
        assert_eq!(files.find("/assets/cart-3f9c2a.js", None), (vec![], false));
    }
}
