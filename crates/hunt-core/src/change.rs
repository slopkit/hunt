//! What a diff changes: the files, the lines, and whether the text of a change
//! shows by itself that it cannot alter what the product already did.

use std::collections::{BTreeMap, BTreeSet};

/// Where a hunk touches the old version of a file. Lines are 1-based.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Touch {
    /// These lines, both included, were changed or removed.
    Lines(u32, u32),
    /// Something was put in after this line, and no line was changed.
    After(u32),
    /// Somewhere in the file.
    Anywhere,
}

/// One hunk of a diff without context lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub at: Vec<Touch>,
    old: (u32, u32),
    new: (u32, u32),
    pub removed: Vec<String>,
    pub added: Vec<String>,
}

/// A changed file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    /// `None` when only the file is known (`--changed-files`), or the file is new or binary.
    pub hunks: Option<Vec<Hunk>>,
    /// The lines of a file that was not there before.
    pub new: Option<Vec<String>>,
}

pub fn norm(p: &str) -> String {
    p.trim().trim_start_matches("./").replace('\\', "/")
}

impl Change {
    pub fn file(path: &str) -> Self {
        Change {
            path: norm(path),
            hunks: None,
            new: None,
        }
    }

    /// Old lines that changed, for the agent hook.
    pub fn ranges(&self) -> Option<Vec<(u32, u32)>> {
        let hunks = self.hunks.as_ref()?;
        Some(
            hunks
                .iter()
                .map(|h| {
                    if h.old.1 == 0 {
                        (h.old.0, h.old.0 + 1)
                    } else {
                        (h.old.0, h.old.0 + h.old.1 - 1)
                    }
                })
                .collect(),
        )
    }

    /// Gives the lines as an earlier version of the file has them. `since` is what changed from
    /// that version to the one this change starts from. A line that came in between counts as
    /// the lines it took the place of.
    pub fn seen_from(&mut self, since: &[Hunk]) {
        for hunk in self.hunks.iter_mut().flatten() {
            let mut at: Vec<Touch> = Vec::new();
            for touch in std::mem::take(&mut hunk.at) {
                let found = match touch {
                    Touch::Lines(a, b) => (a..=b)
                        .map(|line| {
                            earlier(line, since).map_or_else(|h| h.place(), |x| Touch::Lines(x, x))
                        })
                        .collect(),
                    Touch::After(a) => match (earlier(a, since), earlier(a + 1, since)) {
                        (Ok(x), Ok(y)) if y == x + 1 => vec![Touch::After(x)],
                        // Lines were taken out here.
                        (Ok(x), Ok(y)) => vec![Touch::Lines(x + 1, y.saturating_sub(1).max(x + 1))],
                        (Ok(x), Err(h)) => vec![Touch::After(x), h.place()],
                        (Err(h), Ok(y)) => vec![h.place(), Touch::After(y.saturating_sub(1))],
                        (Err(h), Err(_)) => vec![h.place()],
                    },
                    Touch::Anywhere => vec![Touch::Anywhere],
                };
                for touch in found {
                    match (at.last_mut(), touch) {
                        (Some(Touch::Lines(_, end)), Touch::Lines(x, y)) if x == *end + 1 => {
                            *end = y
                        }
                        (Some(last), touch) if *last == touch => {}
                        _ => at.push(touch),
                    }
                }
            }
            hunk.at = at;
        }
    }

    /// Lines of the new version that changed, or next to which something was taken out.
    pub fn new_lines(&self) -> Option<Vec<(u32, u32)>> {
        let hunks = self.hunks.as_ref()?;
        Some(
            hunks
                .iter()
                .map(|h| {
                    if h.new.1 == 0 {
                        (h.new.0, h.new.0 + 1)
                    } else {
                        (h.new.0, h.new.0 + h.new.1 - 1)
                    }
                })
                .collect(),
        )
    }

