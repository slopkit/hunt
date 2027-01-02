//! Tells code from texts and comments in JavaScript, TypeScript and Rust, line by line. It knows
//! strings, templates, comments and, by what stands before them, regular expressions.

/// One line of a source file.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Line {
    /// The line with spaces for comments and for what is in texts.
    pub code: String,
    /// Texts without spaces, such as a key or an address.
    pub keys: Vec<String>,
    /// Texts with spaces: words for people, SQL, HTML. Of one that goes over several lines, this line's part.
    pub texts: Vec<String>,
    /// The line (from 0) with the start of the text that goes on here.
    pub inside: Option<usize>,
}

#[derive(Debug, PartialEq)]
enum Mode {
    /// With the braces that are open, inside `${…}`.
    Code(usize),
    Comment(usize),
    /// What ends it, whether it can go over lines, and the line where it began.
    Text {
        end: Vec<char>,
        raw: bool,
        template: bool,
        from: usize,
    },
}

pub fn lines(text: &str, rust: bool) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let mut modes = vec![Mode::Code(0)];
    // The last character of code, which says what a `/` means.
    let mut last = ' ';
    for (n, line) in text.lines().enumerate() {
        let chars: Vec<char> = line.chars().collect();
        let mut now = Line::default();
        if let Some(Mode::Text { from, .. }) = modes.last() {
            now.inside = Some(*from);
        }
        let mut literal = String::new();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            let next = chars.get(i + 1).copied().unwrap_or(' ');
            let depth = modes.len();
            // The first mode stays.
            let Some(mode) = modes.last_mut() else { break };
            match mode {
                Mode::Comment(deep) => {
                    now.code.push(' ');
                    if c == '*' && next == '/' {
                        now.code.push(' ');
                        i += 1;
                        *deep -= 1;
                        if *deep == 0 {
                            modes.pop();
                        }
                    } else if rust && c == '/' && next == '*' {
                        now.code.push(' ');
                        i += 1;
                        *deep += 1;
                    }
                }
                Mode::Text {
                    end, raw, template, ..
                } => {
                    let (raw, template) = (*raw, *template);
                    if c == '\\' && !raw {
                        literal.push(c);
                        literal.push(next);
                        now.code.push_str("  ");
                        i += 2;
                        continue;
                    }
                    if chars[i..].starts_with(end) {
                        let n = end.len();
                        now.code.extend(end.iter());
                        i += n;
                        keep(&mut now, &mut literal, false);
                        modes.pop();
                        last = '"';
                        continue;
                    }
                    if template && c == '$' && next == '{' {
                        keep(&mut now, &mut literal, true);
                        now.code.push_str("${");
                        modes.push(Mode::Code(0));
                        last = '{';
                        i += 2;
                        continue;
                    }
                    literal.push(c);
                    now.code.push(' ');
                }
                Mode::Code(braces) => {
                    if c == '/' && next == '/' {
                        break;
                    }
                    if c == '/' && next == '*' {
                        now.code.push_str("  ");
                        modes.push(Mode::Comment(1));
                        i += 2;
                        continue;
                    }
                    if c == '}' && *braces == 0 && depth > 1 {
                        now.code.push('}');
                        modes.pop();
                        i += 1;
                        continue;
                    }
                    match c {
                        '{' => *braces += 1,
                        '}' => *braces = braces.saturating_sub(1),
                        _ => {}
                    }
                    if let Some((skip, text)) = starts(&chars[i..], rust, n) {
                        now.code.extend(&chars[i..i + skip]);
                        modes.push(text);
                        i += skip;
                        continue;
                    }
                    if !rust && c == '/' && (last == ' ' || "(,=:[!&|?{};+-*%<>~^n".contains(last))
                    {
                        i = after_regex(&chars, i);
                        now.code.push_str("/ /");
                        last = '/';
                        continue;
                    }
                    now.code.push(c);
                    if !c.is_whitespace() {
                        // `return /x/`, but not `n / 2`.
                        last = if c == 'n' && !now.code.ends_with("return") {
                            'x'
                        } else {
                            c
                        };
                    }
                }
            }
            i += 1;
        }
        match modes.last() {
            // A text in quotes ends with its line.
            Some(Mode::Text {
                end,
                raw: false,
                template: false,
                ..
            }) if !rust && end.len() == 1 && !line.ends_with('\\') => {
                modes.pop();
                keep(&mut now, &mut literal, false);
            }
            Some(Mode::Text { .. }) => keep(&mut now, &mut literal, true),
            _ => {}
        }
        out.push(now);
    }
    out
}

