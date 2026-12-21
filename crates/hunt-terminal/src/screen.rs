//! Turns a command's raw terminal output into the text a person would read.
//!
//! Not a full terminal emulator: output is drawn on an unbounded page that
//! starts where the command started. Carriage returns, backspaces, cursor
//! moves and line erases are applied, so a progress bar that redraws one line
//! ends as its last state; colors and other escape sequences are dropped.

/// The text `raw` leaves on the page, trailing blanks trimmed.
pub fn render(raw: &str) -> String {
    let mut page = Page::default();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                Some('[') => {
                    let mut params = String::new();
                    let mut fin = None;
                    for c in chars.by_ref() {
                        if ('\x40'..='\x7e').contains(&c) {
                            fin = Some(c);
                            break;
                        }
                        params.push(c);
                    }
                    if let Some(f) = fin {
                        page.csi(&params, f);
                    }
                }
                // OSC, DCS, APC, PM, SOS: skip to BEL or ST.
                Some(']' | 'P' | '_' | '^' | 'X') => {
                    while let Some(c) = chars.next() {
                        if c == '\x07' {
                            break;
                        }
                        if c == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                // Character set selection: one more byte.
                Some('(' | ')' | '*' | '+' | '#' | '%') => {
                    chars.next();
                }
                _ => {}
            },
            '\r' => page.col = 0,
            '\n' => page.row += 1,
            '\x08' => page.col = page.col.saturating_sub(1),
            '\t' => page.col = (page.col / 8 + 1) * 8,
            c if c < ' ' || c == '\x7f' => {}
            c => page.put(c),
        }
    }
    page.text()
}

/// `raw` with escape sequences and control characters removed, nothing
/// redrawn: every character that was ever printed, in order.
pub fn strip(raw: &str) -> String {
    let mut out = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('\x40'..='\x7e').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']' | 'P' | '_' | '^' | 'X') => {
                    while let Some(c) = chars.next() {
                        if c == '\x07' || (c == '\x1b' && chars.peek() == Some(&'\\')) {
                            if c == '\x1b' {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                Some('(' | ')' | '*' | '+' | '#' | '%') => {
                    chars.next();
                }
                _ => {}
            },
            '\n' | '\t' => out.push(c),
            c if c < ' ' || c == '\x7f' => {}
            c => out.push(c),
        }
    }
    out
}

#[derive(Default)]
struct Page {
    lines: Vec<Vec<char>>,
    row: usize,
    col: usize,
}

impl Page {
    fn line(&mut self) -> &mut Vec<char> {
        while self.lines.len() <= self.row {
            self.lines.push(Vec::new());
        }
        &mut self.lines[self.row]
    }

    fn put(&mut self, c: char) {
        let col = self.col;
        let line = self.line();
        while line.len() < col {
            line.push(' ');
        }
        if col < line.len() {
            line[col] = c;
        } else {
            line.push(c);
        }
        self.col += 1;
    }

    fn csi(&mut self, params: &str, f: char) {
        // Private modes (`?2004h`) and the like change nothing on the page.
        if params.starts_with(['?', '>', '<', '=']) {
            return;
        }
        let nums: Vec<usize> = params.split(';').map(|p| p.parse().unwrap_or(0)).collect();
        let n = nums.first().copied().unwrap_or(0).max(1);
        match f {
            'A' => self.row = self.row.saturating_sub(n),
            'B' | 'E' => {
                self.row += n;
                if f == 'E' {
                    self.col = 0;
                }
            }
            'F' => {
                self.row = self.row.saturating_sub(n);
                self.col = 0;
            }
            'C' => self.col += n,
            'D' => self.col = self.col.saturating_sub(n),
            'G' => self.col = n - 1,
            'H' | 'f' => {
                self.row = nums.first().copied().unwrap_or(1).max(1) - 1;
                self.col = nums.get(1).copied().unwrap_or(1).max(1) - 1;
            }
            'K' => {
                let col = self.col;
                let mode = nums.first().copied().unwrap_or(0);
                let line = self.line();
                match mode {
                    0 => line.truncate(col),
                    1 => line.iter_mut().take(col + 1).for_each(|c| *c = ' '),
                    _ => line.clear(),
                }
            }
            'J' => match nums.first().copied().unwrap_or(0) {
                0 => {
                    let col = self.col;
                    self.line().truncate(col);
                    self.lines.truncate(self.row + 1);
                }
                // The whole screen: what came before is gone.
                2 | 3 => {
                    self.lines.clear();
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn text(&self) -> String {
        let mut lines: Vec<String> = self
            .lines
            .iter()
            .map(|l| l.iter().collect::<String>().trim_end().to_string())
            .collect();
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        while lines.first().is_some_and(String::is_empty) {
            lines.remove(0);
        }
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_bar_ends_in_its_last_state() {
        let raw = "\x1b[32mdownloading\x1b[0m\r\n 10%\r 50%\r100%\r\nsaved out.txt\r\n";
        assert_eq!(render(raw), "downloading\n100%\nsaved out.txt");
        assert_eq!(strip(raw), "downloading\n 10% 50%100%\nsaved out.txt\n");
    }

    #[test]
    fn erase_and_cursor_moves() {
        assert_eq!(render("abc\x1b[2D\x1b[Kx\r\n"), "ax");
        assert_eq!(render("one\r\ntwo\r\n\x1b[2A\x1b[2KONE\r\n"), "ONE\ntwo");
        assert_eq!(render("old\x1b[H\x1b[2Jnew"), "new");
        assert_eq!(render("\x1b]133;D;0\x07\x1b[?2004hok"), "ok");
    }
}
