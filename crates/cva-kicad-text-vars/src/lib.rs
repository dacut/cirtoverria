//! Text variable references (`${NAME}`), expanded as KiCad's `ExpandTextVars` does.
//!
//! Schematics and boards have different variables, so whoever uses this says what each of them
//! stands for:
//!
//! ```
//! use {
//!     cva_kicad_common::Budget,
//!     cva_kicad_text_vars::{TextBudget, finalize, resolve_text_vars},
//! };
//!
//! let all = Budget::unlimited();
//! let budget = TextBudget::new(&all);
//! let resolve = |name: &str, _depth| match name {
//!     "TITLE" => Some("Amplifier ${REVISION}".into()),
//!     "REVISION" => Some("B".into()),
//!     _ => None,
//! };
//! let text = resolve_text_vars("${TITLE}, ${OTHER}".into(), 0, &budget, &resolve);
//! assert_eq!(finalize(text, &all), "Amplifier B, ${OTHER}");
//! ```

use {
    cva_kicad_common::{Budget, TitleBlock},
    std::{borrow::Cow, cell::Cell},
};

/// How deeply references inside references are expanded (KiCad's default
/// `ResolveTextRecursionDepth`).
pub const MAX_DEPTH: usize = 6;

/// How deep a reference to something else by its name (`${R1:VALUE}`) can be. Names can be chained
/// (`${R1:R2:VALUE}`) with no text in between for [`MAX_DEPTH`] to apply to, so that following all
/// of them could run out of stack. KiCad has no limit; this is far more than anything needs.
pub const MAX_REFERENCE_DEPTH: usize = 64;

/// How much text resolving one piece of text may produce, in bytes. KiCad has no limit, so a
/// value referring to itself many times grows exponentially with [`MAX_DEPTH`].
pub const MAX_EXPANSION: usize = 64 * 1024;

/// How the names of variables begin that are messages for KiCad's checks of schematics and boards.
const CHECK_MESSAGES: [&str; 4] = ["ERC_WARNING", "ERC_ERROR", "DRC_WARNING", "DRC_ERROR"];

/// How much text can still be found for the variables in one piece of text.
#[derive(Debug)]
pub struct TextBudget<'a> {
    /// The rest of [`MAX_EXPANSION`].
    left: Cell<usize>,

    /// That of the design.
    all: &'a Budget,
}

impl<'a> TextBudget<'a> {
    /// The budget for one piece of text, which is part of `all`.
    pub fn new(all: &'a Budget) -> Self {
        Self { left: Cell::new(if all.is_exceeded() { 0 } else { MAX_EXPANSION }), all }
    }

    /// The budget that this is part of.
    pub fn all(&self) -> &'a Budget {
        self.all
    }

    /// Whether no more text can be found.
    pub fn is_used_up(&self) -> bool {
        self.left.get() == 0
    }

    /// `text`, if the budget covers its length, which is then taken from it; otherwise `None`, with
    /// the budget used up. Text that is borrowed is not copied for this.
    pub fn charge<'t>(&self, text: Cow<'t, str>) -> Option<Cow<'t, str>> {
        // The design's comes first: the text can be made already, even if there is too much of it.
        let is_in_all = self.all.spend(text.len()).is_ok();
        // Nothing counts as well: finding that many times would take very long.
        let left = self.left.get().checked_sub(text.len().max(1));
        let left = left.filter(|_| is_in_all && !self.is_used_up());
        self.left.set(left.unwrap_or(0));
        left.map(|_| text)
    }

    /// The value of the variable `name`, [charged](Self::charge). Names that no variable has count
    /// as well, since text can have very many of them to look for.
    fn charge_value<'t>(&self, name: &str, value: Option<Cow<'t, str>>) -> Option<Cow<'t, str>> {
        match value {
            Some(value) => self.charge(value),
            None => {
                self.left.set(self.left.get().saturating_sub(name.len().max(1)));
                None
            }
        }
    }

    /// Text made of some parts, or nothing if there is not enough memory for it in the design's
    /// budget. This is for the values of variables, which are [charged](Self::charge) next.
    pub fn join<'t>(&self, parts: impl IntoIterator<Item = &'t str, IntoIter: Clone>) -> String {
        let parts = parts.into_iter();
        let length = parts.clone().map(str::len).fold(0, usize::saturating_add);
        let Ok(_loan) = self.all.lend(length) else { return String::new() };
        let mut text = String::with_capacity(length);
        text.extend(parts);
        text
    }
}

