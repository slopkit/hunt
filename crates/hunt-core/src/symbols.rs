//! Who uses code that no Scenario is seen to run: constants, types, and the texts in a table of
//! texts. They stand outside functions, so a map only says which Scenarios loaded their file.
//! Here the name says more: the functions that have the name are known, and who ran them.
//!
//! This reads text and no syntax tree. Where it finds no name, or nobody who uses it, it gives up,
//! and the change counts for everyone that loaded the file. Code that puts a name together while
//! it runs (`texts[kind]`) is found by what it belongs to, or only at night.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use crate::change::{extension, is_script, names_in};
use crate::lexed::{self, Line};

/// The repository as it was when the map was made.
pub trait Sources {
    fn files(&self) -> Vec<String>;
    /// The texts of these files, by path. One that cannot be read is not there.
    fn texts(&self, paths: &[String]) -> HashMap<String, String>;
}

/// Uses of a name that are looked at. With more, the name is a common word.
const MOST_USES: usize = 600;
/// Names that are followed from one change.
const MOST_NAMES: usize = 100;

/// Where a name can stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Kind {
    /// In code, or alone in quotes.
    Code,
    /// In a query, too.
    Sql,
    /// The class or id of an element, which is always in quotes.
    Style,
}

type Name = (Kind, String);

/// What a line outside all functions belongs to.
#[derive(Debug, Clone, PartialEq)]
enum Owner {
    /// A declaration, or an entry of one.
    Name(Name),
    /// A type, an import or a comment: nothing that runs.
    Nothing,
    /// A statement that runs when the file is loaded.
    Load,
}

struct File {
    text: Vec<String>,
    lexed: Vec<Line>,
}

impl File {
    fn new(path: &str, text: &str) -> File {
        File {
            lexed: if is_code(path) {
                lexed::lines(text, is_rust(path))
            } else {
                Vec::new()
            },
            text: text.lines().map(String::from).collect(),
        }
    }
}

/// A place that has a word: in code, alone in quotes, or in a longer text.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Code,
    Key,
    Text,
}

pub struct Symbols {
    files: HashMap<String, File>,
    words: HashMap<String, Vec<(Rc<str>, u32, Place)>>,
    done: RefCell<HashMap<Name, Option<Found>>>,
}

/// Who runs the code at a line: `None` when it stands outside every function that is known.
/// Line 0 is for everyone that has the file.
pub type Runs<'a> = &'a dyn Fn(&str, u32) -> Option<BTreeSet<usize>>;
type Found = (BTreeSet<usize>, usize);

impl Symbols {
    /// Of these files, by path.
    pub fn of(texts: &HashMap<String, String>) -> Self {
        let files: HashMap<String, File> = texts
            .iter()
            .map(|(path, text)| (path.clone(), File::new(path, text)))
            .collect();
        let mut words: HashMap<String, Vec<(Rc<str>, u32, Place)>> = HashMap::new();
        for (path, file) in &files {
            let path: Rc<str> = path.as_str().into();
            let mut add = |line: usize, text: &str, place: Place| {
                for word in split(text) {
                    let all = words.entry(word.into()).or_default();
                    if all
                        .last()
                        .is_none_or(|last| *last != (path.clone(), line as u32 + 1, place))
                    {
                        all.push((path.clone(), line as u32 + 1, place));
                    }
                }
            };
            for (n, line) in file.lexed.iter().enumerate() {
                add(n, &line.code, Place::Code);
                line.keys.iter().for_each(|k| add(n, k, Place::Key));
                line.texts.iter().for_each(|t| add(n, t, Place::Text));
            }
            // Styles do not use a name, they are found by it.
            if extension(&path) == "html" {
                file.text
                    .iter()
                    .enumerate()
                    .for_each(|(n, line)| add(n, line, Place::Key));
            }
        }
        Symbols {
            files,
            words,
            done: RefCell::default(),
        }
    }

    pub fn text(&self, path: &str) -> Option<&[String]> {
        self.files.get(path).map(|f| f.text.as_slice())
    }

    /// Those that can see a change of this line, which is in the repository as the map knows it.
    pub fn of_line(&self, path: &str, line: u32, runs: Runs) -> Option<BTreeSet<usize>> {
        let file = self.files.get(path)?;
        self.of_owners(
            path,
            owners(path, file, line.checked_sub(1)? as usize)?,
            runs,
            false,
        )
    }