    /// Forgets the lines: the index knows another version, and nobody can say which.
    pub fn anywhere(&mut self) {
        self.hunks
            .iter_mut()
            .flatten()
            .for_each(|h| h.at = vec![Touch::Anywhere]);
    }
}

/// The number that `line` had before `since`, or the hunk that brought the line.
fn earlier(line: u32, since: &[Hunk]) -> Result<u32, &Hunk> {
    let mut moved = i64::from(line);
    for h in since {
        let ((_, old), (new, len)) = (h.old, h.new);
        if len == 0 {
            // Lines were taken out after `new`.
            if line > new {
                moved += i64::from(old);
            }
        } else if line >= new + len {
            moved += i64::from(old) - i64::from(len);
        } else if line >= new {
            return Err(h);
        }
    }
    Ok(u32::try_from(moved).unwrap_or(0))
}

/// Changes from `git diff -U0` output.
pub fn parse_diff(diff: &str) -> Vec<Change> {
    let mut out: Vec<Change> = Vec::new();
    // Lines of the hunk that are still to come, old and new: a removed line can look like a header.
    let mut left = (0u32, 0u32);
    for line in diff.lines() {
        if left != (0, 0) {
            let Some(change) = out.last_mut() else { break };
            let hunk = change.hunks.as_mut().and_then(|h| h.last_mut());
            if let Some(text) = line.strip_prefix('-').filter(|_| left.0 > 0) {
                left.0 -= 1;
                if let Some(h) = hunk {
                    h.removed.push(text.to_string());
                }
                continue;
            } else if let Some(text) = line.strip_prefix('+').filter(|_| left.1 > 0) {
                left.1 -= 1;
                match (&mut change.new, hunk) {
                    (Some(lines), _) => lines.push(text.to_string()),
                    (None, Some(h)) => h.added.push(text.to_string()),
                    _ => {}
                }
                continue;
            } else if line.starts_with('\\') {
                continue; // "No newline at end of file"
            }
            left = (0, 0);
        }
        if let Some(rest) = line.strip_prefix("diff --git ") {
            // `a/path b/path`; take the b side.
            let path = rest.rsplit_once(" b/").map(|(_, b)| b).unwrap_or(rest);
            out.push(Change {
                path: norm(path),
                hunks: Some(Vec::new()),
                new: None,
            });
        } else if line.starts_with("new file mode") {
            if let Some(c) = out.last_mut() {
                (c.hunks, c.new) = (None, Some(Vec::new()));
            }
        } else if line.starts_with("Binary files") || line.starts_with("rename from") {
            if let Some(c) = out.last_mut() {
                c.hunks = None;
            }
        } else if line.starts_with("@@ ") {
            // @@ -a,b +c,d @@
            let mut sides = line.split_whitespace().skip(1).map(side);
            let (Some(Some(old)), Some(Some(new))) = (sides.next(), sides.next()) else {
                continue;
            };
            left = (old.1, new.1);
            if let Some(hunks) = out.last_mut().and_then(|c| c.hunks.as_mut()) {
                let mut hunk = Hunk {
                    at: Vec::new(),
                    old,
                    new,
                    removed: Vec::new(),
                    added: Vec::new(),
                };
                hunk.at.push(hunk.place());
                hunks.push(hunk);
            }
        }
    }
    out
}

/// `-10,2` or `+10`: first line and how many.
fn side(text: &str) -> Option<(u32, u32)> {
    let text = text.trim_start_matches(['-', '+']);
    let (a, b) = text.split_once(',').unwrap_or((text, "1"));
    Some((a.parse().ok()?, b.parse().ok()?))
}

pub(crate) fn extension(path: &str) -> &str {
    path.rsplit('/')
        .next()
        .and_then(|n| n.rsplit_once('.'))
        .map_or("", |(_, e)| e)
}

pub fn is_css(path: &str) -> bool {
    extension(path) == "css"
}

pub(crate) fn is_script(path: &str) -> bool {
    matches!(extension(path), "ts" | "tsx" | "js" | "jsx" | "mts" | "mjs")
}

