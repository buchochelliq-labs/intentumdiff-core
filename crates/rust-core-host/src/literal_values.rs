//! Numbers and strings that are spelled differently and have the same value (#50).
//!
//! Numbers compare as exact decimals, never through a rounded `f64`, so `9007199254740992` and
//! `9007199254740993` stay different everywhere. Anything this module cannot read exactly has no
//! value here, and the edit is reported.
use crate::*;

/// Rule id recorded as `equivalence_proof` when only such spellings changed.
pub(crate) const VALUE_RESPELLING_RULE: &str = "core.literal.value_respelling";

const INTEGER_RULE: &str = "core.integer_literal.canonical_value.safe";
const NUMBER_RULE: &str = "core.number_literal.exact_decimal.safe";
const STRING_RULE: &str = "core.string_literal.decoded_value.safe";

fn ecmascript(language: &str) -> bool {
    matches!(language, "javascript" | "typescript" | "tsx")
}

fn is_number(node_type: &str) -> bool {
    matches!(node_type, "number" | "integer" | "float" | "integer_literal" | "int_literal" | "number_literal"
        | "numeric_literal" | "decimal_integer_literal" | "hex_integer_literal" | "octal_integer_literal"
        | "binary_integer_literal")
}

/// The decimal digits of an unsigned number written in `radix`.
fn to_decimal(digits: &str, radix: u32) -> Option<String> {
    if digits.is_empty() || digits.len() > 2048 {
        return None;
    }
    let mut out: Vec<u8> = vec![0]; // Least significant digit first.
    for digit in digits.chars() {
        let mut carry = digit.to_digit(radix)?;
        for place in out.iter_mut() {
            carry += u32::from(*place) * radix;
            *place = (carry % 10) as u8;
            carry /= 10;
        }
        while carry > 0 {
            out.push((carry % 10) as u8);
            carry /= 10;
        }
    }
    while out.len() > 1 && out.last() == Some(&0) {
        out.pop();
    }
    Some(out.iter().rev().map(|digit| char::from(b'0' + digit)).collect())
}

#[derive(PartialEq, Eq)]
struct Number {
    /// `int`, `float` or `number`, and the type suffix: values of two types are not one value.
    kind: String,
    /// Digits without zeros at either end, and the power of ten.
    digits: String,
    exponent: i64,
    radix: u32,
}

impl Number {
    fn new(kind: String, digits: &str, exponent: i64, radix: u32) -> Self {
        let digits = digits.trim_start_matches('0');
        let short = digits.trim_end_matches('0');
        let exponent = if short.is_empty() { 0 } else { exponent + (digits.len() - short.len()) as i64 };
        Self { kind, digits: short.to_owned(), exponent, radix }
    }

    fn fits_i32(&self) -> bool {
        (0..=9).contains(&self.exponent)
            && format!("0{}{}", self.digits, "0".repeat(self.exponent as usize)).parse::<u64>().is_ok_and(|v| v <= i32::MAX as u64)
    }

    fn text(&self) -> String {
        match (self.digits.as_str(), self.exponent) {
            ("", _) => "0".to_owned(),
            (digits, zeros @ 0..=20) => format!("{digits}{}", "0".repeat(zeros as usize)),
            (digits, exponent) => format!("{digits}e{exponent}"),
        }
    }
}

fn number(raw: &str, language: &str) -> Option<Number> {
    let raw = raw.trim().to_ascii_lowercase();
    let separator = if matches!(language, "c" | "cpp") { '\'' } else { '_' };
    let prefixed = ["0x", "0o", "0b"].iter().any(|prefix| raw.starts_with(prefix));
    let suffixes: &[&str] = match language {
        "python" => &[],
        "javascript" | "typescript" | "tsx" => &["n"],
        "go" => &[],
        "java" => &["l"],
        "c" | "cpp" | "csharp" => &["ull", "llu", "ul", "lu", "ll", "u", "l"],
        "rust" => &["i128", "u128", "isize", "usize", "i16", "i32", "i64", "u16", "u32", "u64", "i8", "u8"],
        _ => return None,
    };
    let suffix = suffixes.iter().copied().find(|suffix| raw.ends_with(suffix)).unwrap_or_default();
    let body = raw[..raw.len() - suffix.len()].replace(separator, "");
    if prefixed {
        let radix = match body.get(..2)? { "0x" => 16, "0o" => 8, _ => 2 };
        let kind = if ecmascript(language) && suffix.is_empty() { "number".to_owned() } else { format!("int{suffix}") };
        return Some(Number::new(kind, &to_decimal(&body[2..], radix)?, 0, radix));
    }
    let (mantissa, exponent) = match body.split_once('e') {
        Some((mantissa, exponent)) => (mantissa, Some(exponent.parse::<i64>().ok().filter(|e| (-1_000_000..=1_000_000).contains(e))?)),
        None => (body.as_str(), None),
    };
    let (whole, fraction) = mantissa.split_once('.').map_or((mantissa, None), |(whole, fraction)| (whole, Some(fraction)));
    let digits = format!("{whole}{}", fraction.unwrap_or_default());
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let is_integer = fraction.is_none() && exponent.is_none();
    // `010` is eight in some languages and ten or an error in others.
    if whole.len() > 1 && whole.starts_with('0') && (is_integer || ecmascript(language)) {
        return None;
    }
    let kind = match language {
        "javascript" | "typescript" | "tsx" if suffix.is_empty() => "number".to_owned(),
        _ if is_integer => format!("int{suffix}"),
        "python" => "float".to_owned(),
        _ => return None, // How a typed language rounds a float is not judged here.
    };
    Some(Number::new(kind, &digits, exponent.unwrap_or(0) - fraction.map_or(0, str::len) as i64, 10))
}