    /// Those that can see lines that were put in after `line`.
    pub fn of_added(
        &self,
        path: &str,
        line: u32,
        added: &[String],
        runs: Runs,
    ) -> Option<BTreeSet<usize>> {
        let mut text: Vec<String> = self
            .text(path)?
            .iter()
            .take(line as usize)
            .cloned()
            .collect();
        let start = text.len();
        text.extend(added.iter().cloned());
        let file = File::new(path, &text.join("\n"));
        let mut out = BTreeSet::new();
        let mut before = None;
        for at in start..file.lexed.len() {
            let all = owners(path, &file, at)?;
            if before.as_ref() != Some(&all) {
                out.extend(self.of_owners(path, all.clone(), runs, true)?);
                before = Some(all);
            }
        }
        Some(out)
    }

    /// The innermost name that somebody uses says it. What is new and unused is harmless.
    fn of_owners(
        &self,
        path: &str,
        owners: Vec<Owner>,
        runs: Runs,
        new: bool,
    ) -> Option<BTreeSet<usize>> {
        if let [Owner::Name(name), ..] = owners.as_slice()
            && new
            && self.uses(name).is_some_and(|all| all.is_empty())
        {
            return Some(BTreeSet::new());
        }
        if owners.contains(&Owner::Load) && !matches!(owners[0], Owner::Name((Kind::Sql, _))) {
            return None;
        }
        self.followed(path, owners, runs, &mut BTreeSet::new())
            .filter(|(_, places)| *places > 0)
            .map(|(ids, _)| ids)
    }

    /// Who runs code that has one of the names, from the first one that anybody has, and how many places that is.
    fn followed(
        &self,
        path: &str,
        owners: Vec<Owner>,
        runs: Runs,
        seen: &mut BTreeSet<Name>,
    ) -> Option<Found> {
        let mut unclear = false;
        let mut column: Option<Found> = None;
        for owner in owners {
            let sql = matches!(owner, Owner::Name((Kind::Sql, _)));
            // A query that has the table, or the column: the fewer of the two.
            if !sql && column.is_some() {
                return column;
            }
            let found = match owner {
                Owner::Nothing => Some((BTreeSet::new(), 1)),
                Owner::Load => Some((runs(path, 0).unwrap_or_default(), 1)),
                Owner::Name(name) => self.of_name(&name, runs, seen),
            };
            match found {
                Some((_, 0)) => {}
                Some(found) if sql => {
                    if column.as_ref().is_none_or(|c| found.0.len() < c.0.len()) {
                        column = Some(found);
                    }
                }
                Some(found) => return Some(found),
                // A common word says nothing, but who uses an entry also uses what it is in.
                None => unclear = true,
            }
        }
        if unclear && column.is_none() {
            None
        } else {
            Some(column.unwrap_or_default())
        }
    }

    /// The places that have the name as its kind does.
    fn uses(&self, (kind, name): &Name) -> Option<BTreeSet<(Rc<str>, u32)>> {
        let fits = |place: Place| match kind {
            Kind::Code => place != Place::Text,
            Kind::Sql => true,
            Kind::Style => place != Place::Code,
        };
        let all = self.words.get(name.trim_matches('-')).into_iter().flatten();
        let out: BTreeSet<(Rc<str>, u32)> = all
            .filter(|(.., place)| fits(*place))
            .map(|(path, line, _)| (path.clone(), *line))
            .collect();
        (out.len() <= MOST_USES).then_some(out)
    }

    fn of_name(&self, name: &Name, runs: Runs, seen: &mut BTreeSet<Name>) -> Option<Found> {
        let first = seen.is_empty();
        if first && let Some(known) = self.done.borrow().get(name) {
            return known.clone();
        }
        let found = self.look_up(name, runs, seen);
        // Further in, a name that was seen before is left out, so that answer is not a whole one.
        if first {
            self.done.borrow_mut().insert(name.clone(), found.clone());
        }
        found
    }