impl Hunk {
    /// Where it is in the old version.
    fn place(&self) -> Touch {
        let (first, lines) = self.old;
        if lines == 0 {
            Touch::After(first)
        } else {
            Touch::Lines(first, first + lines - 1)
        }
    }

    /// Comments, empty lines, types, or imports whose names mean the same as before. What uses a
    /// new import is a change of its own.
    pub fn changes_nothing(&self, path: &str) -> bool {
        let rust = extension(path) == "rs";
        if !is_script(path) && !rust {
            return false;
        }
        let code = |lines: &[String]| -> Vec<String> {
            let lines = lines.iter().map(|l| l.trim().to_string());
            lines
                .filter(|l| !is_comment(l) && (rust || !is_member_type(l)))
                .collect()
        };
        let (removed, added) = (code(&self.removed), code(&self.added));
        if removed.is_empty() && added.is_empty() {
            return true;
        }
        if rust {
            // The compiler sees to it that every name is there. Only another one under the same name would be missed.
            let words = |lines: &[String]| -> Option<BTreeSet<String>> {
                let used: Option<Vec<&str>> = lines
                    .iter()
                    .map(|l| {
                        l.trim_start_matches("pub ")
                            .strip_prefix("use ")
                            .filter(|l| l.ends_with(';'))
                    })
                    .collect();
                Some(
                    used?
                        .iter()
                        .flat_map(|l| l.split(|c: char| !c.is_alphanumeric() && c != '_'))
                        .filter(|w| !w.is_empty())
                        .map(String::from)
                        .collect(),
                )
            };
            return matches!((words(&removed), words(&added)), (Some(a), Some(b)) if a.is_subset(&b) || b.is_subset(&a));
        }
        let names = |lines: &[String]| -> Option<BTreeMap<String, String>> {
            let found: Option<Vec<_>> = lines.iter().map(|l| imported(l)).collect();
            Some(found?.into_iter().flatten().collect())
        };
        match (names(&removed), names(&added)) {
            (Some(before), Some(after)) => before
                .iter()
                .all(|(name, from)| after.get(name).is_none_or(|now| now == from)),
            _ => false,
        }
    }

    /// The names of the functions, when whole ones were put in outside of all others and nothing
    /// else but types and comments. Empty when it is only those.
    pub fn added_functions(&self, path: &str) -> Option<Vec<String>> {
        let rust = extension(path) == "rs";
        if self.old.1 > 0 || !(rust || is_script(path)) {
            return None;
        }
        let mut names = Vec::new();
        // The line that ends what is open.
        let mut open: Option<&[&str]> = None;
        for line in self
            .added
            .iter()
            .filter(|l| !l.starts_with(char::is_whitespace) && !is_comment(l))
        {
            if let Some(ends) = open {
                // `): Promise<void> {` goes on with the function that is open.
                if ends.contains(&line.as_str()) {
                    open = None;
                } else if !(line.starts_with(')') && line.ends_with('{')) {
                    return None;
                }
                continue;
            }
            let mut rest = line.as_str();
            for word in [
                "export ",
                "declare ",
                "pub ",
                "pub(crate) ",
                "pub(super) ",
                "async ",
                "const fn ",
            ] {
                rest = rest.strip_prefix(word).unwrap_or(rest);
            }
            let name = |rest: &str| {
                rest.chars()
                    .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
                    .collect::<String>()
            };
            let one_line = line.ends_with([';', '}']);
            let (found, ends): (Option<&str>, &[&str]) = if rust {
                (rest.strip_prefix("fn "), &["}"])
            } else if let Some(f) = rest.strip_prefix("function") {
                (Some(f.trim_start_matches(['*', ' '])), &["}"])
            } else if rest.starts_with("interface ") || rest.starts_with("type ") {
                if !one_line {
                    open = Some(&["}", "};", ";"]);
                }
                continue;
            } else {
                let arrow = rest.split_once(" = ").is_some_and(|(_, v)| {
                    let v = v.strip_prefix("async ").unwrap_or(v);
                    v.starts_with('(') && (v.contains(") => ") || v.contains("): "))
                });
                (
                    rest.strip_prefix("const ").filter(|_| arrow),
                    &["};", "});"],
                )
            };
            names.push(name(found?));
            if !one_line {
                open = Some(ends);
            }
        }
        let inside = self
            .added
            .iter()
            .find(|l| !is_comment(l))
            .is_some_and(|l| l.starts_with(char::is_whitespace));
        (open.is_none() && !inside).then_some(names)
    }

