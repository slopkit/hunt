//! Tapes: VHS scripts with Hunt's expectations.
//!
//! A Tape is a [VHS](https://github.com/charmbracelet/vhs) `.tape` file. Hunt
//! reads it to learn which commands it submits (the text typed before each
//! `Enter`) and which of them are hidden, takes out its own directives and the
//! `Output`/`Screenshot` paths, and hands the rest to VHS unchanged:
//!
//! ```text
//! Type "mycli --download"
//! Enter
//! ExpectExit 0                  # exit status of the last command
//! Expect "saved out.txt"        # its output contains the text
//! Expect /\d+ bytes/            # or matches the regex
//! ExpectNot "warning"           # or does not
//! ```
//!
//! An expectation is checked against the recording after the Tape ran, but
//! Hunt also inserts a VHS `Wait` before the first expectation of a command,
//! so the command has finished before the Tape types the next one.

use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use regex::Regex;
use serde::Serialize;

/// A parsed Tape.
#[derive(Debug, Clone)]
pub struct Tape {
    pub path: PathBuf,
    /// The file name without `.tape`.
    pub name: String,
    /// The VHS lines to run: Hunt directives, `Output` and `Source` removed
    /// (sourced Tapes are inlined), `Screenshot` paths replaced by `{{dir}}/<file>`.
    pub lines: Vec<String>,
    /// File names from `Output` lines, e.g. `demo.gif`, `demo.cast`, `frames/`.
    pub outputs: Vec<String>,
    /// `Set Shell`, default `bash`.
    pub shell: String,
    pub commands: Vec<TapeCommand>,
    pub expectations: Vec<Expectation>,
}

/// One command the Tape submits: the text typed before an `Enter`.
#[derive(Debug, Clone, Serialize)]
pub struct TapeCommand {
    pub index: usize,
    /// What was typed, or `None` when keys Hunt cannot follow (Tab, arrows)
    /// changed the line.
    pub text: Option<String>,
    /// Typed between `Hide` and `Show`: setup, squashed out of the recording.
    pub hidden: bool,
    /// `file:line` of the `Enter`.
    pub at: String,
}

impl TapeCommand {
    pub fn label(&self) -> String {
        self.text
            .clone()
            .unwrap_or_else(|| format!("command {}", self.index + 1))
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Expectation {
    /// Index of the command it checks.
    pub command: usize,
    /// `file:line` of the directive.
    pub at: String,
    pub kind: ExpectKind,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ExpectKind {
    /// `Expect "text"` or `Expect /regex/`: the output contains or matches it.
    Output { pattern: Pattern },
    /// `ExpectNot ...`: the output does not.
    NoOutput { pattern: Pattern },
    /// `ExpectExit N`.
    Exit { code: i32 },
}

#[derive(Debug, Clone)]
pub enum Pattern {
    Text(String),
    Regex(Regex),
}

impl Pattern {
    pub fn is_match(&self, text: &str) -> bool {
        match self {
            Pattern::Text(t) => text.contains(t.as_str()),
            Pattern::Regex(r) => r.is_match(text),
        }
    }
}

impl fmt::Display for Pattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Pattern::Text(t) => write!(f, "{t:?}"),
            Pattern::Regex(r) => write!(f, "/{}/", r.as_str()),
        }
    }
}

impl Serialize for Pattern {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl fmt::Display for ExpectKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExpectKind::Output { pattern } => write!(f, "Expect {pattern}"),
            ExpectKind::NoOutput { pattern } => write!(f, "ExpectNot {pattern}"),
            ExpectKind::Exit { code } => write!(f, "ExpectExit {code}"),
        }
    }
}

/// A starter Tape (`hunt create tape`) titled `title`.
pub fn template(title: &str) -> String {
    format!(
        "# {title}: VHS types this into a recorded shell; `hunt tape run` checks the\n\
         # expectations. Tape commands: https://github.com/charmbracelet/vhs#vhs-command-reference\n\
         Set Shell bash\n\
         Set Width 1000\n\
         Set Height 500\n\
         Set TypingSpeed 40ms\n\
         \n\
         Type \"echo hello\"\n\
         Enter\n\
         ExpectExit 0\n\
         Expect \"hello\"\n\
         Sleep 1s\n"
    )
}

