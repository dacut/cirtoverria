//! Tokenizing and parsing, following KiCad's `DSNLEXER` (non-Specctra mode) in
//! `common/dsnlexer.cpp`.

use crate::{
    Atom, AtomKind, Comment, Document, Item, List, ParseError, ParseErrorKind, Span, Value,
};

/// The deepest list nesting the parser accepts.
///
/// KiCad files nest no more than a dozen or so levels. The limit keeps hostile input from
/// building trees deep enough to overflow the stack in recursive operations such as dropping,
/// cloning, comparing, or writing.
pub const MAX_DEPTH: usize = 256;

/// Options controlling how text is parsed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct ParseOptions {
    /// How quoted strings are read.
    pub strings: StringSyntax,

    /// The most memory that reading the text can take, in bytes, or `None` if there is no limit.
    /// Lists of short values take many times the memory that their text does. What a value counts
    /// as is its [`parsing_memory`](Value::parsing_memory).
    pub max_memory: Option<u64>,
}

impl ParseOptions {
    /// The default options, suitable for all KiCad files except library tables.
    pub const fn new() -> Self {
        Self { strings: StringSyntax::Standard, max_memory: None }
    }

    /// Returns these options with `strings` set.
    pub const fn with_strings(mut self, strings: StringSyntax) -> Self {
        self.strings = strings;
        self
    }

    /// Returns these options with `max_memory` set.
    pub const fn with_max_memory(mut self, bytes: u64) -> Self {
        self.max_memory = Some(bytes);
        self
    }
}

/// The syntax of quoted strings. KiCad reads most files with `DSNLEXER`, but library tables with
/// a separate PEGTL grammar whose strings differ.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum StringSyntax {
    /// `DSNLEXER`'s strings: escapes `\"`, `\\`, `\a`, `\b`, `\f`, `\n`, `\r`, `\t`, `\v`,
    /// `\x` with one or two hex digits, and `\` with one to three octal digits. A malformed `\x`
    /// yields `x`; a backslash before any other character is kept. Strings cannot span lines.
    #[default]
    Standard,

    /// Library-table strings (`fp-lib-table`, `sym-lib-table`, `design-block-lib-table`): only
    /// `\n`, `\r`, `\\`, and `\"` are escapes; a backslash before any other character is kept,
    /// so Windows paths such as `C:\libs\foo` read as written. Strings may span lines.
    ///
    /// The rest of the text is also read as KiCad's library-table grammar reads it: `#` never
    /// starts a comment, and NUL is not whitespace.
    LibraryTable,
}

/// Parses text that must contain exactly one S-expression (plus optional whitespace and top-level
/// comments, which are discarded), with default options.
pub fn parse(source: &str) -> Result<Value, ParseError> {
    parse_with(source, &ParseOptions::new())
}

/// Parses text that must contain exactly one S-expression (plus optional whitespace and top-level
/// comments, which are discarded).
pub fn parse_with(source: &str, options: &ParseOptions) -> Result<Value, ParseError> {
    let doc = parse_document_with(source, options)?;
    let mut values = doc.items.into_iter().filter_map(|item| match item {
        Item::Value(v) => Some(v),
        Item::Comment(_) => None,
    });

    let Some(first) = values.next() else {
        return Err(ParseError::new(ParseErrorKind::NoValue, source, source.len()));
    };

    if let Some(extra) = values.next() {
        let offset = extra.span().map_or(source.len(), |s| s.start);
        return Err(ParseError::new(ParseErrorKind::TrailingContent, source, offset));
    }

    Ok(first)
}

/// Parses text containing any number of top-level S-expressions and `#` comments, with default
/// options.
pub fn parse_document(source: &str) -> Result<Document, ParseError> {
    parse_document_with(source, &ParseOptions::new())
}

/// Parses text containing any number of top-level S-expressions and `#` comments.
pub fn parse_document_with(source: &str, options: &ParseOptions) -> Result<Document, ParseError> {
    let mut parser = Parser::new(source, options);
    let mut items = Vec::new();

    loop {
        match parser.next(0)? {
            Found::Value(value) => items.push(Item::Value(value)),
            Found::Comment(comment) => items.push(Item::Comment(comment)),
            Found::Close(at) => {
                return Err(ParseError::new(ParseErrorKind::UnexpectedCloseParen, source, at));
            }
            Found::End => return Ok(Document { items }),
        }
    }
}