    /// Whether only Step definitions were put in. No Scenario uses them yet, except changed ones.
    pub fn adds_steps_only(&self) -> bool {
        let starts = |l: &str| {
            ["Given(", "When(", "Then(", "Step("]
                .iter()
                .any(|k| l.starts_with(k))
        };
        let top: Vec<&String> = self
            .added
            .iter()
            .filter(|l| !l.starts_with(char::is_whitespace) && !is_comment(l))
            .collect();
        self.old.1 == 0
            && top.first().is_some_and(|l| starts(l))
            && top
                .iter()
                .all(|l| starts(l) || matches!(l.as_str(), "});" | "})"))
    }

    /// Whether only the insides of style rules changed, so that they still fit the same elements.
    pub fn same_selectors(&self) -> bool {
        selectors(&self.removed) == selectors(&self.added)
    }

    /// The class and id names of each selector, when whole style rules were put in and nothing else.
    pub fn added_rules(&self) -> Option<Vec<Vec<String>>> {
        if self.old.1 > 0 {
            return None;
        }
        let text = without_comments(&self.added.join("\n"));
        let (mut out, mut depth, mut head) = (Vec::new(), 0, String::new());
        for c in text.chars() {
            match c {
                '{' => {
                    if depth == 0 {
                        // `@media` and the like hold rules for elements that may be there already.
                        if head.trim_start().starts_with('@') || head.contains(['(', '[']) {
                            return None;
                        }
                        out.extend(head.split(',').map(names_in));
                        head.clear();
                    }
                    depth += 1;
                }
                '}' => depth -= 1,
                c if depth == 0 => head.push(c),
                _ => {}
            }
            if depth < 0 {
                return None;
            }
        }
        (depth == 0 && head.trim().is_empty() && !out.is_empty()).then_some(out)
    }
}

pub(crate) fn is_comment(line: &str) -> bool {
    let line = line.trim();
    line.is_empty()
        || line == "*"
        || ["//", "/**", "*/", "* "]
            .iter()
            .any(|c| line.starts_with(c))
            && !(line.starts_with("/*") && line.contains("*/") && !line.ends_with("*/"))
}

/// `name?: string;` is a member of a type, or a field without a value.
fn is_member_type(line: &str) -> bool {
    let line = line.strip_prefix("readonly ").unwrap_or(line);
    let Some((name, rest)) = line.split_once(':') else {
        return false;
    };
    let name = name.strip_suffix('?').unwrap_or(name);
    !name.is_empty()
        && name != "default"
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
        && rest.starts_with(' ')
        && rest.ends_with(';')
        && !rest.replace("=>", "").contains('=')
}

/// The names that an import statement on one line brings, each with what it stands for.
fn imported(line: &str) -> Option<Vec<(String, String)>> {
    let rest = line.strip_prefix("import ")?;
    let (names, from) = rest.split_once(" from ")?;
    let from = from.trim_end_matches(';').trim();
    let (names, kind) = names
        .strip_prefix("type ")
        .map_or((names, ""), |n| (n, "type "));
    let list = names
        .trim()
        .strip_prefix('{')
        .and_then(|n| n.strip_suffix('}'));
    let Some(list) = list else {
        // `import x from`, `import * as x from`.
        let name = names.rsplit(' ').next()?.to_string();
        return (!names.contains([',', '{'])).then(|| vec![(name, format!("{names} {from}"))]);
    };
    Some(
        list.split(',')
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(|n| {
                let n = n.strip_prefix("type ").unwrap_or(n);
                let (what, name) = n.split_once(" as ").unwrap_or((n, n));
                (
                    name.trim().to_string(),
                    format!("{kind}{} {from}", what.trim()),
                )
            })
            .collect(),
    )
}

