//! A small TOML reader for the config file. It covers TOML 1.1 except dates
//! and times, which no setting has a use for; those, like anything malformed,
//! are an error that names the line.
//!
//! Reading happens in two steps: [`parse`] turns the text into a [`Table`],
//! and [`FromToml`] takes the settings out of it. Keys nobody asks for change
//! nothing, but are listed as [`Unknown`]. The words for what is wrong are in
//! `lang`.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

/// How deep arrays, inline tables and dotted keys may nest, to stay clear of the end of
/// the stack.
const MAX_DEPTH: usize = 80;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, PartialEq)]
pub struct Error {
    /// Byte offset into the text.
    pub at: usize,
    pub problem: Problem,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Problem {
    NotUtf8,
    /// A table lacks a setting it cannot do without.
    Missing(&'static str),
    WrongType { wanted: Type, found: Type },
    OutOfRange(String),
    /// The character that is there instead; None at the end of the file.
    Unexpected { wanted: Wanted, found: Option<char> },
    ControlCharacter,
    DefinedTwice,
    /// A key below something that is not a table, or is a complete one.
    CannotAdd,
    TooDeep,
    OpenString,
    NoSuchEscape,
    BadHexEscape { digits: usize },
    DateOrTime,
    /// Neither a number nor `true` or `false`.
    NotAValue(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Type {
    String,
    Integer,
    Float,
    /// An integer or a float.
    Number,
    Bool,
    Array,
    Table,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Wanted {
    Token(&'static str),
    Key,
    Value,
    LineEnd,
}

/// Something without a meaning, and where its value starts. It changes nothing,
/// and the rest of the file counts.
#[derive(Debug, PartialEq)]
pub struct Unknown {
    pub at: usize,
    pub what: What,
}

#[derive(Debug, Clone, PartialEq)]
pub enum What {
    /// A key that is no setting, with the tables it is in: `font.siez`.
    Setting(String),
    Color(String),
    /// That should name a key of the keyboard (see `prefix::Chord`).
    Key(String),
    /// Of a setting that only has the `known` ones.
    Value { value: String, known: &'static [&'static str] },
}

/// The number of the line that `at` is on.
pub fn line_of(text: &[u8], at: usize) -> usize {
    text[..at].iter().filter(|&&b| b == b'\n').count() + 1
}

fn err<T>(at: usize, problem: Problem) -> Result<T> {
    Err(Error { at, problem })
}

/// A value and where in the text it starts (for a table under a `[header]`,
/// where that is).
#[derive(Debug, PartialEq)]
pub struct Item {
    pub at: usize,
    pub value: Value,
}

#[derive(Debug, PartialEq)]
pub enum Value {
    String(String),
    Integer(i64),
    Float(f64),
    Bool(bool),
    Array(Vec<Item>),
    /// The tables under `[[header]]`s, which later headers add to.
    Tables(Vec<Item>),
    Table(Table),
}

#[derive(Debug, PartialEq)]
pub struct Table {
    pub entries: BTreeMap<String, Item>,
    origin: Origin,
}

/// What made a table, which decides what may still be added to it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Origin {
    /// Mentioned on the way to another table: `a` in `[a.b]`.
    Implied,
    /// Has a `[header]` of its own.
    Header,
    /// `a` in `a.b = 1`.
    DottedKey,
    /// `{ ... }`: complete as it is.
    Inline,
}

impl Table {
    fn new(origin: Origin) -> Self {
        Self { entries: BTreeMap::new(), origin }
    }

    /// Sets `slot` to the value of `key`; leaves it alone if there is none.
    pub fn read<T: FromToml>(
        &mut self,
        key: &str,
        slot: &mut T,
        unknown: &mut Vec<Unknown>,
    ) -> Result<()> {
        if let Some(item) = self.entries.remove(key) {
            let before = unknown.len();
            *slot = T::from_toml(item, unknown)?;
            for inside in &mut unknown[before..] {
                if let What::Setting(name) = &mut inside.what {
                    *name = format!("{key}.{name}");
                }
            }
        }
        Ok(())
    }

    /// Fails unless there is a `key`; `at` is where the table is.
    pub fn require(&self, key: &'static str, at: usize) -> Result<()> {
        if self.entries.contains_key(key) { Ok(()) } else { err(at, Problem::Missing(key)) }
    }

    /// The keys that nothing has read.
    pub fn rest(self) -> impl Iterator<Item = Unknown> {
        self.entries.into_iter().map(|(name, item)| Unknown { at: item.at, what: What::Setting(name) })
    }
}

/// The table a whole file makes.
impl From<Table> for Item {
    fn from(table: Table) -> Self {
        Item { at: 0, value: Value::Table(table) }
    }
}

/// A setting that can be read from a value.
pub trait FromToml: Sized {
    /// Adds what it has no use for to `unknown`.
    fn from_toml(item: Item, unknown: &mut Vec<Unknown>) -> Result<Self>;
}

impl Item {
    pub fn into_table(self) -> Result<Table> {
        match self.value {
            Value::Table(table) => Ok(table),
            _ => self.expected(Type::Table),
        }
    }

    fn expected<T>(&self, wanted: Type) -> Result<T> {
        let found = match self.value {
            Value::String(_) => Type::String,
            Value::Integer(_) => Type::Integer,
            Value::Float(_) => Type::Float,
            Value::Bool(_) => Type::Bool,
            Value::Array(_) | Value::Tables(_) => Type::Array,
            Value::Table(_) => Type::Table,
        };
        err(self.at, Problem::WrongType { wanted, found })
    }
}

impl FromToml for String {
    fn from_toml(item: Item, _: &mut Vec<Unknown>) -> Result<Self> {
        match item.value {
            Value::String(value) => Ok(value),
            _ => item.expected(Type::String),
        }
    }
}

impl FromToml for bool {
    fn from_toml(item: Item, _: &mut Vec<Unknown>) -> Result<Self> {
        match item.value {
            Value::Bool(value) => Ok(value),
            _ => item.expected(Type::Bool),
        }
    }
}

impl FromToml for f32 {
    fn from_toml(item: Item, _: &mut Vec<Unknown>) -> Result<Self> {
        let value = match item.value {
            Value::Float(value) => value as f32,
            Value::Integer(value) => value as f32,
            _ => return item.expected(Type::Number),
        };
        // `inf`, `nan` and what is too large for an f32.
        if value.is_finite() {
            Ok(value)
        } else {
            err(item.at, Problem::OutOfRange(value.to_string()))
        }
    }
}

impl FromToml for u64 {
    fn from_toml(item: Item, _: &mut Vec<Unknown>) -> Result<Self> {
        match item.value {
            Value::Integer(value) => {
                value.try_into().or_else(|_| err(item.at, Problem::OutOfRange(value.to_string())))
            }
            _ => item.expected(Type::Integer),
        }
    }
}

impl FromToml for usize {
    fn from_toml(item: Item, unknown: &mut Vec<Unknown>) -> Result<Self> {
        let at = item.at;
        let value = u64::from_toml(item, unknown)?;
        value.try_into().or_else(|_| err(at, Problem::OutOfRange(value.to_string())))
    }
}

impl<T: FromToml> FromToml for Option<T> {
    fn from_toml(item: Item, unknown: &mut Vec<Unknown>) -> Result<Self> {
        T::from_toml(item, unknown).map(Some)
    }
}

impl<T: FromToml> FromToml for Vec<T> {
    fn from_toml(item: Item, unknown: &mut Vec<Unknown>) -> Result<Self> {
        match item.value {
            Value::Array(items) | Value::Tables(items) => {
                items.into_iter().map(|item| T::from_toml(item, unknown)).collect()
            }
            _ => item.expected(Type::Array),
        }
    }
}

/// The table the whole text makes.
pub fn parse(text: &str) -> Result<Table> {
    let mut parser = Parser { text, at: 0, depth: 0 };
    // Notepad may put a byte order mark at the start.
    parser.eat("\u{feff}");
    let mut root = Table::new(Origin::Header);
    let mut table = &mut root;
    loop {
        parser.skip_blank()?;
        let at = parser.at;
        if parser.rest().is_empty() {
            return Ok(root);
        } else if parser.eat("[[") {
            let path = parser.key()?;
            parser.expect("]]")?;
            table = open_table(&mut root, path, at, true)?;
        } else if parser.eat("[") {
            let path = parser.key()?;
            parser.expect("]")?;
            table = open_table(&mut root, path, at, false)?;
        } else {
            parser.key_value(table)?;
        }
        parser.end_of_line()?;
    }
}

/// One part of a (dotted) key, and where it is.
type Key = (usize, String);

/// The table that `[path]`, or `[[path]]` if `one_of_many`, starts.
fn open_table(
    root: &mut Table,
    mut path: Vec<Key>,
    header: usize,
    one_of_many: bool,
) -> Result<&mut Table> {
    let table_item =
        |origin| Item { at: header, value: Value::Table(Table::new(origin)) };
    let (at, last) = path.pop().expect("a key has at least one part");
    let mut table = root;
    for (at, name) in path {
        let item = table.entries.entry(name).or_insert_with(|| table_item(Origin::Implied));
        table = match &mut item.value {
            Value::Table(table) if table.origin != Origin::Inline => table,
            Value::Tables(tables) => last_table(tables),
            _ => return err(at, Problem::CannotAdd),
        };
    }
    if one_of_many {
        let no_tables = || Item { at: header, value: Value::Tables(Vec::new()) };
        if let Value::Tables(tables) = &mut table.entries.entry(last).or_insert_with(no_tables).value
        {
            tables.push(table_item(Origin::Header));
            return Ok(last_table(tables));
        }
    } else {
        let item = table.entries.entry(last).or_insert_with(|| table_item(Origin::Implied));
        if let Value::Table(table) = &mut item.value
            && table.origin == Origin::Implied
        {
            table.origin = Origin::Header;
            item.at = header;
            return Ok(table);
        }
    }
    err(at, Problem::DefinedTwice)
}

fn last_table(tables: &mut [Item]) -> &mut Table {
    match tables.last_mut() {
        Some(Item { value: Value::Table(table), .. }) => table,
        _ => unreachable!("`Value::Tables` holds tables, and at least one"),
    }
}

/// Puts `item` where the (dotted) key says, below `table`.
fn insert(mut table: &mut Table, mut key: Vec<Key>, item: Item) -> Result<()> {
    let (at, last) = key.pop().expect("a key has at least one part");
    for (at, name) in key {
        let item = table.entries.entry(name).or_insert_with(|| Item {
            at,
            value: Value::Table(Table::new(Origin::DottedKey)),
        });
        table = match &mut item.value {
            Value::Table(table)
                if matches!(table.origin, Origin::DottedKey | Origin::Implied) =>
            {
                table.origin = Origin::DottedKey;
                table
            }
            _ => return err(at, Problem::CannotAdd),
        };
    }
    match table.entries.entry(last) {
        Entry::Vacant(entry) => {
            entry.insert(item);
            Ok(())
        }
        Entry::Occupied(_) => err(at, Problem::DefinedTwice),
    }
}

struct Parser<'a> {
    text: &'a str,
    at: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    /// Moves past `token` if it comes next.
    fn eat(&mut self, token: &str) -> bool {
        let found = self.rest().starts_with(token);
        if found {
            self.at += token.len();
        }
        found
    }

    /// Moves past everything `wanted` and returns it.
    fn take_while(&mut self, wanted: impl Fn(char) -> bool) -> &'a str {
        let rest = self.rest();
        let taken = &rest[..rest.find(|c| !wanted(c)).unwrap_or(rest.len())];
        self.at += taken.len();
        taken
    }

    fn expect(&mut self, token: &'static str) -> Result<()> {
        self.skip_spaces();
        if self.eat(token) { Ok(()) } else { self.unexpected(Wanted::Token(token)) }
    }

    fn unexpected<T>(&self, wanted: Wanted) -> Result<T> {
        err(self.at, Problem::Unexpected { wanted, found: self.peek() })
    }

    fn skip_spaces(&mut self) {
        self.take_while(|c| matches!(c, ' ' | '\t'));
    }

    fn line_break(&mut self) -> bool {
        self.eat("\n") || self.eat("\r\n")
    }

    /// Spaces and a comment, up to the line break.
    fn skip_to_line_end(&mut self) -> Result<()> {
        self.skip_spaces();
        if self.eat("#") {
            self.take_while(|c| !is_control(c));
            if !self.rest().is_empty() && !self.rest().starts_with(['\r', '\n']) {
                return err(self.at, Problem::ControlCharacter);
            }
        }
        Ok(())
    }

    /// Any number of lines with nothing but spaces and comments on them.
    fn skip_blank(&mut self) -> Result<()> {
        loop {
            self.skip_to_line_end()?;
            if !self.line_break() {
                return Ok(());
            }
        }
    }

    fn end_of_line(&mut self) -> Result<()> {
        self.skip_to_line_end()?;
        if self.rest().is_empty() || self.line_break() {
            Ok(())
        } else {
            self.unexpected(Wanted::LineEnd)
        }
    }

    /// `a`, `"a b"` or `a.b."c d"`.
    fn key(&mut self) -> Result<Vec<Key>> {
        let mut parts = Vec::new();
        loop {
            self.skip_spaces();
            let at = self.at;
            let part = match self.peek() {
                Some('"' | '\'') => self.line_string()?,
                _ => self
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                    .to_string(),
            };
            if self.at == at {
                return self.unexpected(Wanted::Key);
            }
            // Every part but the last one is a table in a table.
            if self.depth + parts.len() > MAX_DEPTH {
                return err(at, Problem::TooDeep);
            }
            parts.push((at, part));
            self.skip_spaces();
            if !self.eat(".") {
                return Ok(parts);
            }
        }
    }

    fn key_value(&mut self, table: &mut Table) -> Result<()> {
        let key = self.key()?;
        self.expect("=")?;
        self.skip_spaces();
        let tables = key.len() - 1;
        self.depth += tables;
        let item = self.item()?;
        self.depth -= tables;
        insert(table, key, item)
    }

    fn item(&mut self) -> Result<Item> {
        let at = self.at;
        let value = match self.peek() {
            Some('"' | '\'') => Value::String(self.string()?),
            Some('[') => {
                let mut items = Vec::new();
                self.list("[", "]", |parser| {
                    items.push(parser.item()?);
                    Ok(())
                })?;
                Value::Array(items)
            }
            Some('{') => {
                let mut table = Table::new(Origin::Inline);
                self.list("{", "}", |parser| parser.key_value(&mut table))?;
                Value::Table(table)
            }
            _ => self.scalar()?,
        };
        Ok(Item { at, value })
    }

    /// What is between two brackets, separated by commas, over any number of
    /// lines.
    fn list(
        &mut self,
        open: &'static str,
        close: &'static str,
        mut element: impl FnMut(&mut Self) -> Result<()>,
    ) -> Result<()> {
        if self.depth == MAX_DEPTH {
            return err(self.at, Problem::TooDeep);
        }
        self.depth += 1;
        self.expect(open)?;
        loop {
            self.skip_blank()?;
            if self.eat(close) {
                break;
            }
            element(self)?;
            self.skip_blank()?;
            if !self.eat(",") {
                self.expect(close)?;
                break;
            }
        }
        self.depth -= 1;
        Ok(())
    }

    fn string(&mut self) -> Result<String> {
        if self.eat("\"\"\"") {
            self.block_string('"')
        } else if self.eat("'''") {
            self.block_string('\'')
        } else {
            self.line_string()
        }
    }

    /// `"..."`, or `'...'`, which has no escapes.
    fn line_string(&mut self) -> Result<String> {
        let start = self.at;
        let quote = if self.eat("\"") { '"' } else { '\'' };
        self.at = start + 1;
        let mut out = String::new();
        loop {
            out.push_str(self.take_while(|c| c != quote && c != '\\' && !is_control(c)));
            match self.peek() {
                Some('\\') if quote == '"' => self.escape(&mut out)?,
                Some('\\') => {
                    out.push('\\');
                    self.at += 1;
                }
                Some(c) if c == quote => {
                    self.at += 1;
                    return Ok(out);
                }
                None | Some('\r' | '\n') => return err(start, Problem::OpenString),
                Some(_) => return err(self.at, Problem::ControlCharacter),
            }
        }
    }

    /// The rest of a `"""` or `'''` string.
    fn block_string(&mut self, quote: char) -> Result<String> {
        let start = self.at - 3;
        let mut out = String::new();
        // A line break right after the quotes does not count.
        self.line_break();
        loop {
            out.push_str(self.take_while(|c| c != quote && c != '\\' && !is_control(c)));
            match self.peek() {
                Some('\\') if quote == '"' => {
                    // At the end of a line: leaves out everything up to the
                    // next character that is not blank.
                    let after = self.at + 1;
                    let blank = |c: char| matches!(c, ' ' | '\t');
                    if self.text[after..].trim_start_matches(blank).starts_with(['\n', '\r']) {
                        self.at = after;
                        self.skip_spaces();
                        while self.line_break() {
                            self.skip_spaces();
                        }
                    } else {
                        self.escape(&mut out)?;
                    }
                }
                Some('\\') => {
                    out.push('\\');
                    self.at += 1;
                }
                Some(c) if c == quote => {
                    // Up to two quotes may come right before the closing three.
                    let run = self.rest().chars().take(5).take_while(|&c| c == quote).count();
                    self.at += run;
                    let content = if run >= 3 { run - 3 } else { run };
                    out.extend(std::iter::repeat_n(quote, content));
                    if run >= 3 {
                        return Ok(out);
                    }
                }
                None => return err(start, Problem::OpenString),
                Some(_) => {
                    let at = self.at;
                    if !self.line_break() {
                        return err(self.at, Problem::ControlCharacter);
                    }
                    out.push_str(&self.text[at..self.at]);
                }
            }
        }
    }

    /// A backslash and what it stands for.
    fn escape(&mut self, out: &mut String) -> Result<()> {
        let start = self.at;
        self.at += 1;
        let kind = self.peek();
        self.at += kind.map_or(0, char::len_utf8);
        let digits = match kind {
            Some('x') => 2,
            Some('u') => 4,
            Some('U') => 8,
            _ => {
                out.push(match kind {
                    Some('b') => '\u{8}',
                    Some('t') => '\t',
                    Some('n') => '\n',
                    Some('f') => '\u{c}',
                    Some('r') => '\r',
                    Some('e') => '\u{1b}',
                    Some(c @ ('"' | '\\')) => c,
                    _ => return err(start, Problem::NoSuchEscape),
                });
                return Ok(());
            }
        };
        let hex = self.rest().get(..digits).filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()));
        let c = hex.and_then(|hex| char::from_u32(u32::from_str_radix(hex, 16).ok()?));
        let Some(c) = c else {
            return err(start, Problem::BadHexEscape { digits });
        };
        out.push(c);
        self.at += digits;
        Ok(())
    }