/// Placeholder in [`Tape::lines`] for the recording directory.
pub const DIR: &str = "{{dir}}";

/// Reads and parses a Tape. `wait_secs` is the timeout of the `Wait` Hunt
/// inserts before expectations (0: insert none).
pub fn load(path: &Path, wait_secs: u64) -> Result<Tape> {
    let mut p = Parser::new(wait_secs);
    p.file(path)?;
    Ok(p.finish(path))
}

/// Parses Tape text as if it were the file `path` (for tests and tools).
pub fn parse(path: &Path, text: &str, wait_secs: u64) -> Result<Tape> {
    let mut p = Parser::new(wait_secs);
    p.text(path, text)?;
    Ok(p.finish(path))
}

struct Parser {
    lines: Vec<String>,
    outputs: Vec<String>,
    shell: String,
    commands: Vec<TapeCommand>,
    expectations: Vec<Expectation>,
    /// The line being typed; `None` once keys Hunt cannot follow touched it.
    buffer: Option<String>,
    clipboard: String,
    hidden: bool,
    /// Whether a `Wait` followed the last submitted command.
    waited: bool,
    wait_secs: u64,
    depth: usize,
}

impl Parser {
    fn new(wait_secs: u64) -> Self {
        Parser {
            lines: Vec::new(),
            outputs: Vec::new(),
            shell: "bash".into(),
            commands: Vec::new(),
            expectations: Vec::new(),
            buffer: Some(String::new()),
            clipboard: String::new(),
            hidden: false,
            waited: true,
            wait_secs,
            depth: 0,
        }
    }

    fn finish(self, path: &Path) -> Tape {
        Tape {
            path: path.to_path_buf(),
            name: path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("tape")
                .to_string(),
            lines: self.lines,
            outputs: self.outputs,
            shell: self.shell,
            commands: self.commands,
            expectations: self.expectations,
        }
    }

