//! Finds symbols in KiCad libraries by what somebody types.
//!
//! An [`Index`] has what there is to say about the symbols of a library, but not their drawings, so
//! the indexes of all of KiCad's libraries fit into a few megabytes. [`search`] looks through
//! several of them:
//!
//! ```
//! use {
//!     cva_kicad_symbol::SymbolLib,
//!     cva_kicad_symbol_search::{Index, search},
//! };
//!
//! let source = r#"(kicad_symbol_lib (version 20251024) (generator "kicad_symbol_editor")
//!     (symbol "C" (property "Description" "Unpolarized capacitor") (property "ki_keywords" "cap"))
//!     (symbol "R" (property "Description" "Resistor") (property "ki_keywords" "R res resistor"))
//!     (symbol "R_Small" (property "Description" "Resistor, small symbol")))"#;
//! let index = Index::new("Device", &SymbolLib::parse(source).unwrap());
//! let names = |text: &str| -> Vec<String> {
//!     search([&index], text, 10).map(|entry| entry.name.clone()).collect()
//! };
//! assert_eq!(names("res"), ["R", "R_Small"]);
//! assert_eq!(names("small resistor"), ["R_Small"]);
//! assert_eq!(names("Device:C"), ["C"]);
//! ```

use {
    cva_kicad_symbol::{Symbol, SymbolLib},
    std::{cmp::Reverse, collections::HashMap},
};

/// The most characters of a description that are kept.
const MAX_DESCRIPTION: usize = 500;

/// The symbols of a library, to be searched.
#[derive(Clone, Debug, Default)]
pub struct Index {
    entries: Vec<Entry>,
}

/// What there is to say about a symbol.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    /// The name of the library.
    pub library: String,

    /// The name of the symbol in it.
    pub name: String,

    /// What it is, in one line.
    pub description: String,

    /// How many units it has.
    pub units: u32,

    /// All that can be searched for, in lower case: the library and the name with a colon between
    /// them on the first line, the keywords on the second, and the description on the third.
    text: String,
}

impl Index {
    /// The symbols of `symbols`, which goes by the name `library`. Those that are derived from
    /// others have what they inherit from them. Those whose parents are missing are left out.
    pub fn new(library: &str, symbols: &SymbolLib) -> Self {
        let by_name: HashMap<&str, &Symbol> =
            symbols.symbols.iter().rev().map(|symbol| (symbol.name.as_str(), symbol)).collect();
        let entries = symbols.symbols.iter().filter_map(|symbol| {
            // From the symbol to its root. Broken libraries can go around in circles.
            let mut line = vec![symbol];
            while let Some(parent) = &line[line.len() - 1].extends {
                if line.len() > symbols.symbols.len() {
                    return None;
                }
                line.push(by_name.get(parent.as_str())?);
            }
            let fields = line.iter().filter_map(|symbol| symbol.property("Description"));
            let description =
                fields.map(|field| field.value.as_str()).find(|text| !text.is_empty());
            let keywords = line.iter().map(|symbol| symbol.keywords.as_str());
            let keywords = keywords.into_iter().find(|keywords| !keywords.is_empty());
            let [description, keywords] = [description, keywords].map(Option::unwrap_or_default);
            let units = line[line.len() - 1].unit_count();
            Some(Entry::new(library, &symbol.name, description, keywords, units))
        });
        Self { entries: entries.collect() }
    }

    /// The symbols, in the order of the library.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }
}