    /// A boolean or a number.
    fn scalar(&mut self) -> Result<Value> {
        let at = self.at;
        let token = self
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '_' | '.' | ':'));
        match token {
            "" => self.unexpected(Wanted::Value),
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            _ => match number(token) {
                Some(value) => Ok(value),
                None if is_date_or_time(token) => err(at, Problem::DateOrTime),
                None => err(at, Problem::NotAValue(token.into())),
            },
        }
    }
}

/// Tabs are fine everywhere, line breaks where they are looked for.
fn is_control(c: char) -> bool {
    c != '\t' && c.is_ascii_control()
}

/// `1979-...` or `07:...`
fn is_date_or_time(token: &str) -> bool {
    let digits = token.bytes().take_while(u8::is_ascii_digit).count();
    matches!((digits, token.as_bytes().get(digits)), (4, Some(b'-')) | (2, Some(b':')))
}

fn number(token: &str) -> Option<Value> {
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(digits) = token.strip_prefix(prefix) {
            let digits = digit_groups(digits, radix)?;
            return i64::from_str_radix(&digits, radix).ok().map(Value::Integer);
        }
    }
    let (sign, unsigned) = match token.strip_prefix(['+', '-']) {
        Some(unsigned) => (&token[..1], unsigned),
        None => ("", token),
    };
    let negative = sign == "-";
    match unsigned {
        "inf" => return Some(Value::Float(if negative { -f64::INFINITY } else { f64::INFINITY })),
        "nan" => return Some(Value::Float(if negative { -f64::NAN } else { f64::NAN })),
        _ => {}
    }
    let (rest, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((rest, exponent)) => (rest, Some(exponent)),
        None => (unsigned, None),
    };
    let (whole, fraction) = match rest.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (rest, None),
    };
    let mut plain = sign.to_string() + &digit_groups(whole, 10)?;
    if whole.len() > 1 && whole.starts_with('0') {
        return None;
    }
    if fraction.is_none() && exponent.is_none() {
        return plain.parse().ok().map(Value::Integer);
    }
    if let Some(fraction) = fraction {
        plain = plain + "." + &digit_groups(fraction, 10)?;
    }
    if let Some(exponent) = exponent {
        let digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        let sign = if exponent.starts_with('-') { "-" } else { "" };
        plain = plain + "e" + sign + &digit_groups(digits, 10)?;
    }
    plain.parse().ok().filter(|value: &f64| value.is_finite()).map(Value::Float)
}