    fn file(&mut self, path: &Path) -> Result<()> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        self.text(path, &text)
    }

    fn text(&mut self, path: &Path, text: &str) -> Result<()> {
        for (n, raw) in text.lines().enumerate() {
            let at = format!("{}:{}", path.display(), n + 1);
            self.line(path, raw, &at).with_context(|| at.clone())?;
        }
        Ok(())
    }

    fn line(&mut self, path: &Path, raw: &str, at: &str) -> Result<()> {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            self.lines.push(raw.to_string());
            return Ok(());
        }
        let (word, rest) = split_word(line);
        // `Type@100ms`, `Enter@1s`, `Wait+Screen@5s`: the command is the part
        // before `@` and `+` (except Ctrl+/Alt+/Shift+ key chords).
        let base = word.split('@').next().unwrap_or(word);
        let command = if base.starts_with("Ctrl+")
            || base.starts_with("Alt+")
            || base.starts_with("Shift+")
        {
            base
        } else {
            base.split('+').next().unwrap_or(base)
        };
        match command {
            "Expect" | "ExpectNot" | "ExpectExit" => return self.expect(command, rest, at),
            "Output" => {
                let file = unquote(rest).context("Output needs a path")?;
                let name = Path::new(&file)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .context("Output needs a file name")?
                    .to_string();
                let name = if file.ends_with('/') {
                    format!("{name}/")
                } else {
                    name
                };
                self.outputs.push(name);
                return Ok(());
            }
            "Source" => {
                let file = unquote(rest).context("Source needs a path")?;
                let included = path.parent().unwrap_or(Path::new(".")).join(file);
                if self.depth > 8 {
                    bail!("Source nests too deeply");
                }
                self.depth += 1;
                self.file(&included)?;
                self.depth -= 1;
                return Ok(());
            }
            "Screenshot" => {
                let file = unquote(rest).context("Screenshot needs a path")?;
                let name = Path::new(&file)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .context("Screenshot needs a file name")?;
                self.lines.push(format!("Screenshot \"{DIR}/{name}\""));
                return Ok(());
            }
            "Set" => {
                let (setting, value) = split_word(rest);
                if setting == "Shell" {
                    self.shell = unquote(value).unwrap_or_else(|| value.to_string());
                }
            }
            "Hide" => self.hidden = true,
            "Show" => self.hidden = false,
            "Wait" => self.waited = true,
            "Type" => {
                let text = unquote(rest).context("Type needs a string")?;
                if let Some(b) = &mut self.buffer {
                    b.push_str(&text);
                }
            }
            "Copy" => self.clipboard = unquote(rest).unwrap_or_default(),
            "Paste" => {
                let clip = self.clipboard.clone();
                if let Some(b) = &mut self.buffer {
                    b.push_str(&clip);
                }
            }
            "Space" => {
                let n = count(rest);
                if let Some(b) = &mut self.buffer {
                    b.push_str(&" ".repeat(n));
                }
            }
            "Backspace" => {
                let n = count(rest);
                if let Some(b) = &mut self.buffer {
                    for _ in 0..n {
                        b.pop();
                    }
                }
            }
            "Enter" => {
                let n = count(rest);
                for i in 0..n {
                    // Only the first Enter submits what was typed; the others
                    // submit empty lines, which run nothing.
                    let typed = self.buffer.replace(String::new());
                    let empty = typed.as_deref().is_some_and(|t| t.trim().is_empty());
                    if i == 0 && !empty {
                        self.commands.push(TapeCommand {
                            index: self.commands.len(),
                            text: typed.map(|t| t.trim().to_string()),
                            hidden: self.hidden,
                            at: at.to_string(),
                        });
                        self.waited = false;
                    }
                }
            }
            "Ctrl+C" | "Ctrl+U" => self.buffer = Some(String::new()),
            "Ctrl+W" => {
                if let Some(b) = &mut self.buffer {
                    let trimmed = b.trim_end().len();
                    b.truncate(trimmed);
                    let cut = b.rfind(' ').map(|i| i + 1).unwrap_or(0);
                    b.truncate(cut);
                }
            }
            "Ctrl+L" | "Sleep" | "Require" | "Env" | "ScrollUp" | "ScrollDown" | "PageUp"
            | "PageDown" => {}
            // Keys that move the cursor or complete: Hunt no longer knows the line.
            "Tab" | "Up" | "Down" | "Left" | "Right" | "Escape" | "Delete" | "Insert" | "Home"
            | "End" => self.buffer = None,
            other
                if other.starts_with("Ctrl+")
                    || other.starts_with("Alt+")
                    || other.starts_with("Shift+") =>
            {
                self.buffer = None
            }
            _ => {}
        }
        self.lines.push(raw.to_string());
        Ok(())
    }

    fn expect(&mut self, command: &str, rest: &str, at: &str) -> Result<()> {
        let Some(last) = self.commands.last() else {
            bail!("{command} before any command was submitted with Enter");
        };
        let kind = match command {
            "ExpectExit" => ExpectKind::Exit {
                code: rest
                    .trim()
                    .parse()
                    .with_context(|| format!("ExpectExit needs a number, not {rest:?}"))?,
            },
            "Expect" => ExpectKind::Output {
                pattern: pattern(rest)?,
            },
            _ => ExpectKind::NoOutput {
                pattern: pattern(rest)?,
            },
        };
        if !self.waited && self.wait_secs > 0 {
            // The command must finish before the Tape goes on: wait for the prompt.
            self.lines.push(format!("Wait@{}s", self.wait_secs));
            self.waited = true;
        }
        self.expectations.push(Expectation {
            command: last.index,
            at: at.to_string(),
            kind,
        });
        Ok(())
    }
}

fn split_word(s: &str) -> (&str, &str) {
    match s.find(char::is_whitespace) {
        Some(i) => (&s[..i], s[i..].trim()),
        None => (s, ""),
    }
}

/// A VHS repeat count (`Enter 3`), default 1.
fn count(rest: &str) -> usize {
    rest.split_whitespace()
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(1)
}

