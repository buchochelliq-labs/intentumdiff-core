//! Defaults of Python type parameters (PEP 696, Python 3.13): `class Box[T = int]`.
//!
//! tree-sitter-python has no rule for them, in its newest release and on its main branch, so a
//! file with one could not be read at all. The grammar does read a bound at the same place, so the
//! `=` is given to it as `:`, or as `|` after a bound. One byte takes the place of one byte: every
//! position stays, and all text is taken from the real source, where the sign is still `=`.

/// The source with those signs replaced, or `None` when it has none.
pub(crate) fn readable(source: &str) -> Option<String> {
    let bytes = source.as_bytes();
    let mut out: Option<Vec<u8>> = None;
    let mut line = 0;
    while line < bytes.len() {
        let end = source[line..].find('\n').map_or(bytes.len(), |at| line + at);
        if let Some(open) = parameter_list(&source[line..end]) {
            for (at, sign) in signs(bytes, line + open) {
                out.get_or_insert_with(|| bytes.to_vec())[at] = sign;
            }
        }
        line = end + 1;
    }
    out.and_then(|bytes| String::from_utf8(bytes).ok())
}

/// Where the `[` stands in a line that declares a class, a function or a type alias.
fn parameter_list(line: &str) -> Option<usize> {
    let mut rest = line.trim_start();
    if let Some(after) = rest.strip_prefix("async ") {
        rest = after.trim_start();
    }
    let rest = ["class ", "def ", "type "].iter().find_map(|word| rest.strip_prefix(word))?.trim_start();
    let name = rest.len() - rest.trim_start_matches(|c: char| c.is_alphanumeric() || c == '_').len();
    let list = rest[name..].trim_start();
    (name > 0 && list.starts_with('[')).then(|| line.len() - list.len())
}

/// The `=` of each parameter in the list that opens at *open*, with the sign that is read instead.
fn signs(bytes: &[u8], open: usize) -> Vec<(usize, u8)> {
    let mut found = Vec::new();
    let mut depth = 0usize;
    let mut bound = false;
    let mut at = open;
    while at < bytes.len() {
        match bytes[at] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    return found;
                }
            }
            b',' if depth == 1 => bound = false,
            b':' if depth == 1 => bound = true,
            b'#' => {
                while at < bytes.len() && bytes[at] != b'\n' {
                    at += 1;
                }
            }
            quote @ (b'"' | b'\'') => {
                at += 1;
                while at < bytes.len() && bytes[at] != quote && bytes[at] != b'\n' {
                    at += 1 + usize::from(bytes[at] == b'\\');
                }
            }
            b'=' if depth == 1 => found.push((at, if bound { b'|' } else { b':' })),
            _ => {}
        }
        at += 1;
    }
    Vec::new() // The list does not end.
}

#[cfg(test)]
mod tests {
    use super::readable;

    #[test]
    fn only_the_defaults_of_type_parameters_change() {
        for (source, read) in [
            ("class A[T = int]: x = 1\n", Some("class A[T : int]: x = 1\n")),
            ("type A[T: str = 'a=]', *U] = f[1]\n", Some("type A[T: str | 'a=]', *U] = f[1]\n")),
            ("async def f[\n  T=int, # a = b\n  **P=[int],\n](a=1): pass\n", Some("async def f[\n  T:int, # a = b\n  **P:[int],\n](a=1): pass\n")),
            ("type = 1\ntype[a] = 2\nclass A[T]: x = 1\ndef f(a=[1]): pass\n", None),
            ("class A[T = int\n", None),
        ] {
            assert_eq!(readable(source).as_deref(), read, "{source}");
        }
    }
}