    fn look_up(&self, name: &Name, runs: Runs, seen: &mut BTreeSet<Name>) -> Option<Found> {
        let (mut out, mut places) = (BTreeSet::new(), 0);
        if !seen.insert(name.clone()) {
            return Some((out, 0));
        }
        if seen.len() > MOST_NAMES {
            return None;
        }
        for (path, line) in self.uses(name)? {
            if let Some(ids) = runs(&path, line) {
                out.extend(ids);
                places += 1;
                continue;
            }
            if !is_code(&path) {
                out.extend(runs(&path, 0)?);
                places += 1;
                continue;
            }
            let all = owners(&path, self.files.get(&*path)?, line as usize - 1)?;
            // Where it is declared, or stands in a type or an import.
            if all.iter().any(|o| {
                *o == Owner::Nothing || matches!(o, Owner::Name((_, other)) if *other == name.1)
            }) {
                continue;
            }
            let (found, more) = self.followed(&path, all, runs, seen)?;
            out.extend(found);
            places += more;
        }
        Some((out, places))
    }

    /// Those that can see a rule with these selectors: each needs one of its names to be there.
    pub fn of_selectors(&self, selectors: &[Vec<String>], runs: Runs) -> Option<BTreeSet<usize>> {
        let mut out = BTreeSet::new();
        for names in selectors {
            let mut fewest: Option<BTreeSet<usize>> = None;
            for name in names {
                // With no place at all, the name is put together while the page runs, or comes from elsewhere.
                let Some((found, 1..)) =
                    self.of_name(&(Kind::Style, name.clone()), runs, &mut BTreeSet::new())
                else {
                    continue;
                };
                if fewest.as_ref().is_none_or(|f| found.len() < f.len()) {
                    fewest = Some(found);
                }
            }
            out.extend(fewest?);
        }
        Some(out)
    }
}

/// The words of a text. A hyphen is part of a word, unless it is a minus.
fn split(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$' | '-')))
        .map(|w| w.trim_matches('-'))
        .filter(|w| !w.is_empty())
}

fn is_rust(path: &str) -> bool {
    extension(path) == "rs"
}