/// Expands each `${token}` in `source` with `resolve`, leaving a token it cannot resolve as
/// `${token}`, as KiCad's `ExpandTextVars` does in its ERC context.
///
/// - A token that itself contains `${` or `@{` is expanded first, while `depth` is below
///   [`MAX_DEPTH`].
/// - `@{expression}` keeps its expression, with references inside it expanded but not
///   evaluated.
/// - An escaped reference (`\${...}` or `\@{...}`) is kept as written.
/// - An unterminated reference takes the rest of the text, and an empty one (`${}`) is dropped.
///
/// The caller reserves the memory for `source`'s own text, and `resolve` that for what it gives.
/// The result has no room for more than its text, which can be much shorter than `source`.
pub fn expand_text_vars<'v>(
    source: &str,
    depth: usize,
    resolve: &dyn Fn(&str) -> Option<Cow<'v, str>>,
) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;

    while let Some(at) = rest.find(['\\', '$', '@']) {
        let (before, found) = rest.split_at(at);
        out.push_str(before);

        // An escaped reference is copied through its closing brace.
        if let Some(inner) = found.strip_prefix('\\').and_then(strip_opening) {
            let end =
                closing_brace(inner).map_or(found.len(), |end| found.len() - inner.len() + end + 1);
            out.push_str(&found[..end]);
            rest = &found[end..];
            continue;
        }

        let Some(inner) = strip_opening(found) else {
            out.push_str(&found[..1]);
            rest = &found[1..];
            continue;
        };

        let is_expression = found.starts_with('@');
        let end = closing_brace(inner);
        let mut token = Cow::Borrowed(&inner[..end.unwrap_or(inner.len())]);
        rest = end.map_or("", |end| &inner[end + 1..]);

        if token.is_empty() {
            continue;
        }

        if (token.contains("${") || token.contains("@{")) && depth < MAX_DEPTH {
            token = Cow::Owned(expand_text_vars(&token, depth + 1, resolve));
        }

        if is_expression {
            out.push_str("@{");
            out.push_str(&token);
            out.push('}');
        } else {
            match resolve(&token) {
                Some(value) => out.push_str(&value),
                None => {
                    out.push_str("${");
                    out.push_str(&token);
                    out.push('}');
                }
            }
        }
    }

    out.push_str(rest);
    out.shrink_to_fit();
    out
}

/// What comes after the `${` or `@{` that `text` starts with, if it does.
fn strip_opening(text: &str) -> Option<&str> {
    text.strip_prefix("${").or_else(|| text.strip_prefix("@{"))
}

/// Where the brace is closed that was opened just before `text`, counting nested ones.
fn closing_brace(text: &str) -> Option<usize> {
    let mut nesting = 1;

    text.bytes().position(|byte| {
        match byte {
            b'{' => nesting += 1,
            b'}' => nesting -= 1,
            _ => {}
        }
        nesting == 0
    })
}

/// Expands references in passes until none are left or `depth` exceeds [`MAX_DEPTH`], as
/// KiCad's `ResolveTextVars` does. `resolve` is given each token and the pass's depth, from
/// which nested resolution continues. Every value found is charged to `budget`, and so is the name
/// of every variable that there is none for; once it runs out, tokens are left unresolved.
///
/// Messages for the checks of schematics and boards (such as `${ERC_ERROR text}`) are left out, as
/// KiCad does outside of these checks. Expressions (`@{...}`) are not evaluated.
pub fn resolve_text_vars<'t, 'v>(
    source: Cow<'t, str>,
    depth: usize,
    budget: &TextBudget<'_>,
    resolve: &dyn Fn(&str, usize) -> Option<Cow<'v, str>>,
) -> Cow<'t, str> {
    let mut text = source;
    let mut depth = depth;

    while (text.contains("${") || text.contains("@{")) && !budget.is_used_up() {
        depth += 1;

        if depth > MAX_DEPTH {
            break;
        }

        let Ok(loan) = budget.all().lend_for_text(&text) else { break };
        let pass = depth;
        let expanded = expand_text_vars(&text, 0, &|token| {
            if CHECK_MESSAGES.iter().any(|name| token.starts_with(name)) {
                Some("".into())
            } else if budget.is_used_up() {
                None
            } else {
                budget.charge_value(token, resolve(token, pass))
            }
        });

        if expanded == text {
            break;
        }

        drop(loan);
        text = expanded.into();
    }

    text
}

/// An entry of a title block, with the project's variables in it expanded, or `None` if `token`
/// does not name one. This is KiCad's `TITLE_BLOCK::TextVarResolver`, without the current date and
/// time. Every value found is charged to `budget`.
pub fn title_block_var<'v>(
    title_block: &TitleBlock,
    token: &str,
    budget: &TextBudget<'_>,
    project_var: &dyn Fn(&str) -> Option<Cow<'v, str>>,
) -> Option<String> {
    let value = match token {
        "ISSUE_DATE" => &title_block.date,
        "REVISION" => &title_block.revision,
        "TITLE" => &title_block.title,
        "COMPANY" => &title_block.company,
        _ => {
            let index = token
                .strip_prefix("COMMENT")
                .filter(|n| n.len() == 1)
                .and_then(|n| n.parse::<usize>().ok())
                .filter(|n| (1..=9).contains(n))?;
            title_block.comments.get(index - 1)?
        }
    };
    let _loan = budget.all().lend_for_text(value).ok()?;

    let value = expand_text_vars(value, 0, &|token| {
        (!budget.is_used_up()).then(|| budget.charge_value(token, project_var(token))).flatten()
    });
    let itself = value.strip_prefix("${").and_then(|rest| rest.strip_suffix('}'));
    (itself != Some(token)).then_some(value)
}