fn without_comments(css: &str) -> String {
    let mut out = String::new();
    let mut rest = css;
    while let Some((before, after)) = rest.split_once("/*") {
        out.push_str(before);
        rest = after.split_once("*/").map_or("", |(_, r)| r);
    }
    out + rest
}

/// The lines of a stylesheet without what is between braces, and without lines that are a
/// declaration by themselves.
fn selectors(lines: &[String]) -> String {
    let mut out = String::new();
    for line in without_comments(&lines.join("\n")).lines() {
        let line = line.trim();
        let declaration = line
            .split_once(':')
            .is_some_and(|(p, _)| p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
        if !line.contains(['{', '}']) && declaration && line.ends_with(';') {
            continue;
        }
        let mut depth = 0;
        for c in line.chars() {
            match c {
                '{' => depth += 1,
                '}' if depth > 0 => depth -= 1,
                _ if depth > 0 => continue,
                _ => {}
            }
            out.push(c);
        }
        if !line.is_empty() {
            out.push('\n');
        }
    }
    out
}

/// `.card > p#x` gives `card` and `x`.
pub(crate) fn names_in(selector: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in selector
        .split_inclusive(['.', '#'])
        .collect::<Vec<_>>()
        .windows(2)
    {
        if part[0].ends_with(['.', '#']) {
            out.push(
                part[1]
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
                    .collect(),
            );
        }
    }
    out.retain(|n: &String| !n.is_empty());
    out
}

/// Whether a changed line brings a new file into use: names it, or its module.
pub fn mentions(line: &str, path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = name.split('.').next().unwrap_or(name);
    line.contains(name)
        || ['"', '\'', '`']
            .iter()
            .any(|q| line.contains(&format!("/{stem}{q}")))
        || (extension(path) == "rs"
            && line.trim_start_matches("pub ").trim().trim_end_matches(';')
                == format!("mod {stem}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hunk(at: Touch, removed: &[&str], added: &[&str]) -> Hunk {
        let own = |l: &[&str]| l.iter().map(|s| s.to_string()).collect();
        let old = match at {
            Touch::Lines(a, b) => (a, b + 1 - a),
            Touch::After(a) => (a, 0),
            Touch::Anywhere => (1, 1),
        };
        Hunk {
            at: vec![at],
            old,
            new: (0, 0),
            removed: own(removed),
            added: own(added),
        }
    }

    #[test]
    fn parses_git_diff() {
        let diff = "diff --git a/src/a.ts b/src/a.ts\nindex 1..2 100644\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -10,2 +10,3 @@ fn\n-a\n--- b\n+c\n+d\n+++ e\n@@ -30 +31,0 @@\n-x\n\
diff --git a/src/new.ts b/src/new.ts\nnew file mode 100644\n--- /dev/null\n+++ b/src/new.ts\n@@ -0,0 +1,2 @@\n+one\n+two\n\
diff --git a/x b/x\n@@ -5,0 +6 @@\n+y\n\\ No newline at end of file\n";
        let c = parse_diff(diff);
        assert_eq!(c.len(), 3);
        assert_eq!(c[0].ranges(), Some(vec![(10, 11), (30, 30)]));
        let hunks = c[0].hunks.as_ref().unwrap();
        assert_eq!(
            hunks[0].removed,
            ["a", "-- b"],
            "a removed line that looks like a header"
        );
        assert_eq!(hunks[0].added, ["c", "d", "++ e"]);
        assert_eq!((c[1].path.as_str(), &c[1].hunks), ("src/new.ts", &None));
        assert_eq!(c[1].new.as_deref().unwrap(), ["one", "two"]);
        assert_eq!(c[2].hunks.as_ref().unwrap()[0].at, [Touch::After(5)]);
        assert_eq!(c[2].ranges(), Some(vec![(5, 6)]));
    }

    #[test]
    fn finds_the_line_an_earlier_version_had() {
        // Three lines put in after 10, line 20 (then 23) changed, lines 30 and 31 taken out.
        let since = parse_diff(
            "diff --git a/f b/f\n@@ -10,0 +11,3 @@\n+a\n+b\n+c\n@@ -20 +23 @@\n-x\n+y\n@@ -30,2 +32,0 @@\n-p\n-q\n",
        );
        let since = since[0].hunks.as_deref().unwrap();
        assert_eq!(
            [5, 10, 11, 14, 23, 32, 33].map(|l| earlier(l, since).ok()),
            [Some(5), Some(10), None, Some(11), None, Some(29), Some(32)]
        );
        let seen = |at| {
            let mut change = Change {
                path: "f".into(),
                hunks: Some(vec![hunk(at, &[], &[])]),
                new: None,
            };
            change.seen_from(since);
            change.hunks.unwrap().remove(0).at
        };
        assert_eq!(seen(Touch::Lines(15, 16)), [Touch::Lines(12, 13)]);
        assert_eq!(seen(Touch::After(16)), [Touch::After(13)]);
        assert_eq!(
            seen(Touch::Lines(22, 24)),
            [Touch::Lines(19, 21)],
            "23 stands for 20"
        );
        assert_eq!(
            seen(Touch::Lines(10, 12)),
            [Touch::Lines(10, 10), Touch::After(10)],
            "11 and 12 were put in after 10"
        );
        assert_eq!(
            seen(Touch::After(32)),
            [Touch::Lines(30, 31)],
            "where lines were taken out"
        );
        assert_eq!(
            seen(Touch::After(13)),
            [Touch::After(10)],
            "between a new line and an old one"
        );
    }

    #[test]
    fn comments_and_imports_change_nothing() {
        let same = |removed: &[&str], added: &[&str]| {
            hunk(Touch::Lines(1, 1), removed, added).changes_nothing("a.ts")
        };
        assert!(same(&["// a"], &["/** b */", " * c", ""]));
        assert!(!same(&["// a"], &["b();"]));
        assert!(same(
            &[r#"import { a } from "./a.ts";"#],
            &[r#"import { a, b as c, type D } from "./a.ts";"#]
        ));
        assert!(
            !same(
                &[r#"import { a } from "./a.ts";"#],
                &[r#"import { a } from "./b.ts";"#]
            ),
            "another a"
        );
        assert!(!same(
            &[r#"import { a } from "./a.ts";"#],
            &[r#"import { b as a } from "./a.ts";"#]
        ));
        assert!(
            !same(&[], &[r#"import "./effects.ts";"#]),
            "it runs something"
        );
        assert!(!hunk(Touch::Lines(1, 1), &["# a"], &["# b"]).changes_nothing("a.toml"));
        assert!(hunk(Touch::Lines(1, 1), &["/// a"], &[]).changes_nothing("a.rs"));
        let rust = |removed: &[&str], added: &[&str]| {
            hunk(Touch::Lines(1, 1), removed, added).changes_nothing("a.rs")
        };
        assert!(rust(&["use a::{b};"], &["use a::{b, c};"]));
        assert!(!rust(&["use a::c;"], &["use b::c;"]));
        assert!(!rust(&["use a::c;"], &["let c = 1;"]));
        assert!(same(
            &["  name: string;"],
            &["  readonly name?: string | null;", "  on: (a: A) => void;"]
        ));
        assert!(!same(&[], &["default: return 1;"]));
        assert!(!same(&[], &["a: 1,"]));
        assert!(!same(&[], &["a: string = b();"]));
    }

    #[test]
    fn knows_whole_new_functions() {
        let names =
            |path: &str, added: &[&str]| hunk(Touch::After(1), &[], added).added_functions(path);
        let own = |n: &[&str]| Some(n.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(
            names(
                "a.ts",
                &[
                    "",
                    "/** What for. */",
                    "export async function go(",
                    "  a: A,",
                    "): Promise<void> {",
                    "  b();",
                    "}",
                    "const on = (a: A) => b(a);",
                    "const off = async (a: A): Promise<B> => {",
                    "  c();",
                    "};"
                ]
            ),
            own(&["go", "on", "off"])
        );
        assert_eq!(
            names(
                "a.ts",
                &[
                    "interface A {",
                    "  a: string;",
                    "}",
                    "export type B = 1 | 2;"
                ]
            ),
            own(&[])
        );
        assert_eq!(names("a.ts", &["const a = b();"]), None, "it runs");
        assert_eq!(names("a.ts", &["function a() {", "}", "a();"]), None);
        assert_eq!(names("a.ts", &["function a() {"]), None, "cut off");
        assert_eq!(
            names("a.ts", &["  a();"]),
            own(&[]).filter(|_| false),
            "inside something"
        );
        assert_eq!(
            names(
                "a.rs",
                &[
                    "/// What for.",
                    "pub(crate) async fn go(a: A) -> B {",
                    "    b",
                    "}"
                ]
            ),
            own(&["go"])
        );
        assert_eq!(
            names("a.rs", &["#[get(\"/\")]", "fn a() {}"]),
            None,
            "an attribute can do anything"
        );
        assert_eq!(names("a.css", &[".a {", "}"]), None);
    }

    #[test]
    fn knows_new_step_definitions() {
        let new = [
            "",
            "/** What for. */",
            r#"Given("a", (ctx) => {"#,
            "  go();",
            "});",
            r#"When("b", go);"#,
        ];
        assert!(hunk(Touch::After(3), &[], &new).adds_steps_only());
        assert!(
            !hunk(
                Touch::After(3),
                &[],
                &["const a = 1;", r#"Given("a", go);"#]
            )
            .adds_steps_only()
        );
        assert!(!hunk(Touch::Lines(3, 3), &[], &new[..5]).adds_steps_only());
    }

    #[test]
    fn compares_selectors() {
        let same = |removed: &[&str], added: &[&str]| {
            hunk(Touch::Lines(1, 1), removed, added).same_selectors()
        };
        assert!(same(
            &["  color: red;"],
            &["  color: blue;", "  margin: 0;"]
        ));
        assert!(same(&[".a { color: red; }"], &[".a { color: blue; }"]));
        assert!(!same(&[".a { color: red; }"], &[".a, .b { color: red; }"]));
        assert!(!same(&["  a:hover,"], &["  a:focus,"]));
        assert!(!same(&["  color: red;"], &["  color: red;", "}", ".b {"]));
    }

    #[test]
    fn reads_the_names_of_added_rules() {
        let rules = |added: &[&str]| hunk(Touch::After(1), &[], added).added_rules();
        assert_eq!(
            rules(&["/* x */", ".card > p, #top.wide {", "  color: red;", "}"]),
            Some(vec![vec!["card".into()], vec!["top".into(), "wide".into()]])
        );
        assert_eq!(rules(&["p { margin: 0.5rem; }"]), Some(vec![vec![]]));
        assert_eq!(rules(&["@media print { .a { margin: 0; } }"]), None);
        assert_eq!(rules(&["  color: red;"]), None);
        assert_eq!(rules(&[".a {"]), None, "cut off");
    }

    #[test]
    fn sees_where_a_new_file_is_used() {
        assert!(mentions(
            r#"import { a } from "./views/rating.ts";"#,
            "src/views/rating.ts"
        ));
        assert!(mentions(
            "import a from './views/rating'",
            "src/views/rating.tsx"
        ));
        assert!(mentions("pub mod rating;", "src/rating.rs"));
        assert!(!mentions("// the rating of a game", "src/rating.rs"));
    }
}