fn is_code(path: &str) -> bool {
    is_script(path) || is_rust(path)
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// What the line belongs to, from the inside out. `None` when that is unclear.
fn owners(path: &str, file: &File, at: usize) -> Option<Vec<Owner>> {
    if !is_code(path) {
        return None;
    }
    let mut out: Vec<Owner> = Vec::new();
    let mut add = |name: Name| {
        if !out.contains(&Owner::Name(name.clone())) {
            out.push(Owner::Name(name));
        }
    };
    let mut at = at;
    // In a text that began further up: its queries have names, and its words do not.
    if let Some(from) = file.lexed.get(at)?.inside {
        let mut column = false;
        for line in file.text[from..=at].iter().rev() {
            match sql_name(line.trim_start()) {
                Some((name, true)) => {
                    add((Kind::Sql, name));
                    break;
                }
                Some((name, false)) if !column => {
                    add((Kind::Sql, name));
                    column = true;
                }
                _ => {}
            }
        }
        at = from;
    } else if file.lexed[at].code.trim().is_empty() {
        return Some(vec![Owner::Nothing]);
    }
    let mut edge = usize::MAX;
    for (n, (line, lexed)) in file.text[..=at].iter().zip(&file.lexed).enumerate().rev() {
        let depth = indent(line);
        if lexed.inside.is_some() || lexed.code.trim().is_empty() || depth >= edge {
            continue;
        }
        let code = line.trim_start();
        // `});` and `] as const;` end what is above them.
        if code.starts_with(['}', ')', ']']) {
            edge = depth + 1;
            continue;
        }
        edge = depth;
        let found = if is_rust(path) {
            rust_name(code, depth == 0)
        } else {
            script_name(code, depth == 0)
        };
        match &found {
            Some(Owner::Nothing) => return Some(vec![Owner::Nothing]),
            Some(Owner::Name(name)) => add(name.clone()),
            _ => {}
        }
        if depth == 0 {
            if is_rust(path) {
                // A module in the same file. One for tests is not in the program.
                if code.contains("mod ") && found.is_none() && for_tests(&file.text, n) {
                    return Some(vec![Owner::Nothing]);
                }
                return (!out.is_empty()).then_some(out);
            }
            if found.is_none() {
                out.push(Owner::Load);
            }
            return Some(out);
        }
    }
    None
}

/// Whether the item at a line has `#[cfg(test)]` above it.
fn for_tests(text: &[String], at: usize) -> bool {
    let above = text[..at].iter().rev().map(|l| l.trim());
    let mut more = above.take_while(|l| l.starts_with('#') || l.starts_with("//"));
    more.any(|l| l.starts_with("#[cfg(test)]"))
}

/// What a line of SQL makes, and whether that is a table or the like with parts of its own.
fn sql_name(line: &str) -> Option<(String, bool)> {
    let upper = line.to_ascii_uppercase();
    for made in [
        "CREATE TABLE ",
        "CREATE UNIQUE INDEX ",
        "CREATE INDEX ",
        "CREATE VIEW ",
        "ALTER TABLE ",
    ] {
        if upper.starts_with(made) {
            let rest = &line[made.len()..];
            let there = "IF NOT EXISTS ";
            let rest = rest
                .get(..there.len())
                .filter(|r| r.eq_ignore_ascii_case(there))
                .map_or(rest, |_| &rest[there.len()..]);
            return word(rest).map(|name| (name, true));
        }
    }
    const TYPES: [&str; 12] = [
        "TEXT",
        "INTEGER",
        "REAL",
        "BLOB",
        "INT",
        "BIGINT",
        "UUID",
        "BOOLEAN",
        "JSONB",
        "TIMESTAMPTZ",
        "NUMERIC",
        "VARCHAR",
    ];
    let name = word(line)?;
    let kind = upper[name.len()..]
        .trim_start()
        .split(|c: char| !c.is_ascii_alphabetic())
        .next()?;
    TYPES.contains(&kind).then_some((name, false))
}

fn word(text: &str) -> Option<String> {
    let text = text.trim_start_matches(['#', '*']);
    let name: String = text
        .chars()
        .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
        .collect();
    (!name.is_empty() && !name.starts_with(|c: char| c.is_numeric())).then_some(name)
}

/// What a line of a script declares.
fn script_name(code: &str, top: bool) -> Option<Owner> {
    if code.starts_with("import ")
        || code.starts_with("import{")
        || code.starts_with("export {")
        || code.starts_with("export * ")
    {
        return Some(Owner::Nothing);
    }
    let mut rest = code;
    let mut words = BTreeMap::new();
    'strip: loop {
        for word in [
            "export",
            "default",
            "declare",
            "async",
            "abstract",
            "public",
            "private",
            "protected",
            "static",
            "readonly",
            "override",
            "get",
            "set",
        ] {
            if let Some(r) = rest.strip_prefix(word).and_then(|r| r.strip_prefix(' ')) {
                words.insert(word, ());
                rest = r.trim_start();
                continue 'strip;
            }
        }
        break;
    }
    if words.contains_key("declare") {
        return Some(Owner::Nothing);
    }
    for kind in ["type ", "interface "] {
        if let Some(r) = rest.strip_prefix(kind)
            && word(r).is_some()
        {
            return Some(Owner::Nothing);
        }
    }
    for kind in [
        "const ",
        "let ",
        "var ",
        "function ",
        "function* ",
        "class ",
        "enum ",
    ] {
        if let Some(r) = rest.strip_prefix(kind) {
            return word(r).map(|n| Owner::Name((Kind::Code, n)));
        }
    }
    if top { None } else { entry(rest) }
}

/// What a line of Rust declares.
fn rust_name(code: &str, top: bool) -> Option<Owner> {
    if code.starts_with("use ")
        || code.starts_with("pub use ")
        || ["mod ", "pub mod "].iter().any(|m| code.starts_with(m)) && code.ends_with(';')
    {
        return Some(Owner::Nothing);
    }
    let mut rest = code;
    if let Some(r) = rest.strip_prefix("pub") {
        rest = match r.strip_prefix('(') {
            Some(r) => r.split_once(')')?.1,
            None => r,
        }
        .trim_start();
    }
    for word in ["async ", "unsafe ", "const fn ", "extern \"C\" "] {
        rest = rest.strip_prefix(word).unwrap_or(rest);
    }
    for kind in [
        "const ", "static ", "struct ", "enum ", "type ", "trait ", "fn ", "union ",
    ] {
        if let Some(r) = rest.strip_prefix(kind) {
            return word(r.trim_start_matches("mut ")).map(|n| Owner::Name((Kind::Code, n)));
        }
    }
    if let Some(of) = rest.strip_prefix("impl") {
        return implemented(of).map(|n| Owner::Name((Kind::Code, n)));
    }
    if rest.starts_with('#') {
        return None;
    }
    if top { None } else { entry(rest) }
}