/// Turns escaped references (`\${...}`, `\@{...}`) into the text they stand for, as KiCad does
/// for text it shows (`FinalizeTextVarExpansion`). A copy is charged to `budget`, and has no room
/// for more than its text. There is no text if the budget is not enough for it.
pub fn finalize<'t>(text: Cow<'t, str>, budget: &Budget) -> Cow<'t, str> {
    if !text.contains("\\${") && !text.contains("\\@{") {
        return text;
    }

    // There are two copies for a moment.
    match budget.lend(text.len()) {
        Ok(_loan) if budget.spend(text.len()).is_ok() => {
            let mut text = text.replace("\\${", "${").replace("\\@{", "@{");
            text.shrink_to_fit();
            text.into()
        }
        _ => "".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expand(source: &str) -> String {
        let resolve = |token: &str| match token {
            "A" => Some("1".into()),
            "B1" => Some("two".into()),
            _ => None,
        };

        expand_text_vars(source, 0, &resolve)
    }

    #[test]
    fn references() {
        assert_eq!(expand("x${A}y"), "x1y");
        assert_eq!(expand("${C}"), "${C}");
        assert_eq!(expand("${B${A}}"), "two");
        assert_eq!(expand("@{${A}+1}"), "@{1+1}");
        assert_eq!(expand(r"\${A}${A}"), r"\${A}1");
        assert_eq!(expand("${}z"), "z");
        assert_eq!(expand("${A"), "1");
        assert_eq!(expand("${C"), "${C}");
        assert_eq!(expand("$A {A}"), "$A {A}");
        assert_eq!(expand(r"é\${ü"), r"é\${ü");
        assert_eq!(expand(r"\é$@${A}\"), r"\é$@1\");
        assert_eq!(expand("${é${A}}ü"), "${é1}ü");
    }

    #[test]
    fn passes() {
        let all = Budget::unlimited();
        let budget = TextBudget::new(&all);
        let resolve = |token: &str, depth: usize| match token {
            "A" => Some("${B}".into()),
            "B" => Some(format!("b{depth}").into()),
            "SELF" => Some("${SELF}${SELF}".into()),
            _ => None,
        };

        assert_eq!(resolve_text_vars("${A}".into(), 0, &budget, &resolve), "b2");
        assert_eq!(resolve_text_vars("${A}".into(), 5, &budget, &resolve), "${B}");
        let escaped = resolve_text_vars(r"\${A}".into(), 0, &budget, &resolve);
        assert_eq!(finalize(escaped, &all), "${A}");

        // A value that grows each pass stops at the depth limit, within the budget.
        let all = Budget::unlimited();
        let budget = TextBudget::new(&all);
        let grown = resolve_text_vars("${SELF}".into(), 0, &budget, &resolve);
        assert_eq!(grown.len(), "${SELF}".len() * 64);
    }

    #[test]
    fn messages_for_checks_are_left_out() {
        let all = Budget::unlimited();
        let resolve = |text: &'static str| {
            resolve_text_vars(text.into(), 0, &TextBudget::new(&all), &|_, _| Some("-".into()))
        };
        assert_eq!(resolve("a${ERC_ERROR no}b${DRC_WARNING}c"), "abc");
        assert_eq!(resolve("${ERC}"), "-");

        // Also after the last text that there is room for.
        let long = |_: &str, _| Some("-".repeat(MAX_EXPANSION).into());
        let text = "${A}${ERC_ERROR no}${B}".into();
        let text = resolve_text_vars(text, 0, &TextBudget::new(&all), &long);
        assert_eq!(text.trim_start_matches('-'), "${B}");
    }

    #[test]
    fn empty_values_have_an_end() {
        let all = Budget::unlimited();
        let budget = TextBudget::new(&all);
        let count = Cell::new(0);
        let resolve = |_: &str| {
            count.set(count.get() + 1);
            budget.charge("".into())
        };
        expand_text_vars(&"${A}".repeat(MAX_EXPANSION + 9), 0, &resolve);
        assert_eq!(count.get(), MAX_EXPANSION + 9);
        assert!(budget.is_used_up());
    }

    #[test]
    fn looking_for_what_is_not_there_has_an_end() {
        let all = Budget::unlimited();
        let budget = TextBudget::new(&all);
        let count = Cell::new(0);
        let text = "${AB}".repeat(MAX_EXPANSION);
        let resolve = |_: &str, _| {
            count.set(count.get() + 1);
            None
        };
        assert_eq!(resolve_text_vars((&*text).into(), 0, &budget, &resolve), text);
        assert_eq!(count.get(), MAX_EXPANSION / 2);

        let title_block = TitleBlock { title: text, ..TitleBlock::default() };
        let budget = TextBudget::new(&all);
        count.set(0);
        title_block_var(&title_block, "TITLE", &budget, &|token| resolve(token, 0));
        assert_eq!(count.get(), MAX_EXPANSION / 2);
    }
}