fn keep(line: &mut Line, literal: &mut String, part: bool) {
    let text = std::mem::take(literal);
    if text.trim().is_empty() {
        return;
    }
    if text.contains(char::is_whitespace) || part && line.inside.is_some() {
        line.texts.push(text);
    } else {
        line.keys.push(text);
    }
}

/// Whether a text starts here: how long its opening is.
fn starts(at: &[char], rust: bool, line: usize) -> Option<(usize, Mode)> {
    let text = |skip: usize, end: Vec<char>, raw: bool, template: bool| {
        Some((
            skip,
            Mode::Text {
                end,
                raw,
                template,
                from: line,
            },
        ))
    };
    match at[0] {
        '"' => text(1, vec!['"'], false, false),
        '\'' if !rust => text(1, vec!['\''], false, false),
        // A character, and not the name of a lifetime.
        '\'' if at.get(1) == Some(&'\\') || at.get(2) == Some(&'\'') => {
            text(1, vec!['\''], false, false)
        }
        '`' if !rust => text(1, vec!['`'], false, true),
        'r' if rust => {
            let marks = at[1..].iter().take_while(|c| **c == '#').count();
            (at.get(1 + marks) == Some(&'"')).then_some(())?;
            let end = std::iter::once('"')
                .chain(std::iter::repeat_n('#', marks))
                .collect();
            text(2 + marks, end, true, false)
        }
        _ => None,
    }
}

/// The index after a regular expression that starts at `from`, or after one `/` when it does not end.
fn after_regex(chars: &[char], from: usize) -> usize {
    let (mut i, mut class) = (from + 1, false);
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 1,
            '[' => class = true,
            ']' => class = false,
            '/' if !class => return i + 1,
            _ => {}
        }
        i += 1;
    }
    from + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_code_from_texts() {
        let text = "const a = \"b c\" + 'd'; // e\nconst f = `g ${h(\"i\")} j\n  k: l\n` + m; /* n\n o */ p(/[\"'`]/.test(q) / 2);\nreturn /r\\/s/;";
        let all = lines(text, false);
        let code: Vec<String> = all
            .iter()
            .map(|l| l.code.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect();
        assert_eq!(
            code,
            [
                "const a = \" \" + ' ';",
                "const f = ` ${h(\" \")}",
                "",
                "` + m;",
                "p(/ /.test(q) / 2);",
                "return / /;"
            ]
        );
        assert_eq!(
            (all[0].keys.as_slice(), all[0].texts.as_slice()),
            (["d".to_string()].as_slice(), ["b c".to_string()].as_slice())
        );
        assert_eq!(all[1].keys, ["i"]);
        assert_eq!(all[2].inside, Some(1));
        assert_eq!(all[2].texts, ["  k: l"]);
        assert_eq!(all[4].inside, None);
    }

    #[test]
    fn knows_rust() {
        let text =
            "fn a<'b>(c: &'b str) -> char { '\"' }\nlet d = r#\"SELECT \"e\"\n  FROM f\"#; // g";
        let all = lines(text, true);
        assert_eq!(
            all[0].code.trim_end(),
            "fn a<'b>(c: &'b str) -> char { ' ' }"
        );
        assert_eq!(all[2].inside, Some(1));
        assert_eq!(all[2].texts, ["  FROM f"]);
        assert!(all[2].code.trim().starts_with("\"#;"));
    }
}
