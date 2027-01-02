//! Source maps: which line of which file a place in a built script came from.

use serde::Deserialize;

/// A place in the built script (0-based) and the one it was made from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Token {
    pub line: u32,
    pub column: u32,
    pub source: usize,
    /// 0-based line in the source.
    pub source_line: u32,
}

#[derive(Debug, Clone, Default)]
pub struct SourceMap {
    pub sources: Vec<String>,
    /// The sources' text, where the map carries it.
    pub contents: Vec<Option<String>>,
    /// In the order of the built script.
    pub tokens: Vec<Token>,
}

impl SourceMap {
    /// Reads a version 3 map. `None` for one that Hunt cannot read, such as an index map.
    pub fn parse(text: &str) -> Option<SourceMap> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            version: u32,
            #[serde(default)]
            source_root: Option<String>,
            sources: Vec<Option<String>>,
            #[serde(default)]
            sources_content: Vec<Option<String>>,
            mappings: String,
        }
        // Some servers put a line in front that stops a script from including the map.
        let raw: Raw =
            serde_json::from_str(text.strip_prefix(")]}'").unwrap_or(text).trim_start()).ok()?;
        if raw.version != 3 {
            return None;
        }
        let root = raw.source_root.unwrap_or_default();
        let sources: Vec<String> = raw
            .sources
            .into_iter()
            .map(|s| format!("{root}{}", s.unwrap_or_default()))
            .collect();
        let mut contents = raw.sources_content;
        contents.resize(sources.len(), None);
        let mut tokens = Vec::new();
        let (mut source, mut source_line) = (0i64, 0i64);
        for (line, mappings) in raw.mappings.split(';').enumerate() {
            let mut column = 0i64;
            for segment in mappings.split(',').filter(|s| !s.is_empty()) {
                let (fields, n) = decode(segment)?;
                column += fields[0];
                // A segment of one field is code that comes from no source.
                if n < 4 {
                    continue;
                }
                source += fields[1];
                source_line += fields[2];
                let at = usize::try_from(source)
                    .ok()
                    .filter(|s| *s < sources.len())?;
                tokens.push(Token {
                    line: line as u32,
                    column: u32::try_from(column).ok()?,
                    source: at,
                    source_line: u32::try_from(source_line).ok()?,
                });
            }
        }
        tokens.sort_by_key(|t| (t.line, t.column));
        Some(SourceMap {
            sources,
            contents,
            tokens,
        })
    }
}

/// The numbers of one segment (base64 VLQ), and how many there are.
fn decode(segment: &str) -> Option<([i64; 5], usize)> {
    let (mut out, mut n) = ([0i64; 5], 0);
    let (mut value, mut shift) = (0i64, 0);
    for b in segment.bytes() {
        let digit = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        if shift > 30 {
            return None;
        }
        value |= i64::from(digit & 31) << shift;
        shift += 5;
        if digit & 32 == 0 {
            *out.get_mut(n)? = if value & 1 == 1 {
                -(value >> 1)
            } else {
                value >> 1
            };
            n += 1;
            (value, shift) = (0, 0);
        }
    }
    (shift == 0 && n > 0).then_some((out, n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_segments() {
        assert_eq!(decode("AAAA"), Some(([0, 0, 0, 0, 0], 4)));
        assert_eq!(decode("gBD"), Some(([16, -1, 0, 0, 0], 2)));
        assert_eq!(decode("g"), None, "cut off");
        assert_eq!(decode("A!"), None);
    }

    #[test]
    fn follows_lines_and_sources() {
        let map = SourceMap::parse(r#"{"version":3,"sourceRoot":"src/","sources":["a.ts","b.ts"],"sourcesContent":["x"],"mappings":"AAAA,IACE;ACDF,E"}"#).unwrap();
        assert_eq!(map.sources, ["src/a.ts", "src/b.ts"]);
        assert_eq!(map.contents, [Some("x".to_string()), None]);
        assert_eq!(
            map.tokens,
            [
                Token {
                    line: 0,
                    column: 0,
                    source: 0,
                    source_line: 0
                },
                Token {
                    line: 0,
                    column: 4,
                    source: 0,
                    source_line: 1
                },
                Token {
                    line: 1,
                    column: 0,
                    source: 1,
                    source_line: 0
                },
            ]
        );
    }

    #[test]
    fn refuses_what_it_cannot_read() {
        assert!(SourceMap::parse(r#"{"version":3,"sections":[]}"#).is_none());
        assert!(
            SourceMap::parse(r#"{"version":3,"sources":["a"],"mappings":"ACAA"}"#).is_none(),
            "a source that is not there"
        );
        assert!(SourceMap::parse("<!doctype html>").is_none());
    }
}