/// The digits without the underscores, which may only stand between two.
fn digit_groups(digits: &str, radix: u32) -> Option<String> {
    let valid = digits.split('_').all(|group| !group.is_empty() && group.chars().all(|c| c.is_digit(radix)));
    valid.then(|| digits.replace('_', ""))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(text: &str) -> Value {
        let mut table = parse(&format!("key = {text}")).unwrap_or_else(|e| panic!("{text}: {e:?}"));
        table.entries.remove("key").unwrap().value
    }

    fn string(text: &str) -> String {
        match value(text) {
            Value::String(s) => s,
            other => panic!("{text}: {other:?}"),
        }
    }

    fn error(text: &str) -> String {
        let err = parse(text).expect_err(text);
        let line = line_of(text.as_bytes(), err.at);
        format!("line {line}: {}", crate::lang::Lang::En.problem(&err.problem))
    }

    /// The integer at a path of keys; for tables under `[[x]]`, the last one.
    fn at(table: &Table, path: &[&str]) -> i64 {
        match (&table.entries[path[0]].value, &path[1..]) {
            (Value::Integer(value), []) => *value,
            (Value::Table(table), rest) => at(table, rest),
            (Value::Tables(tables), rest) => match &tables.last().unwrap().value {
                Value::Table(table) => at(table, rest),
                other => panic!("{other:?}"),
            },
            (other, _) => panic!("{other:?}"),
        }
    }

    #[test]
    fn strings() {
        assert_eq!(string(r#""a\tb\\ \"q\" \u3042\U0001F980\x41\e""#), "a\tb\\ \"q\" あ🦀A\u{1b}");
        assert_eq!(string(r"'C:\Users\x'"), r"C:\Users\x");
        assert_eq!(string("\"\"\"\nab\r\n\"c\"\\\n  \n  d\"\"\"\"\""), "ab\r\n\"c\"d\"\"");
        assert_eq!(string("'''\na\\b\n'c'''''"), "a\\b\n'c''");
        assert_eq!(string("\"\""), "");
    }

    #[test]
    fn numbers_and_booleans() {
        for (text, wanted) in [("0", 0), ("-17", -17), ("+1_000", 1000), ("0xff", 255), ("0o17", 15), ("0b1_0", 2)] {
            assert_eq!(value(text), Value::Integer(wanted), "{text}");
        }
        for (text, wanted) in [("13.5", 13.5), ("-0.5e1", -5.0), ("1e3", 1000.0), ("inf", f64::INFINITY)] {
            assert_eq!(value(text), Value::Float(wanted), "{text}");
        }
        assert_eq!(value("true"), Value::Bool(true));
        for text in ["01", "1_", "_1", "1__0", "1.", ".5", "1e", "0x", "-0x1", "1e999", "9223372036854775808", "True", "yes"] {
            assert!(parse(&format!("key = {text}")).is_err(), "{text}");
        }
    }

    #[test]
    fn arrays_and_inline_tables() {
        let text = "a = [ # one\n  1,\n  2, # two\n]\nb = { c.d = 3, 'e f' = [[]], }";
        let table = parse(text).unwrap();
        assert!(matches!(&table.entries["a"].value, Value::Array(items) if items.len() == 2));
        assert_eq!(at(&table, &["b", "c", "d"]), 3);
        for text in ["a = [1 2]", "a = [,]", "a = [1,,2]", "a = [1", "a = {b = 1", "a = {b}"] {
            assert!(parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn tables() {
        let text = "\u{feff}top = 1\r\n[ a . \"b\" ] # c\r\nx = 2\n[a]\ny.z = 3\ny.w = 4\n[[l]]\nn = 5\n[l.m]\no = 6\n[[l]]\nn = 7\n";
        let table = parse(text).unwrap();
        for (path, wanted) in
            [(&["top"][..], 1), (&["a", "b", "x"], 2), (&["a", "y", "z"], 3), (&["a", "y", "w"], 4), (&["l", "n"], 7)]
        {
            assert_eq!(at(&table, path), wanted, "{path:?}");
        }
        assert!(matches!(&table.entries["l"].value, Value::Tables(tables) if tables.len() == 2));
    }

    #[test]
    fn nothing_is_defined_twice() {
        for text in [
            "a = 1\na = 2",
            "[a]\n[a]",
            "a = 1\n[a]",
            "a = 1\n[a.b]",
            "a = {}\n[a.b]",
            "a = {}\na.b = 1",
            "a.b = 1\n[a]",
            "[a.b]\n[a]\nb.c = 1",
            "a = []\n[[a]]",
            "[a]\n[[a]]",
            "[[a]]\n[a]",
        ] {
            assert!(parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn errors_name_the_line() {
        assert_eq!(error("a = 1\n\nb = 2 3\n"), "line 3: expected the end of the line, found `3`");
        assert_eq!(error("[font\nsize = 1"), "line 1: expected `]`, found the end of the line");
        assert_eq!(error("a =\n"), "line 1: expected a value, found the end of the line");
        assert_eq!(error("[a]\nb"), "line 2: expected `=`, found the end of the file");
        assert_eq!(error("# c\na = Consolas"), "line 2: cannot read `Consolas`; text goes in quotes");
        assert_eq!(error("a = 'x\nb = 1"), "line 1: this string does not end");
        assert_eq!(error("a = \"C:\\Users\""), "line 1: expected the 8 hex digits of a character");
        assert_eq!(error("\na = 1979-05-27"), "line 2: dates and times are not supported");
        assert_eq!(error("a = 07:32:00"), "line 1: dates and times are not supported");
        assert_eq!(error("a = [\n1,\n2\n3]"), "line 4: expected `]`, found `3`");
        assert_eq!(error("a = 1\na = 2"), "line 2: defined twice");
    }

    #[test]
    fn deep_nesting_is_an_error() {
        assert!(parse(&format!("a = {}{}", "[".repeat(MAX_DEPTH), "]".repeat(MAX_DEPTH))).is_ok());
        for open in ["[", "{a="] {
            assert_eq!(error(&format!("a = {}", open.repeat(100_000))), "line 1: nested too deep");
        }
        let deep = "a.".repeat(MAX_DEPTH);
        for text in [format!("[{deep}a]"), format!("[[{deep}a]]"), format!("{deep}a = 1")] {
            assert!(parse(&text).is_ok());
            let deeper = text.replace(&deep, &"a.".repeat(500_000));
            assert_eq!(error(&deeper), "line 1: nested too deep");
        }
        // All of it counts together.
        assert_eq!(error(&format!("{deep}a = []")), "line 1: nested too deep");
        assert_eq!(error(&format!("a = {{ {deep}a = 1 }}")), "line 1: nested too deep");
        // What was between brackets before does not.
        let many: String = (0..200).map(|n| format!("a.b.k{n} = [{{ c.d = 1 }}]\n")).collect();
        assert!(parse(&many).is_ok());
    }
}