/// Reads the items of the list in a text, which must have exactly one S-expression, one at a time.
///
/// All values of a large file take much more memory than what is made from them. With this, only
/// those of one item are there at the same time:
///
/// ```
/// use cva_kicad_sexpr::{ItemReader, ParseOptions};
///
/// let mut reader = ItemReader::new("(net_names \"GND\" \"VCC\")", &ParseOptions::new()).unwrap();
/// let mut length = 0;
/// while let Some(item) = reader.next_item().unwrap() {
///     length += item.as_string().map_or(0, str::len);
///     reader.free(item);
/// }
/// assert_eq!(length, 6);
/// ```
///
/// What is wrong with the text is only found when the reader gets there.
#[derive(Clone, Debug)]
pub struct ItemReader<'a> {
    parser: Parser<'a>,

    /// Where the list starts, or `None` after its end.
    open: Option<usize>,
}

impl<'a> ItemReader<'a> {
    /// Starts to read the list in `source`. Fails if there is something else before it.
    ///
    /// [`max_memory`](ParseOptions::max_memory) is for all items that were read and not
    /// [freed](Self::free), and what was [spent](Self::spend).
    pub fn new(source: &'a str, options: &ParseOptions) -> Result<Self, ParseError> {
        let mut parser = Parser::new(source, options);
        parser.skip_to_value();
        let start = parser.pos;
        let kind = match source.as_bytes().get(start) {
            Some(b'(') => {
                parser.pos += 1;
                parser.at_line_start = false;
                return Ok(Self { parser, open: Some(start) });
            }
            Some(b')') => ParseErrorKind::UnexpectedCloseParen,
            Some(_) => ParseErrorKind::NotAList,
            None => ParseErrorKind::NoValue,
        };
        Err(ParseError::new(kind, source, start))
    }

    /// Where the list starts, or `None` after its end.
    pub fn start(&self) -> Option<usize> {
        self.open
    }

    /// The next item of the list, or `None` after the last one.
    pub fn next_item(&mut self) -> Result<Option<Value>, ParseError> {
        let source = self.parser.source;
        let Some(open) = self.open else { return Ok(None) };
        loop {
            match self.parser.next(1)? {
                Found::Value(value) => return Ok(Some(value)),
                Found::Comment(_) => {}
                Found::End => {
                    return Err(ParseError::new(ParseErrorKind::UnclosedList, source, open));
                }
                Found::Close(_) => break,
            }
        }

        self.open = None;
        self.parser.skip_to_value();
        let rest = self.parser.pos;
        let kind = match source.as_bytes().get(rest) {
            None => return Ok(None),
            Some(b')') => ParseErrorKind::UnexpectedCloseParen,
            Some(_) => ParseErrorKind::TrailingContent,
        };
        Err(ParseError::new(kind, source, rest))
    }

    /// Drops an item, so that there is memory for others.
    pub fn free(&mut self, item: Value) {
        self.parser.memory_left = self.parser.memory_left.saturating_add(item.parsing_memory());
    }

    /// How much memory is left of what there is for items and all else.
    pub fn memory_left(&self) -> u64 {
        self.parser.memory_left
    }

    /// Takes memory for something else, such as what is made from an item, from that which is left.
    pub fn spend(&mut self, bytes: u64) -> Result<(), ParseError> {
        self.parser.spend(bytes, self.parser.pos)
    }
}

/// Something in a text.
enum Found {
    Value(Value),

    /// A comment that is not in a list.
    Comment(Comment),

    /// The end, at this offset, of a list that was open already.
    Close(usize),

    /// The end of the text.
    End,
}

/// A place in a text that is being read.
#[derive(Clone, Debug)]
struct Parser<'a> {
    source: &'a str,
    strings: StringSyntax,
    pos: usize,

    /// Whether nothing but whitespace is before `pos` on its line. A '#' is only a comment there.
    at_line_start: bool,

    memory_left: u64,
}

impl<'a> Parser<'a> {
    fn new(source: &'a str, options: &ParseOptions) -> Self {
        Self {
            source,
            strings: options.strings,
            pos: 0,
            at_line_start: true,
            memory_left: options.max_memory.unwrap_or(u64::MAX),
        }
    }

    /// Uses up what something at an offset takes.
    fn spend(&mut self, bytes: u64, offset: usize) -> Result<(), ParseError> {
        let left = self.memory_left.checked_sub(bytes);
        self.memory_left =
            left.ok_or_else(|| ParseError::new(ParseErrorKind::TooLarge, self.source, offset))?;
        Ok(())
    }