/// The type in `impl Type`, `impl<T> Trait for path::Type<T>`.
fn implemented(of: &str) -> Option<String> {
    let of = if of.starts_with('<') {
        let mut deep = 0;
        let end = of.find(|c| {
            deep += i32::from(c == '<') - i32::from(c == '>');
            deep == 0
        })?;
        &of[end + 1..]
    } else {
        of
    };
    let of = of.split_once(" for ").map_or(of, |(_, of)| of).trim_start();
    let path = of
        .split(['<', ' ', '{'])
        .next()?
        .trim_start_matches(['&', '\'']);
    word(path.rsplit("::").next()?)
}

/// `name: …`, `"name": …`, `name,` and `name(…) {` in something that has parts.
fn entry(code: &str) -> Option<Owner> {
    let quoted = code.strip_prefix(['"', '\'']);
    let name = match quoted {
        Some(q) => q
            .split(['"', '\''])
            .next()
            .map(String::from)
            .filter(|n| word(n).as_ref() == Some(n))?,
        None => word(code)?,
    };
    if matches!(
        name.as_str(),
        "case"
            | "default"
            | "return"
            | "if"
            | "for"
            | "while"
            | "switch"
            | "else"
            | "new"
            | "await"
            | "throw"
            | "try"
    ) {
        return None;
    }
    let after = match quoted {
        Some(q) => q[name.len()..].get(1..)?,
        None => code
            .trim_start_matches(['#', '*'])
            .strip_prefix(name.as_str())?,
    };
    let after = after.trim_start().trim_start_matches(['?', '!']);
    let named = after.starts_with(':') && !after.starts_with("::")
        || after.starts_with(',')
        || after.starts_with(" =")
        || after.starts_with("= ")
        || after.starts_with(';')
        || (after.starts_with('(') && after.trim_end().ends_with('{'))
        || (after.starts_with('(') && after.contains(") {"));
    named.then_some(Owner::Name((Kind::Code, name)))
}

/// The same for lines that take the place of `from..=to`, or stand before `from` when `to` is smaller.
pub fn selectors_of(
    text: &[String],
    from: u32,
    to: u32,
    added: &[String],
) -> Option<Vec<Vec<String>>> {
    let (start, end) = (
        (from as usize - 1).min(text.len()),
        (to as usize).min(text.len()),
    );
    let whole: Vec<String> = text[..start]
        .iter()
        .chain(added)
        .chain(&text[end.max(start)..])
        .cloned()
        .collect();
    if added.is_empty() {
        Some(Vec::new())
    } else {
        selectors_at(&whole, from, from + added.len() as u32 - 1)
    }
}

