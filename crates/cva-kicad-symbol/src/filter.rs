//! Footprint filters, which are written in one field with spaces between them.

use cva_kicad_common::unescape;

/// Escapes a footprint filter for the space-separated `ki_fp_filters` field, so that it reads back
/// as the same filter: whitespace (which KiCad splits the field at) as `{space}`, `{tab}`, or
/// `{return}`, and a `{` that would start an escape as `{brace}`. A `{` after `$`, `~`, `^`, or `_`
/// is kept, as unescaping keeps it. A `$` directly before an escape is written as `{dollar}`, since
/// it would otherwise stop the escape from being read. `None` if the filter cannot be written so
/// that it reads back the same (a carriage return, which has no escape, or whitespace after `~`,
/// `^`, or `_`).
///
/// KiCad's own `EscapeString(..., CTX_NO_SPACE)` escapes only spaces, so a filter with a tab or an
/// escape-like `{...}` does not survive it; for other filters the result is the same.
pub(crate) fn escape_filter(filter: &str) -> Option<String> {
    let chars: Vec<char> = filter.chars().collect();

    // Whether each `$` must be written as `{dollar}`: it comes before an escape, which is
    // whitespace or another such `$`. Found from the end, so a run of dollars is handled.
    let mut dollar_escaped = vec![false; chars.len()];
    let mut next_is_escape = false;

    for (i, &c) in chars.iter().enumerate().rev() {
        next_is_escape = match c {
            ' ' | '\t' | '\n' => true,
            '$' => next_is_escape,
            _ => false,
        };
        dollar_escaped[i] = c == '$' && next_is_escape;
    }

    let mut out = String::with_capacity(filter.len());

    for (&c, &escape_dollar) in chars.iter().zip(&dollar_escaped) {
        match c {
            ' ' => out.push_str("{space}"),
            '\t' => out.push_str("{tab}"),
            '\n' => out.push_str("{return}"),
            '$' if escape_dollar => out.push_str("{dollar}"),
            '{' if !out.ends_with(['$', '~', '^', '_']) => out.push_str("{brace}"),
            c => out.push(c),
        }
    }

    (unescape(&out) == filter && !out.contains(['\r'])).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaping() {
        assert_eq!(escape_filter("SOIC 8*").as_deref(), Some("SOIC{space}8*"));
        assert_eq!(escape_filter("A\tB*").as_deref(), Some("A{tab}B*"));
        assert_eq!(escape_filter("A{slash}B*").as_deref(), Some("A{brace}slash}B*"));
        assert_eq!(escape_filter("${VAR}_~{over}").as_deref(), Some("${VAR}_~{over}"));
        assert_eq!(escape_filter("A$ B*").as_deref(), Some("A{dollar}{space}B*"));
        assert_eq!(escape_filter("A$$\tB").as_deref(), Some("A{dollar}{dollar}{tab}B"));
        assert_eq!(escape_filter("a\rb"), None);
        assert_eq!(escape_filter("a_ b"), None);

        for filter in [
            "a b",
            "A\tB*",
            "A{slash}B*",
            "x\ny",
            "{unknown}",
            "${VAR}",
            "~{over}",
            "{",
            "a{b",
            "A$ B*",
            "$$ $",
            "$",
            "${",
            "$ {x}",
        ] {
            let escaped = escape_filter(filter).unwrap();
            assert_eq!(unescape(&escaped), filter, "{escaped}");
            assert!(!escaped.contains([' ', '\t', '\n']), "{escaped}");
        }
    }
}