    fn skip_space(&mut self) {
        let bytes = self.source.as_bytes();
        let space = space_for(self.strings);

        while self.pos < bytes.len() && space(bytes[self.pos]) {
            if bytes[self.pos] == b'\n' {
                self.at_line_start = true;
            }

            self.pos += 1;
        }
    }

    /// If there is a comment here, goes on to its end, and gives what it covers.
    fn skip_comment(&mut self) -> Option<Span> {
        let bytes = self.source.as_bytes();
        let start = self.pos;

        // Library tables have no comments.
        if self.strings != StringSyntax::Standard
            || !self.at_line_start
            || bytes.get(start) != Some(&b'#')
        {
            return None;
        }

        let line_end = memchr(b'\n', &bytes[start..]).map_or(bytes.len(), |i| start + i);
        let mut text_end = line_end;

        while text_end > start + 1 && bytes[text_end - 1] == b'\r' {
            text_end -= 1;
        }

        self.pos = line_end;
        Some(Span::new(start, text_end))
    }

    /// Goes on to what is neither whitespace nor a comment.
    fn skip_to_value(&mut self) {
        self.skip_space();

        while self.skip_comment().is_some() {
            self.skip_space();
        }
    }

    /// Reads the next thing in the text. `depth` is how many lists are open already.
    fn next(&mut self, depth: usize) -> Result<Found, ParseError> {
        let source = self.source;
        let bytes = source.as_bytes();
        let space = space_for(self.strings);

        // Lists opened here: offset of the '(' and the items collected so far.
        let mut stack: Vec<(usize, Vec<Value>)> = Vec::new();

        loop {
            self.skip_space();

            if let Some(span) = self.skip_comment() {
                // KiCad ignores comments entirely; keep the ones that can be written back.
                if depth == 0 && stack.is_empty() {
                    let text = &source[span.start + 1..span.end];
                    self.spend(LIST_MEMORY + text_memory(text), span.start)?;
                    return Ok(Found::Comment(Comment::parsed(text.to_owned(), span)));
                }

                continue;
            }

            let start = self.pos;
            let Some(&byte) = bytes.get(start) else {
                return match stack.last() {
                    Some(&(open, _)) => {
                        Err(ParseError::new(ParseErrorKind::UnclosedList, source, open))
                    }
                    None => Ok(Found::End),
                };
            };
            self.at_line_start = false;

            let value = match byte {
                b'(' => {
                    if depth + stack.len() >= MAX_DEPTH {
                        return Err(ParseError::new(ParseErrorKind::TooDeep, source, start));
                    }

                    self.spend(LIST_MEMORY, start)?;
                    stack.push((start, Vec::new()));
                    self.pos += 1;
                    continue;
                }

                b')' => {
                    self.pos += 1;
                    let Some((open, items)) = stack.pop() else { return Ok(Found::Close(start)) };
                    Value::List(List { items, span: Some(Span::new(open, self.pos)) })
                }

                b'"' => {
                    // Its length is only known once it was read, so that stops when it is too long.
                    let max_len = usize::try_from(self.memory_left / 2).unwrap_or(usize::MAX);
                    let (text, end) = match self.strings {
                        StringSyntax::Standard => lex_string(source, start, max_len)?,
                        StringSyntax::LibraryTable => {
                            lex_library_table_string(source, start, max_len)?
                        }
                    };
                    self.pos = end;
                    self.spend(ATOM_MEMORY + text_memory(&text), start)?;
                    Value::Atom(Atom::parsed(AtomKind::String, text, Span::new(start, end)))
                }

                _ => {
                    let ends = |&byte: &u8| space(byte) || matches!(byte, b'(' | b')');
                    let length = bytes[start..].iter().position(ends);
                    self.pos = length.map_or(bytes.len(), |length| start + length);

                    let text = &source[start..self.pos];
                    let is_number = is_number(text.as_bytes());
                    let kind = if is_number { AtomKind::Number } else { AtomKind::Symbol };
                    self.spend(ATOM_MEMORY + text_memory(text), start)?;
                    Value::Atom(Atom::parsed(kind, text.to_owned(), Span::new(start, self.pos)))
                }
            };

            match stack.last_mut() {
                Some((_, items)) => items.push(value),
                None => return Ok(Found::Value(value)),
            }
        }
    }
}