/// The string in `"..."`, `'...'` or `` `...` ``, or a bare word.
fn unquote(s: &str) -> Option<String> {
    let s = s.trim();
    let first = s.chars().next()?;
    if matches!(first, '"' | '\'' | '`') {
        let end = s[1..].find(first)? + 1;
        return Some(s[1..end].to_string());
    }
    Some(s.split_whitespace().next()?.to_string())
}

fn pattern(rest: &str) -> Result<Pattern> {
    let rest = rest.trim();
    if let Some(body) = rest.strip_prefix('/') {
        let end = body.rfind('/').context("a regex ends with /")?;
        let re = Regex::new(&body[..end])
            .with_context(|| format!("invalid regex /{}/", &body[..end]))?;
        return Ok(Pattern::Regex(re));
    }
    let text = unquote(rest).context("Expect needs \"text\" or /regex/")?;
    if !matches!(rest.chars().next(), Some('"' | '\'' | '`')) {
        bail!("quote the text: Expect \"{rest}\"");
    }
    Ok(Pattern::Text(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tape(text: &str) -> Tape {
        parse(Path::new("t.tape"), text, 15).unwrap()
    }

    #[test]
    fn commands_and_expectations() {
        let t = tape(
            "Output demo.gif\nOutput out/demo.cast\nSet Shell bash\nHide\nType \"cd /tmp\"\nEnter\nShow\n\
             Type@50ms \"mycli --download\"\nEnter\nExpectExit 0\nExpect \"saved\"\nExpectNot /error/i\n\
             Type 'rm out.txt'\nEnter 2\nWait\nExpectExit 0\n",
        );
        assert_eq!(t.outputs, ["demo.gif", "demo.cast"]);
        let texts: Vec<_> = t
            .commands
            .iter()
            .map(|c| (c.text.clone().unwrap(), c.hidden))
            .collect();
        assert_eq!(
            texts,
            [
                ("cd /tmp".to_string(), true),
                ("mycli --download".into(), false),
                ("rm out.txt".into(), false)
            ]
        );
        assert_eq!(t.expectations.len(), 4);
        assert_eq!(t.expectations[0].command, 1);
        assert_eq!(t.expectations[3].command, 2);
        // A Wait is inserted once before the first expectation of command 1,
        // none for command 2 (the Tape waits itself).
        let waits = t.lines.iter().filter(|l| l.starts_with("Wait")).count();
        assert_eq!(waits, 2);
        assert!(t.lines.iter().any(|l| l == "Wait@15s"));
        assert!(
            !t.lines
                .iter()
                .any(|l| l.contains("Expect") || l.starts_with("Output"))
        );
    }

    #[test]
    fn editing_keys() {
        let t = tape(
            "Type \"echo helo\"\nBackspace 1\nType \"lo\"\nEnter\nType \"ls\"\nTab\nEnter\nType \"x\"\nCtrl+C\nType \"y\"\nEnter\n",
        );
        let texts: Vec<_> = t.commands.iter().map(|c| c.text.clone()).collect();
        assert_eq!(
            texts,
            [Some("echo hello".to_string()), None, Some("y".into())]
        );
    }

    #[test]
    fn bad_directives() {
        assert!(parse(Path::new("t.tape"), "Expect \"x\"\n", 15).is_err());
        assert!(parse(Path::new("t.tape"), "Type \"a\"\nEnter\nExpect bare\n", 15).is_err());
        assert!(parse(Path::new("t.tape"), "Type \"a\"\nEnter\nExpectExit x\n", 15).is_err());
    }

    #[test]
    fn regex_and_text() {
        let t = tape("Type \"a\"\nEnter\nExpect /\\d+ bytes/\nExpect \"ok\"\n");
        match &t.expectations[0].kind {
            ExpectKind::Output { pattern } => assert!(pattern.is_match("12 bytes")),
            _ => panic!(),
        }
        assert_eq!(t.expectations[1].kind.to_string(), "Expect \"ok\"");
    }
}