/// The value of a one-line JavaScript or JSON string.
fn script_string(raw: &str, json: bool) -> Option<String> {
    let quote = raw.chars().next().filter(|quote| *quote == '"' || (!json && *quote == '\''))?;
    let inner = raw.strip_prefix(quote)?.strip_suffix(quote)?;
    let mut units: Vec<u16> = Vec::new();
    let mut chars = inner.chars().peekable();
    let hex = |chars: &mut std::iter::Peekable<std::str::Chars<'_>>, count: usize| {
        (0..count).try_fold(0u32, |code, _| Some(code * 16 + chars.next()?.to_digit(16)?))
    };
    while let Some(ch) = chars.next() {
        if ch == quote || matches!(ch, '\n' | '\r') {
            return None;
        }
        if ch != '\\' {
            units.extend(ch.encode_utf16(&mut [0; 2]).iter());
            continue;
        }
        let code = match chars.next()? {
            'n' => 10, 'r' => 13, 't' => 9, 'b' => 8, 'f' => 12,
            same @ ('\\' | '"' | '/') => same as u32,
            '\'' if !json => 39,
            'v' if !json => 11,
            '0' if !json && !chars.peek().is_some_and(char::is_ascii_digit) => 0,
            'x' if !json => hex(&mut chars, 2)?,
            'u' if !json && chars.peek() == Some(&'{') => {
                chars.next();
                let mut code = 0u32;
                loop {
                    match chars.next()? {
                        '}' => break,
                        digit => code = code.checked_mul(16)?.checked_add(digit.to_digit(16)?)?,
                    }
                }
                units.extend(char::from_u32(code)?.encode_utf16(&mut [0; 2]).iter());
                continue;
            }
            'u' => hex(&mut chars, 4)?,
            _ => return None,
        };
        units.push(u16::try_from(code).ok()?);
    }
    String::from_utf16(&units).ok() // Half of a surrogate pair has no text to compare.
}

/// The rule and the shared value, when both spellings have the same one.
/// `in_markup`: a JSX attribute value, where a backslash is an ordinary character.
fn same_value(old: &str, new: &str, node_type: &str, language: &str, in_markup: bool) -> Option<(&'static str, String)> {
    if old == new {
        return None;
    }
    if is_number(node_type) {
        let (a, b) = (number(old, language)?, number(new, language)?);
        // Where the spelling can choose the type (`0xffffffff` is unsigned in C and -1 in Java),
        // only values that every int type holds are the same in two bases.
        let typed = !matches!(language, "python" | "javascript" | "typescript" | "tsx");
        if a != b && (a.kind != b.kind || a.digits != b.digits || a.exponent != b.exponent)
            || typed && a.radix != b.radix && !a.fits_i32()
        {
            return None;
        }
        let rule = if a.kind.starts_with("int") { INTEGER_RULE } else { NUMBER_RULE };
        return Some((rule, format!("{}({})", a.kind, a.text())));
    }
    if node_type != "string" {
        return None;
    }
    let value = match language {
        "python" => python_literals::equivalent_values(old, new)?.0,
        "json" | "javascript" | "typescript" | "tsx" => {
            if in_markup && (old.contains(['\\', '&']) || new.contains(['\\', '&'])) {
                return None;
            }
            let value = script_string(old, language == "json")?;
            // `"use strict"` with an escape in it is not a directive.
            if script_string(new, language == "json")? != value || value.starts_with("use ") {
                return None;
            }
            value
        }
        _ => return None,
    };
    Some((STRING_RULE, format!("string({value})")))
}

fn parent_is_markup(tree: &SemanticNode, id: &str) -> bool {
    let Some((parent, _)) = id.rsplit_once('.') else { return false };
    tree.descendants().iter().any(|node| node.id == parent && node.node_type.starts_with("jsx_"))
}