/// The most memory that a value takes in the list it is in: while that grows, there is the old room
/// and the new, which is twice as large.
const ATOM_MEMORY: u64 = 3 * size_of::<Value>() as u64;

/// The same for a list, which has room for four values at first.
const LIST_MEMORY: u64 = ATOM_MEMORY + 4 * size_of::<Value>() as u64;

/// The most memory that the text of an atom takes. It may have more room than it needs.
fn text_memory(text: &str) -> u64 {
    2 * text.len() as u64 + 8
}

impl Value {
    /// The most memory that parsing the value takes, in bytes, roughly. See
    /// [`ParseOptions::max_memory`].
    pub fn parsing_memory(&self) -> u64 {
        match self {
            Self::Atom(atom) => ATOM_MEMORY + text_memory(atom.text()),
            Self::List(list) => {
                LIST_MEMORY + list.items.iter().map(Self::parsing_memory).sum::<u64>()
            }
        }
    }
}

/// Lexes a [`StringSyntax::Standard`] string starting at the opening quote at `start`. Returns
/// the decoded contents and the offset just past the closing quote. Stops if the contents are
/// longer than `max_len` bytes.
fn lex_string(source: &str, start: usize, max_len: usize) -> Result<(String, usize), ParseError> {
    let bytes = source.as_bytes();
    let unterminated = || ParseError::new(ParseErrorKind::UnterminatedString, source, start);
    let mut buf = Vec::new();
    let mut i = start + 1;

    loop {
        if buf.len() > max_len {
            return Err(ParseError::new(ParseErrorKind::TooLarge, source, start));
        }

        match bytes.get(i).copied() {
            None | Some(b'\n') => return Err(unterminated()),

            Some(b'"') => {
                i += 1;
                break;
            }

            Some(b'\\') => {
                i += 1;

                let Some(escape) = bytes.get(i).copied() else {
                    return Err(unterminated());
                };

                i += 1;

                match escape {
                    b'"' | b'\\' => buf.push(escape),
                    b'a' => buf.push(0x07),
                    b'b' => buf.push(0x08),
                    b'f' => buf.push(0x0c),
                    b'n' => buf.push(b'\n'),
                    b'r' => buf.push(b'\r'),
                    b't' => buf.push(b'\t'),
                    b'v' => buf.push(0x0b),

                    b'x' => {
                        let (value, len) = read_digits(&bytes[i..], 2, 16);
                        buf.push(if len > 0 { value } else { b'x' });
                        i += len;
                    }

                    _ => {
                        // Not a recognized escape letter: try octal starting at this character.
                        i -= 1;
                        let (value, len) = read_digits(&bytes[i..], 3, 8);
                        buf.push(if len > 0 { value } else { b'\\' });
                        i += len;
                    }
                }
            }

            Some(b) => {
                buf.push(b);
                i += 1;
            }
        }
    }

    finish_string(source, start, buf, i)
}

/// Lexes a [`StringSyntax::LibraryTable`] string, following `QUOTED_TEXT` in KiCad's
/// `library_table_grammar.h` and its unescaping in `library_table_parser.cpp`.
fn lex_library_table_string(
    source: &str,
    start: usize,
    max_len: usize,
) -> Result<(String, usize), ParseError> {
    let bytes = source.as_bytes();
    let unterminated = || ParseError::new(ParseErrorKind::UnterminatedString, source, start);
    let mut buf = Vec::new();
    let mut i = start + 1;

    loop {
        if buf.len() > max_len {
            return Err(ParseError::new(ParseErrorKind::TooLarge, source, start));
        }

        match bytes.get(i).copied() {
            None => return Err(unterminated()),

            Some(b'"') => {
                i += 1;
                break;
            }

            Some(b'\\') => {
                let Some(escape) = bytes.get(i + 1).copied() else {
                    return Err(unterminated());
                };

                match escape {
                    b'n' => buf.push(b'\n'),
                    b'r' => buf.push(b'\r'),
                    b'\\' | b'"' => buf.push(escape),
                    _ => buf.extend_from_slice(&[b'\\', escape]),
                }

                i += 2;
            }

            Some(b) => {
                buf.push(b);
                i += 1;
            }
        }
    }

    finish_string(source, start, buf, i)
}