/// The selectors of the rules that lines of a stylesheet touch, each as the names it needs.
/// `None` when a line stands outside rules or its rule has an unclear selector.
pub fn selectors_at(text: &[String], from: u32, to: u32) -> Option<Vec<Vec<String>>> {
    // Where a rule begins and ends, by line, innermost last.
    let mut rules: Vec<(u32, u32, String)> = Vec::new();
    let mut open: Vec<(u32, String)> = Vec::new();
    let (mut head, mut start, mut comment) = (String::new(), 0, false);
    // Lines with more than comments.
    let mut code = BTreeSet::new();
    for (i, line) in text.iter().enumerate() {
        let n = i as u32 + 1;
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            if comment {
                if c == '*' && chars.next_if_eq(&'/').is_some() {
                    comment = false;
                }
                continue;
            }
            if c == '/' && chars.next_if_eq(&'*').is_some() {
                comment = true;
                continue;
            }
            if !c.is_whitespace() {
                code.insert(n);
            }
            match c {
                '{' => open.push((
                    if start == 0 { n } else { start },
                    std::mem::take(&mut head),
                )),
                '}' => {
                    let (from, head) = open.pop()?;
                    rules.push((from, n, head));
                }
                ';' => head.clear(),
                c => {
                    if head.trim().is_empty() && !c.is_whitespace() {
                        start = n;
                    }
                    head.push(c);
                    continue;
                }
            }
            head.clear();
            start = 0;
        }
        head.push('\n');
    }
    let mut out: Vec<Vec<String>> = Vec::new();
    for n in from..=to {
        if !code.contains(&n) {
            continue;
        }
        let here = rules.iter().filter(|(a, b, _)| *a <= n && n <= *b);
        let (_, _, head) = here.min_by_key(|(a, b, _)| b - a)?;
        if head.trim_start().starts_with('@') {
            return None;
        }
        for names in head.split(',').map(names_in) {
            if !out.contains(&names) {
                out.push(names);
            }
        }
    }
    (!out.iter().any(Vec::is_empty)).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symbols(files: &[(&str, &str)]) -> Symbols {
        Symbols::of(
            &files
                .iter()
                .map(|(path, text)| (path.to_string(), text.to_string()))
                .collect(),
        )
    }

    fn shop() -> Vec<(&'static str, &'static str)> {
        vec![
            (
                "src/words.ts",
                "export const en = {\n  pay: \"Pay\",\n  help: {\n    why: \"Why\",\n  },\n  gone: \"Gone\",\n};\nconst RATE = 3;\nconst BOTH = RATE * 2;\ninterface Shape {\n  pay: string;\n}\nstart();\n",
            ),
            (
                "src/cart.ts",
                "import { en } from \"./words.ts\";\nexport function cart() {\n  return en.pay;\n}\nexport function other() {\n  return en.help.why + BOTH;\n}\n",
            ),
            (
                "src/shop.css",
                ".basket { color: red; }\n.basket .row,\n.other {\n  color: blue;\n}\n@media print {\n  .basket { color: black; }\n}\np { margin: 0; }\n/* More\n   words. */\n",
            ),
            (
                "src/db.ts",
                "db.run(`\n  CREATE TABLE IF NOT EXISTS visits (\n    seen INTEGER,\n    unused TEXT\n  );\n`);\n",
            ),
            (
                "src/cart2.ts",
                "export const ROUTES = {\n  \"/cart\": cartView,\n};\n",
            ),
            (
                "src/page.ts",
                "export function page() {\n  return h(\"div.basket\", h(\"p.row\"));\n}\n",
            ),
        ]
    }

    /// Scenario 1 runs `cart`, 2 runs `other` and 3 runs `page`.
    fn runs(path: &str, line: u32) -> Option<BTreeSet<usize>> {
        let of = |id| Some(BTreeSet::from([id]));
        match (path, line) {
            ("src/cart.ts", 2..=4) => of(1),
            ("src/cart.ts", 5..=7) => of(2),
            ("src/page.ts" | "src/ask.ts", _) => of(3),
            ("src/db.ts", 0) => of(4),
            _ => None,
        }
    }

    #[test]
    fn a_line_outside_functions_is_for_those_that_use_its_name() {
        let s = symbols(&shop());
        let at = |line| {
            s.of_line("src/words.ts", line, &runs)
                .map(|ids| ids.into_iter().collect::<Vec<_>>())
        };
        assert_eq!(at(2), Some(vec![1]));
        assert_eq!(at(4), Some(vec![2]));
        assert_eq!(
            at(6),
            Some(vec![1, 2]),
            "nobody has the name, so those of the table count"
        );
        assert_eq!(at(8), Some(vec![2]), "by way of another constant");
        assert_eq!(at(11), Some(vec![]), "a type");
        assert_eq!(at(13), None, "it runs when the file is loaded");
    }

    #[test]
    fn lines_that_come_in_bring_names() {
        let s = symbols(&shop());
        let add = |line, added: &[&str]| {
            let added: Vec<String> = added.iter().map(|a| a.to_string()).collect();
            s.of_added("src/words.ts", line, &added, &runs)
                .map(|ids| ids.into_iter().collect::<Vec<_>>())
        };
        assert_eq!(
            add(
                2,
                &["  brand: \"New\",", "  deep: {", "    newer: 1,", "  },"]
            ),
            Some(vec![])
        );
        assert_eq!(add(2, &["  pay: \"Twice\","]), Some(vec![1]));
        assert_eq!(
            add(7, &["", "/** What for. */", "const FRESH = 1;"]),
            Some(vec![])
        );
        assert_eq!(add(7, &["start(2);"]), None);
    }

    #[test]
    fn a_column_is_for_those_that_ask_for_it() {
        let mut files = shop();
        files.push(("src/ask.ts", "const a = `SELECT seen FROM visits`;"));
        let s = symbols(&files);
        assert_eq!(s.of_line("src/db.ts", 3, &runs), Some(BTreeSet::from([3])));
        assert_eq!(
            s.of_line("src/db.ts", 4, &runs),
            Some(BTreeSet::from([3])),
            "those of the table"
        );
        assert_eq!(s.of_line("src/db.ts", 1, &runs), None);
    }

    #[test]
    fn a_column_does_not_bring_those_above_it() {
        let files = [
            (
                "src/db.ts",
                "db.run(`\n  CREATE TABLE visits (\n    id INTEGER,\n    seen INTEGER\n  );\n`);\n",
            ),
            ("src/cart.ts", "\n`SELECT id FROM carts`\n"),
            ("src/ask.ts", "`SELECT seen FROM visits`;"),
        ];
        assert_eq!(
            symbols(&files).of_line("src/db.ts", 4, &runs),
            Some(BTreeSet::from([3]))
        );
    }

    #[test]
    fn a_common_word_is_for_those_that_use_what_it_is_in() {
        let many = "id;\n".repeat(MOST_USES + 1);
        let files = [
            ("src/a.ts", "const Shape = {\n  id: 1,\n};\n"),
            ("src/b.ts", &many),
            ("src/page.ts", "Shape;\n"),
        ];
        assert_eq!(
            symbols(&files).of_line("src/a.ts", 2, &runs),
            Some(BTreeSet::from([3]))
        );
    }

    #[test]
    fn a_rule_is_for_those_that_have_its_names() {
        let s = symbols(&shop());
        let text = s.text("src/shop.css").unwrap();
        let at = |a, b| {
            selectors_at(text, a, b)
                .and_then(|r| s.of_selectors(&r, &runs))
                .map(|ids| ids.into_iter().collect::<Vec<_>>())
        };
        assert_eq!(
            selectors_at(text, 2, 4),
            Some(vec![
                ["basket", "row"].map(String::from).to_vec(),
                vec!["other".into()]
            ])
        );
        assert_eq!(at(1, 1), Some(vec![3]));
        assert_eq!(at(7, 7), Some(vec![3]));
        assert_eq!(at(6, 6), None, "what is for print is unclear");
        assert_eq!(at(9, 9), None, "every paragraph");
        assert_eq!(at(10, 11), Some(vec![]), "a comment");
    }

    #[test]
    fn rust_has_names_too() {
        let text: Vec<String> = [
            "use a::B;",
            "#[derive(Debug)]",
            "pub(crate) struct Job {",
            "    /// What.",
            "    pub id: u32,",
            "}",
            "const MOST: usize =",
            "    3;",
            "impl<T: Into<u8>> std::fmt::Display for Job<T> {",
            "    fn fmt(&self) {}",
            "}",
            "#[cfg(test)]",
            "mod tests {",
            "    const X: u8 = 1;",
            "}",
            "mod more {",
            "    const Y: u8 = 1;",
            "}",
        ]
        .map(String::from)
        .to_vec();
        let file = File::new("a.rs", &text.join("\n"));
        let of = |line: usize| owners("a.rs", &file, line - 1);
        let names = |n: &[&str]| {
            Some(
                n.iter()
                    .map(|n| Owner::Name((Kind::Code, n.to_string())))
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(of(1), Some(vec![Owner::Nothing]));
        assert_eq!(of(2), None);
        assert_eq!(of(3), names(&["Job"]));
        assert_eq!(of(5), names(&["id", "Job"]));
        assert_eq!(of(8), names(&["MOST"]));
        assert_eq!(of(9), names(&["Job"]));
        assert_eq!(of(10), names(&["fmt", "Job"]));
        assert_eq!(of(14), Some(vec![Owner::Nothing]), "only in tests");
        assert_eq!(of(17), names(&["Y"]));
    }
}