/// Drops the updates of a literal to another spelling of its value, and records what was dropped.
pub(crate) fn drop_respellings(
    changes: &mut Vec<ChangeDraft<'_>>, old_tree: &SemanticNode,
    old_source: &str, new_source: &str, language: &str,
) -> Vec<(Value, Value)> {
    let mut found = Vec::new();
    changes.retain(|change| {
        let (Some(old), Some(new)) = (change.old_node, change.new_node) else { return true };
        let literal = |node: &SemanticNode| is_number(&node.node_type) || node.node_type == "string";
        if change.change_type != "MODIFICATION" || !literal(old) || !literal(new)
            || is_number(&old.node_type) != is_number(&new.node_type)
        {
            return true;
        }
        let (Some(old_raw), Some(new_raw)) = (source_slice(old_source, &old.position), source_slice(new_source, &new.position))
        else { return true };
        let markup = language == "tsx" || language == "javascript";
        let in_markup = markup && old_raw.starts_with(['"', '\'']) && parent_is_markup(old_tree, &old.id);
        let Some((rule, value)) = same_value(old_raw, new_raw, &old.node_type, language, in_markup) else { return true };
        let (Some(old_span), Some(new_span)) =
            (rust_source_span_offsets(old_source, &old.position), rust_source_span_offsets(new_source, &new.position))
        else { return true };
        let evidence = RustSourceLiteralEvidence {
            old_label: old_raw.to_owned(), new_label: new_raw.to_owned(), canonical: value, old_span, new_span,
        };
        let (mut group, ignored) = rust_source_literal_group(&evidence, rule, "Both literal spellings have the same value.",
            "canonical_value_equivalence", "green", language, found.len(), "source_literal", 1.0);
        group["old_node_ids"] = json!([old.id]);
        group["new_node_ids"] = json!([new.id]);
        found.push((group, ignored));
        false
    });
    found
}

/// Whether two literals of the trees have one value, for the proof that nothing else changed.
pub(crate) fn respelled(old: &SemanticNode, new: &SemanticNode, old_raw: &str, new_raw: &str, language: &str, in_markup: bool) -> bool {
    is_number(&old.node_type) == is_number(&new.node_type)
        && same_value(old_raw, new_raw, &old.node_type, language, in_markup).is_some()
}

pub(crate) fn is_literal(node: &SemanticNode) -> bool {
    is_number(&node.node_type) || node.node_type == "string"
}

#[cfg(test)]
mod tests {
    use super::same_value;

    fn same(old: &str, new: &str, node_type: &str, language: &str) -> bool {
        same_value(old, new, node_type, language, false).is_some()
    }

    #[test]
    fn numbers_compare_by_their_exact_value() {
        for (old, new, language) in [
            ("170141183460469231731687303715884105728", "0x80000000000000000000000000000000", "python"),
            ("1.0", "1e0", "python"), ("0.10", "1e-1", "python"), ("0", "0x0", "python"),
            ("1.0", "1", "javascript"), ("0xff", "255", "typescript"), ("1_000", "1E3", "tsx"), (".5", "0.5", "javascript"),
            ("10n", "0xan", "javascript"), ("0xffL", "255l", "java"), ("0xFFu8", "255_u8", "rust"),
            ("1'000", "1000", "cpp"), ("0b11", "3", "go"), ("4294967296", "4_294_967_296", "java"),
        ] {
            assert!(same(old, new, "number", language), "{language}: {old} {new}");
        }
        for (old, new, language) in [
            ("1", "1.0", "python"), ("1", "1.0", "go"), ("1n", "1", "javascript"), ("1", "1L", "java"),
            ("9007199254740992", "9007199254740993", "javascript"), ("0.1", "0.10000000000000001", "javascript"),
            ("010", "10", "javascript"), ("010", "8", "c"), ("0xffffffff", "4294967295", "c"),
            ("1j", "1.0j", "python"), ("1.5f", "1.50f", "java"), ("0xf32", "0xf", "rust"), ("1", "1", "go"),
            ("1e9999999", "10e9999998", "python"), ("1e-9223372036854775808", "1E-9223372036854775808", "python"), ("0x", "0", "go"), ("", "0", "go"), ("1.0", "1e0", "json"),
        ] {
            assert!(!same(old, new, "number", language), "{language}: {old} {new}");
        }
    }

    #[test]
    fn strings_compare_by_their_decoded_value() {
        for (old, new, language) in [
            (r#""\u0061""#, "'a'", "javascript"), (r#""\u{1F600}""#, "\"\u{1F600}\"", "typescript"),
            (r#""\ud83d\ude00""#, "\"\u{1F600}\"", "json"), (r#""\x61\n""#, r#""a\u000a""#, "javascript"),
            (r#""\/""#, r#""/""#, "json"), (r#""\u0061""#, "'a'", "python"),
        ] {
            assert!(same(old, new, "string", language), "{language}: {old} {new}");
        }
        for (old, new, language) in [
            (r#""\ud83d""#, r#""\ud83e""#, "json"), (r#""\01""#, r#""\x001""#, "javascript"), (r#""\q""#, r#""q""#, "json"),
            (r#""use\u0020strict""#, r#""use strict""#, "javascript"), (r#"'a'"#, r#""a""#, "json"), ("`a`", "'a'", "javascript"),
            (r#"b"\u0061""#, r#"b"a""#, "python"), (r#""\u{110000}""#, r#""a""#, "javascript"), ("\"", "'", "javascript"),
            (r#""\u00é""#, "\"a\"", "javascript"), (r#""\u0061""#, r#""a""#, "ruby"),
        ] {
            assert!(!same(old, new, "string", language), "{language}: {old} {new}");
        }
        assert!(same_value(r#""\u0061""#, r#""a""#, "string", "tsx", true).is_none());
    }
}

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "literal_values_source_tests.rs"]
mod literal_values_source_tests;