fn finish_string(
    source: &str,
    start: usize,
    buf: Vec<u8>,
    end: usize,
) -> Result<(String, usize), ParseError> {
    match String::from_utf8(buf) {
        Ok(text) => Ok((text, end)),
        Err(_) => Err(ParseError::new(ParseErrorKind::InvalidUtf8, source, start)),
    }
}

/// Reads up to `max` digits in `radix` from the front of `bytes`. Returns the value truncated to
/// a byte (as KiCad's `(char) strtoul(...)` does) and the number of digits consumed.
fn read_digits(bytes: &[u8], max: usize, radix: u32) -> (u8, usize) {
    let mut value = 0u32;
    let mut len = 0;

    while len < max {
        match bytes.get(len).and_then(|&b| (b as char).to_digit(radix)) {
            Some(d) => value = value * radix + d,
            None => break,
        }

        len += 1;
    }

    (value as u8, len)
}

/// Whitespace as `DSNLEXER` defines it. NUL is included because PCAD files contain it.
pub(crate) fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\n' | b'\r' | b'\t' | 0)
}

/// Characters that end a bare token.
pub(crate) fn is_sep(b: u8) -> bool {
    is_space(b) || b == b'(' || b == b')'
}

/// Whitespace in library tables: what KiCad's PEGTL grammar ends tokens at, besides parentheses.
pub(crate) fn is_table_space(b: u8) -> bool {
    matches!(b, b' ' | b'\n' | b'\r' | b'\t')
}

/// The whitespace of text in a given syntax.
pub(crate) fn space_for(syntax: StringSyntax) -> fn(u8) -> bool {
    match syntax {
        StringSyntax::Standard => is_space,
        StringSyntax::LibraryTable => is_table_space,
    }
}

/// `DSNLEXER::isNumber`: `[-+]?[0-9]*\.?[0-9]*([eE][-+]?[0-9]+)?`, requiring at least one digit
/// in the mantissa, and matching the whole token.
pub(crate) fn is_number(s: &[u8]) -> bool {
    let mut i = 0;
    let mut saw_number = false;

    if matches!(s.first(), Some(b'-' | b'+')) {
        i += 1;
    }

    while i < s.len() && s[i].is_ascii_digit() {
        i += 1;
        saw_number = true;
    }

    if i < s.len() && s[i] == b'.' {
        i += 1;

        while i < s.len() && s[i].is_ascii_digit() {
            i += 1;
            saw_number = true;
        }
    }

    if saw_number && i < s.len() && (s[i] == b'e' || s[i] == b'E') {
        i += 1;
        saw_number = false;

        if i < s.len() && (s[i] == b'-' || s[i] == b'+') {
            i += 1;
        }

        while i < s.len() && s[i].is_ascii_digit() {
            i += 1;
            saw_number = true;
        }
    }

    saw_number && i == s.len()
}

fn memchr(needle: u8, haystack: &[u8]) -> Option<usize> {
    haystack.iter().position(|&b| b == needle)
}

#[cfg(test)]
mod tests {
    use {super::*, crate::Location};

    fn atom(src: &str) -> Atom {
        parse(src).unwrap().as_atom().unwrap().clone()
    }

    fn err(src: &str) -> ParseError {
        parse_document(src).unwrap_err()
    }

    #[test]
    fn atom_kinds() {
        assert_eq!(atom("abc").kind(), AtomKind::Symbol);
        assert_eq!(atom("1.27").kind(), AtomKind::Number);
        assert_eq!(atom("-1e-3").kind(), AtomKind::Number);
        assert_eq!(atom("0.254mm").kind(), AtomKind::Symbol);
        assert_eq!(atom("\"1.27\"").kind(), AtomKind::String);
        assert_eq!(atom("a\"b").text(), "a\"b");
    }

    #[test]
    fn nested_lists_and_spans() {
        let src = "(kicad_pcb (version 20240108)\n\t(generator \"pcbnew\"))";
        let value = parse(src).unwrap();
        let root = value.as_list().unwrap();

        assert!(root.is("kicad_pcb"));
        assert_eq!(root.span, Some(Span::new(0, src.len())));

        let version = root.child("version").unwrap();
        assert_eq!(version.args()[0].as_i64(), Some(20240108));
        assert_eq!(
            &src[version.span.unwrap().start..version.span.unwrap().end],
            "(version 20240108)"
        );

        let generator = root.child("generator").unwrap();
        assert_eq!(generator.args()[0].as_string(), Some("pcbnew"));
        assert_eq!(generator.span.unwrap().location(src), Location { line: 2, column: 2 });
    }