impl Entry {
    fn new(library: &str, name: &str, description: &str, keywords: &str, units: u32) -> Self {
        let one_line = |text: &str| {
            let text: String = text.chars().take(MAX_DESCRIPTION).collect();
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        let (description, keywords) = (one_line(description), one_line(keywords));
        let text = format!("{library}:{name}\n{keywords}\n{description}").to_lowercase();
        let (library, name) = (library.to_owned(), name.to_owned());
        Self { library, name, description, units, text }
    }

    /// How well this fits a word in lower case, or `None` if it does not have it at all.
    fn score(&self, word: &str) -> Option<u32> {
        let mut lines = self.text.splitn(3, '\n');
        let full_name = lines.next()?;
        // Names of libraries in files can have colons, but those of tables cannot.
        let (library, name) = full_name.split_once(':')?;
        let keywords = lines.next()?;
        let is_word = |text: &str| {
            text.split(|c: char| !c.is_alphanumeric()).any(|part| !part.is_empty() && part == word)
        };
        Some(if name == word || full_name == word {
            100
        } else if name.starts_with(word) || full_name.starts_with(word) && word.contains(':') {
            50
        } else if name.contains(word) {
            20
        } else if is_word(keywords) {
            15
        } else if full_name.contains(word) && library.starts_with(word) {
            10
        } else if self.text.contains(word) {
            5
        } else {
            return None;
        })
    }
}

/// The symbols that have all words of `text`, in names, keywords, or descriptions, the best first
/// and at most `max` of them. Without any words, these are the first of all.
///
/// Of those that fit equally well, those with shorter names come first, and then those of the first
/// of `indexes`.
pub fn search<'a>(
    indexes: impl IntoIterator<Item = &'a Index>,
    text: &str,
    max: usize,
) -> impl Iterator<Item = &'a Entry> {
    let text = text.to_lowercase();
    let words: Vec<&str> = text.split_whitespace().collect();
    let entries = indexes.into_iter().enumerate();
    let entries = entries.flat_map(|(index, of)| of.entries.iter().map(move |e| (index, e)));
    let mut found: Vec<_> = entries
        .filter_map(|(index, entry)| {
            let score = words.iter().try_fold(0, |sum, word| Some(sum + entry.score(word)?))?;
            let length = if words.is_empty() { 0 } else { entry.name.len() };
            Some(((Reverse(score), length, index), entry))
        })
        .collect();
    // This keeps the order of those that are equal.
    found.sort_by_key(|&(key, _)| key);
    found.into_iter().take(max).map(|(_, entry)| entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(library: &str, symbols: &str) -> Index {
        let source = format!(r#"(kicad_symbol_lib (version 20251024) (generator "t") {symbols})"#);
        Index::new(library, &SymbolLib::parse(&source).unwrap())
    }

    fn symbol(name: &str, more: &str) -> String {
        format!(r#"(symbol "{name}" {more})"#)
    }

    #[test]
    fn inherited() {
        let root = r#"(property "Description" "A  root") (property "ki_keywords" "a b")
            (symbol "Root_1_1") (symbol "Root_2_1")"#;
        let symbols = [
            symbol("Root", root),
            symbol("Child", r#"(extends "Root")"#),
            symbol("Other", r#"(extends "Child") (property "Description" "Other")"#),
            symbol("Lost", r#"(extends "Nothing")"#),
            symbol("Loop", r#"(extends "Loop")"#),
        ];
        let index = index("L", &symbols.concat());
        let entries = index.entries().iter();
        let entries = entries.map(|e| (e.name.as_str(), e.description.as_str(), e.units));
        let expected = [("Root", "A root", 2), ("Child", "A root", 2), ("Other", "Other", 2)];
        assert_eq!(entries.collect::<Vec<_>>(), expected);
        assert_eq!(search([&index], "b other", 9).count(), 1);
    }

    #[test]
    fn the_best_are_first() {
        let plain = |names: &[&str]| -> String { names.iter().map(|n| symbol(n, "")).collect() };
        let words = symbol("Pot", r#"(property "ki_keywords" "resistor r variable")"#);
        let device = index("Device", &(plain(&["R_Small", "LR", "R", "D"]) + &words));
        let mine = index("Mine", &plain(&["R", "Dr", "Ä"]));
        let found = |text: &str, max| -> Vec<String> {
            let found = search([&mine, &device], text, max);
            found.map(|entry| format!("{}:{}", entry.library, entry.name)).collect()
        };
        assert_eq!(
            found("R", 20),
            ["Mine:R", "Device:R", "Device:R_Small", "Mine:Dr", "Device:LR", "Device:Pot"]
        );
        assert_eq!(found("r", 2), ["Mine:R", "Device:R"]);
        assert_eq!(found("device:r", 9), ["Device:R", "Device:R_Small"]);
        assert_eq!(found("dev small", 9), ["Device:R_Small"]);
        assert_eq!(found("ä", 9), ["Mine:Ä"]);
        assert_eq!(found("", 4), ["Mine:R", "Mine:Dr", "Mine:Ä", "Device:R_Small"]);
        assert!(found("r nothing", 9).is_empty());
    }
}