    #[test]
    fn whitespace_includes_nul() {
        let value = parse("(a\0b)").unwrap();
        assert_eq!(value.as_list().unwrap().items.len(), 2);
    }

    #[test]
    fn library_tables_have_no_comments() {
        // As KiCad's library-table grammar reads them: `#` is a token and NUL is not whitespace.
        let table = ParseOptions::new().with_strings(StringSyntax::LibraryTable);
        let document =
            parse_document_with("# not a comment\n(t\n  #(lib x)\n a\0b)", &table).unwrap();
        let values: Vec<String> = document.values().map(Value::to_string).collect();
        assert_eq!(values, ["#", "not", "a", "comment", "(t # (lib x) a\0b)"]);
    }

    #[test]
    fn adjacent_tokens() {
        let value = parse("(a(b)c\"d\")").unwrap();
        let items = &value.as_list().unwrap().items;
        // A '"' inside a bare token does not start a string.
        assert_eq!(items.len(), 3);
        assert_eq!(items[2].as_symbol(), Some("c\"d\""));
    }

    #[test]
    fn string_escapes() {
        assert_eq!(atom(r#""a\"b\\c""#).text(), "a\"b\\c");
        assert_eq!(atom(r#""\a\b\f\n\r\t\v""#).text(), "\x07\x08\x0c\n\r\t\x0b");
        assert_eq!(atom(r#""\x41\x4a\x4""#).text(), "AJ\x04");
        assert_eq!(atom(r#""\xg""#).text(), "xg");
        assert_eq!(atom(r#""\101\0""#).text(), "A\0");
        assert_eq!(atom(r#""\8\q""#).text(), "\\8\\q");
        assert_eq!(atom(r#""\303\251""#).text(), "é");
        assert_eq!(atom("\"tab\there\"").text(), "tab\there");
    }

    #[test]
    fn library_table_strings() {
        let options = ParseOptions::new().with_strings(StringSyntax::LibraryTable);
        let atom = |src: &str| parse_with(src, &options).unwrap().as_atom().unwrap().clone();

        assert_eq!(atom(r#""C:\libs\foo\bar""#).text(), r"C:\libs\foo\bar");
        assert_eq!(atom(r#""a\"b\\c\nd\re""#).text(), "a\"b\\c\nd\re");
        assert_eq!(atom(r#""\t\101\x41""#).text(), r"\t\101\x41");
        assert_eq!(atom("\"two\nlines\"").text(), "two\nlines");
        assert_eq!(
            parse_with("\"abc\\", &options).unwrap_err().kind(),
            ParseErrorKind::UnterminatedString
        );
    }

    #[test]
    fn string_errors() {
        assert_eq!(err("\"abc").kind(), ParseErrorKind::UnterminatedString);
        assert_eq!(err("(a \"abc\ndef\")").kind(), ParseErrorKind::UnterminatedString);
        assert_eq!(err("(a \"abc\ndef\")").offset(), 3);
        assert_eq!(err("\"abc\\").kind(), ParseErrorKind::UnterminatedString);
        assert_eq!(err("\"\\xff\"").kind(), ParseErrorKind::InvalidUtf8);
    }

    #[test]
    fn paren_errors() {
        let e = err("(a (b)\n  (c");
        assert_eq!(e.kind(), ParseErrorKind::UnclosedList);
        assert_eq!(e.location(), Location { line: 2, column: 3 });

        let e = err("(a))");
        assert_eq!(e.kind(), ParseErrorKind::UnexpectedCloseParen);
        assert_eq!(e.offset(), 3);

        let deep = "(".repeat(MAX_DEPTH + 1);
        assert_eq!(err(&deep).kind(), ParseErrorKind::TooDeep);

        let ok = format!("{}{}", "(".repeat(MAX_DEPTH), ")".repeat(MAX_DEPTH));
        assert!(parse(&ok).is_ok());
    }

    #[test]
    fn limited_memory() {
        let text = "(a \"b\" (c 1.5 ()))";
        let value = parse(text).unwrap();
        let memory = value.parsing_memory();
        let parse =
            |text, memory| parse_document_with(text, &ParseOptions::new().with_max_memory(memory));
        assert_eq!(parse(text, memory).unwrap().values().next(), Some(&value));

        let error = parse(text, memory - 1).unwrap_err();
        assert_eq!((error.kind(), error.offset()), (ParseErrorKind::TooLarge, 14));
        assert_eq!(parse(text, 0).unwrap_err().offset(), 0);
        // Comments count too.
        assert_eq!(parse("#a", 10).unwrap_err().kind(), ParseErrorKind::TooLarge);
    }

    #[test]
    fn items_one_at_a_time() {
        let read = |text: &str| -> Result<Vec<Value>, ParseError> {
            let mut reader = ItemReader::new(text, &ParseOptions::new())?;
            let mut items = Vec::new();
            while let Some(item) = reader.next_item()? {
                items.push(item);
            }
            // It stays at the end.
            assert_eq!(reader.next_item(), Ok(None));
            Ok(items)
        };

        let deep = format!("{}{}", "(".repeat(MAX_DEPTH), ")".repeat(MAX_DEPTH));
        for text in [
            "()",
            "(a)",
            " # comment\n(a \"b\" (c 1.5 ())\n# another\n 2)\n# last\n",
            "(#a\n#b\n)",
            &deep,
        ] {
            let Value::List(list) = parse(text).unwrap() else { panic!("{text} is not a list") };
            assert_eq!(read(text), Ok(list.items), "{text}");
        }

        let deeper = format!("({deep})");
        for text in ["", "# a", ")", "(", "(a (b)", "(a (b", "(a))", "(a) b", "(\"a", &deeper] {
            assert_eq!(read(text).unwrap_err(), parse(text).unwrap_err(), "{text}");
        }
        let error = read(" a").unwrap_err();
        assert_eq!((error.kind(), error.offset()), (ParseErrorKind::NotAList, 1));
    }

    #[test]
    fn memory_for_items() {
        let memory = parse("(a b)").unwrap().parsing_memory();
        let options = ParseOptions::new().with_max_memory(2 * memory - 1);
        let mut reader = ItemReader::new("((a b) (a b) (a b))", &options).unwrap();

        // There is only enough for one at a time.
        let first = reader.next_item().unwrap().unwrap();
        assert_eq!(reader.clone().next_item().unwrap_err().kind(), ParseErrorKind::TooLarge);
        reader.free(first);
        let second = reader.next_item().unwrap().unwrap();
        reader.free(second);

        reader.spend(memory).unwrap();
        let error = reader.next_item().unwrap_err();
        assert_eq!((error.kind(), error.offset()), (ParseErrorKind::TooLarge, 16));
    }

    /// What a string has inside is limited while it is read.
    #[test]
    fn limited_strings() {
        for syntax in [StringSyntax::Standard, StringSyntax::LibraryTable] {
            let read = |text: &str, len: u64| {
                let memory = ATOM_MEMORY + 2 * len + 8;
                let options = ParseOptions::new().with_strings(syntax).with_max_memory(memory);
                parse_with(text, &options).map(|_| ()).map_err(|error| error.kind())
            };
            let text = format!("\"{}\"", "a".repeat(1_000));
            assert_eq!(read(&text, 1_000), Ok(()));
            assert_eq!(read(&text, 999), Err(ParseErrorKind::TooLarge));
            // It stops long before the end, where it would find that there is no quote.
            let unterminated = &text[..1_001];
            assert_eq!(read(unterminated, 1_000), Err(ParseErrorKind::UnterminatedString));
            assert_eq!(read(unterminated, 500), Err(ParseErrorKind::TooLarge));
        }
    }

    #[test]
    fn single_value() {
        assert_eq!(parse("  \n").unwrap_err().kind(), ParseErrorKind::NoValue);
        assert_eq!(parse("# only a comment\n").unwrap_err().kind(), ParseErrorKind::NoValue);
        let e = parse("(a) (b)").unwrap_err();
        assert_eq!(e.kind(), ParseErrorKind::TrailingContent);
        assert_eq!(e.offset(), 4);
    }

    #[test]
    fn comments() {
        let src =
            "# header\r\n(rule a\n  # inner comment (\n  (x))\n   #indented\n(b #notcomment)\n";
        let doc = parse_document(src).unwrap();

        let comments: Vec<_> = doc
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Comment(c) => Some(c.text()),
                Item::Value(_) => None,
            })
            .collect();
        assert_eq!(comments, [" header", "indented"]);

        let values: Vec<_> = doc.values().collect();
        assert_eq!(values.len(), 2);
        assert_eq!(values[0].to_string(), "(rule a (x))");
        assert_eq!(values[1].to_string(), "(b #notcomment)");
    }
}
