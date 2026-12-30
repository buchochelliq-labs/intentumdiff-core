//! Say which declaration a change is about, and what about it changed.
//!
//! The passes before this one see syntax nodes. A field whose type changed is one node replaced by
//! another, so it read `Change 'private int size = 0;' to 'private long size = 0;'`. The shared
//! declaration model (`intentumdiff_ast::declarations`) knows that this is the type of a field, and
//! its full name: `Change type of field 'Store.size' from 'int' to 'long'`.
//!
//! Only the wording changes, and only where the declarations account for ALL of the difference
//! inside the changed nodes. A description that covers anything else is left as it was. So is every
//! change in a file where the parser marked a syntax error.
use crate::opaque_payload::span_at;
use crate::invariance_groups::{rust_line_offsets, rust_offset_from_line_col};
use crate::SemanticNode;
use intentumdiff_ast::declarations::{
    declarations, Declaration, DeclarationKind as Kind, Modifier, Position, TypeRef, Visibility,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ops::Range;

/// A declaration, or a parameter of one, with its name as a reader would say it.
struct Named<'a> {
    /// `Store.size`; `key` for a parameter.
    path: String,
    /// `function 'Store.get'` for a parameter of it.
    of: Option<String>,
    /// `class 'Store'`: the place that the earlier passes name.
    owner: Option<String>,
    item: &'a Declaration,
    /// The function that a variable is bound to, or the item itself.
    callable: &'a Declaration,
    noun: &'static str,
    span: Range<usize>,
}

impl Named<'_> {
    fn display(&self) -> String {
        let name = match (self.item.kind, &self.owner) {
            (Kind::Constructor, Some(owner)) => format!("constructor of {owner}"),
            _ => format!("{} '{}'", self.noun, self.path),
        };
        match &self.of {
            Some(of) => format!("{name} of {of}"),
            None => name,
        }
    }
}

fn noun(kind: Kind) -> &'static str {
    match kind {
        Kind::Class => "class",
        Kind::Interface => "interface",
        Kind::Enum => "enum",
        Kind::EnumMember => "enum member",
        Kind::Record => "record",
        Kind::Function | Kind::Method => "function",
        Kind::Constructor => "constructor",
        Kind::Field => "field",
        Kind::Parameter => "parameter",
        Kind::Variable => "variable",
        Kind::TypeAlias => "type alias",
        _ => "module",
    }
}

/// One side of the review.
struct Side<'a> {
    source: &'a str,
    rust: bool,
    lines: Vec<usize>,
}

impl<'a> Side<'a> {
    fn new(source: &'a str, language: &str) -> Self {
        Self { source, rust: language == "rust", lines: rust_line_offsets(source) }
    }

    /// What a reader of the language calls it.
    fn noun(&self, item: &Declaration) -> &'static str {
        if item.function.is_some() {
            return "function";
        }
        if !self.rust {
            return noun(item.kind);
        }
        match item.kind {
            Kind::Class if tokens(self.source, self.before_name(item)).last().is_some_and(|t| &self.source[t.clone()] == "union") => "union",
            Kind::Class => "struct",
            Kind::Interface => "trait",
            Kind::Field | Kind::Variable if item.modifiers.contains(&Modifier::Const) => "constant",
            Kind::Variable => "static variable",
            kind => noun(kind),
        }
    }

    /// The modifiers and the keyword, empty when the name has no place of its own.
    fn before_name(&self, item: &Declaration) -> Range<usize> {
        match (self.range(item.position), item.name_position.and_then(|at| self.range(at))) {
            (Some(all), Some(name)) if all.start <= name.start => all.start..name.start,
            _ => 0..0,
        }
    }

    fn visibility(&self, item: &Declaration) -> Option<&str> {
        if !self.rust || item.visibility != Visibility::Internal {
            return visibility(item.visibility);
        }
        // `pub(crate)`, `pub(super)`: how far it reaches is only in what is written.
        let head = &self.source[self.before_name(item)];
        let written = &head[head.rfind("pub")?..];
        Some(&written[..=written.find(')')?]).filter(|text| !text.contains('\n'))
    }

    fn range(&self, at: Position) -> Option<Range<usize>> {
        let start = rust_offset_from_line_col(self.source, &self.lines, at.start_line, at.start_col)?;
        let end = rust_offset_from_line_col(self.source, &self.lines, at.end_line, at.end_col)?;
        (start <= end).then_some(start..end)
    }

    /// The names in `items` with the parameters after their function. Anything without a name of
    /// its own, or inside something without one, is left out: it cannot be said.
    fn named<'d>(&self, items: &'d [Declaration]) -> Vec<Named<'d>> {
        let mut out: Vec<Named<'d>> = Vec::new();
        for item in items.iter().skip(1) {
            let mut path = Vec::new();
            let mut at = Some(item);
            // The first item is the file. A Java package is its name, and not part of a path.
            while let Some(step) = at {
                let Some(name) = step.name.as_deref() else { break };
                path.push(name);
                at = match step.parent {
                    None | Some(0) => None,
                    Some(parent) => match items.get(parent) {
                        Some(above) => Some(above),
                        None => return Vec::new(),
                    },
                };
            }
            // The loop stopped at a container without a name.
            let (Some(span), None) = (self.range(item.position), at) else { continue };
            path.reverse();
            let mut path = path.join(".");
            let mut owner = item.parent.filter(|parent| *parent > 0)
                .map(|parent| format!("{} '{}'", self.noun(&items[parent]), path.rsplit_once('.').map_or("", |(above, _)| above)));
            // A Rust `impl` block can be for a type of another file, which is then no item here.
            if let (true, Some(name), Some(of)) = (self.rust, &item.name, &item.owner) {
                let full = format!("{of}.{name}");
                if full != path {
                    if !of.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.')) {
                        continue;
                    }
                    (path, owner) = (full, None);
                }
            }
            let callable = item.function.as_deref().unwrap_or(item);
            let named = Named { path, of: None, owner, item, callable, noun: self.noun(item), span };
            let of = named.display();
            out.push(named);
            for parameter in &callable.parameters {
                let (Some(name), Some(span)) = (&parameter.name, self.range(parameter.position)) else { continue };
                out.push(Named {
                    path: name.clone(),
                    of: Some(of.clone()),
                    owner: None,
                    item: parameter,
                    callable: parameter,
                    noun: self.noun(parameter),
                    span,
                });
            }
        }
        out
    }
}

/// Words and marks with their place in the source, without the space between them.
fn tokens(source: &str, within: Range<usize>) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut word = false;
    for (i, c) in source[within.clone()].char_indices() {
        let at = within.start + i;
        let is_word = c.is_alphanumeric() || matches!(c, '_' | '$' | '#');
        if is_word && word {
            out.last_mut().expect("a word has begun").end = at + c.len_utf8();
        } else if !c.is_whitespace() {
            out.push(at..at + c.len_utf8());
        }
        word = is_word;
    }
    out
}

/// The part of each side that differs: from the first token that does to the last.
///
/// `None` when the text around it is not the same to the letter. Tokens leave out the spaces, and
/// a space can be an edit of its own: `"a b"` to `"a  b"` beside a new type.
fn difference(old: (&str, Range<usize>), new: (&str, Range<usize>)) -> Option<(Range<usize>, Range<usize>)> {
    let (a, b) = (tokens(old.0, old.1.clone()), tokens(new.0, new.1.clone()));
    let same = |x: &Range<usize>, y: &Range<usize>| old.0[x.clone()] == new.0[y.clone()];
    let start = a.iter().zip(&b).take_while(|(x, y)| same(x, y)).count();
    let end = a[start..].iter().rev().zip(b[start..].iter().rev()).take_while(|(x, y)| same(x, y)).count();
    if start == a.len() && start == b.len() {
        return None;
    }
    let part = |all: &[Range<usize>], whole: &Range<usize>| match &all[start..all.len() - end] {
        // Nothing here: the place where the other side has something.
        [] => {
            let at = all.get(start).map_or(whole.end, |next| next.start);
            at..at
        }
        [first, .., last] => first.start..last.end,
        [only] => only.clone(),
    };
    let (x, y) = (part(&a, &old.1), part(&b, &new.1));
    // Next to the difference itself a space comes and goes with a word, as in `static make`.
    let before = |source: &str, whole: &Range<usize>, at: &Range<usize>| source[whole.start..at.start].trim_end().to_owned();
    let after = |source: &str, whole: &Range<usize>, at: &Range<usize>| source[at.end..whole.end].trim_start().to_owned();
    (before(old.0, &old.1, &x) == before(new.0, &new.1, &y) && after(old.0, &old.1, &x) == after(new.0, &new.1, &y))
        .then_some((x, y))
}

fn holds(outer: &Range<usize>, inner: &Range<usize>) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

/// The smallest declaration around `part`.
fn innermost<'n, 'a>(all: &'n [Named<'a>], part: &Range<usize>) -> Option<&'n Named<'a>> {
    all.iter().filter(|n| holds(&n.span, part)).min_by_key(|n| n.span.len())
}

/// The only declaration with this kind and name. Overloads share both, so neither is taken.
fn is_only(all: &[Named<'_>], one: &Named<'_>) -> bool {
    all.iter().filter(|n| n.item.kind == one.item.kind && n.path == one.path && n.of == one.of).count() == 1
}

/// A declaration's header on both sides, and the part of each that differs.
struct Edit<'e> {
    old: (&'e Side<'e>, &'e Named<'e>, Range<usize>),
    new: (&'e Side<'e>, &'e Named<'e>, Range<usize>),
}

impl Edit<'_> {
    /// Whether the difference is within this part of the declaration on both sides.
    fn within(&self, part: impl Fn(&Named<'_>) -> Option<Position>) -> bool {
        [&self.old, &self.new].into_iter().all(|(side, named, changed)| {
            part(named).and_then(|at| side.range(at)).is_some_and(|at| holds(&at, changed))
        })
    }

    fn type_change(&self) -> Option<String> {
        if !self.within(|n| n.callable.ty.as_ref().map(|t| t.position)) {
            return None;
        }
        let (old, new) = (self.old.1.callable.ty.as_ref()?, self.new.1.callable.ty.as_ref()?);
        let name = self.new.1.display();
        let what = match self.new.1.callable.kind {
            Kind::Function | Kind::Method => format!("return type of {name}"),
            // An alias is another name for the type.
            Kind::TypeAlias => name,
            _ => format!("type of {name}"),
        };
        from_to(&what, old, new)
    }

    fn supertype_change(&self) -> Option<String> {
        let (a, b) = (&self.old.1.item.supertypes, &self.new.1.item.supertypes);
        if a.len() != b.len() {
            return None;
        }
        let index = (0..a.len()).find(|&i| self.within(|n| n.item.supertypes.get(i).map(|t| t.position)))?;
        from_to(&format!("supertype of {}", self.new.1.display()), &a[index], &b[index])
    }

    /// `private`, `static` and the like. The difference must be before the name and outside the
    /// type and the annotations, or be the `?` after a TypeScript name.
    fn modifier_change(&self) -> Option<String> {
        let (a, b) = (self.old.1.item, self.new.1.item);
        if a.annotations != b.annotations || a.name != b.name {
            return None;
        }
        let before_name = [&self.old, &self.new].into_iter().all(|(side, named, changed)| {
            named.item.name_position.and_then(|at| side.range(at)).is_some_and(|name| changed.end <= name.start)
        });
        let gone: Vec<Modifier> = a.modifiers.iter().filter(|m| !b.modifiers.contains(m)).copied().collect();
        let come: Vec<Modifier> = b.modifiers.iter().filter(|m| !a.modifiers.contains(m)).copied().collect();
        let name = self.new.1.display();
        if a.visibility != b.visibility {
            if !gone.is_empty() || !come.is_empty() || !before_name || same_type(a, b).is_none() {
                return None;
            }
            return Some(format!("Change visibility of {name} from {} to {}", self.old.0.visibility(a)?, self.new.0.visibility(b)?));
        }
        same_type(a, b)?;
        let only_mark = |(side, _, changed): &(&Side<'_>, &Named<'_>, Range<usize>)| {
            matches!(&side.source[changed.clone()], "" | "?")
        };
        match (gone.as_slice(), come.as_slice()) {
            ([Modifier::Optional], []) if only_mark(&self.old) && only_mark(&self.new) => {
                Some(format!("Change {name} from optional to required"))
            }
            ([], [Modifier::Optional]) if only_mark(&self.old) && only_mark(&self.new) => {
                Some(format!("Change {name} from required to optional"))
            }
            ([one], []) if before_name => Some(format!("Remove '{}' from {name}", modifier(*one, self.new.0.rust)?)),
            ([], [one]) if before_name => Some(format!("Add '{}' to {name}", modifier(*one, self.new.0.rust)?)),
            _ => None,
        }
    }
}

fn from_to(what: &str, old: &TypeRef, new: &TypeRef) -> Option<String> {
    (old.text != new.text && !(old.text.contains('\n') || new.text.contains('\n')))
        .then(|| format!("Change {what} from '{}' to '{}'", old.text, new.text))
}

fn same_type(a: &Declaration, b: &Declaration) -> Option<()> {
    (a.ty.as_ref().map(|t| &t.text) == b.ty.as_ref().map(|t| &t.text)).then_some(())
}

fn visibility(v: Visibility) -> Option<&'static str> {
    match v {
        Visibility::Public => Some("public"),
        Visibility::Protected => Some("protected"),
        Visibility::Internal => Some("package-private"),
        Visibility::Private => Some("private"),
        Visibility::Unknown => None,
    }
}

/// Modifiers that are written as this one word, and whose absence is not another word. `let` is
/// what replaces `const` in TypeScript, so that pair is left to the description that shows both.
fn modifier(m: Modifier, rust: bool) -> Option<&'static str> {
    Some(match m {
        Modifier::Const if rust => "const",
        Modifier::Mutable => "mut",
        Modifier::Unsafe => "unsafe",
        Modifier::Abstract => "abstract",
        Modifier::Async => "async",
        Modifier::Final => "final",
        Modifier::Native => "native",
        Modifier::Override => "override",
        Modifier::Readonly => "readonly",
        Modifier::Sealed => "sealed",
        Modifier::Static => "static",
        Modifier::Synchronized => "synchronized",
        Modifier::Transient => "transient",
        Modifier::Volatile => "volatile",
        _ => return None,
    })
}

/// `Change 0 to 1 in class 'Store'` with the field that holds the value.
///
/// Only when the place that is there names the owner, or none is: a place inside the value,
/// such as a function in it, says more.
fn value_place(description: &str, edit: &Edit<'_>, label: &str) -> Option<String> {
    let named = edit.new.1;
    if !matches!(named.item.kind, Kind::Field | Kind::Variable | Kind::Parameter)
        || named.item.function.is_some()
        || !description.starts_with("Change ")
        // The name and the type are not the value.
        || [&edit.old, &edit.new].into_iter().any(|(side, n, changed)| {
            let end = [n.item.name_position, n.item.ty.as_ref().map(|t| t.position)].into_iter().flatten()
                .filter_map(|at| side.range(at)).map(|at| at.end).max();
            end.is_none_or(|end| changed.start < end)
        })
    {
        return None;
    }
    let place = named.of.as_ref().or(named.owner.as_ref()).map(|owner| format!(" in {owner}"));
    let body = match place {
        // Some earlier passes name no place at all. The value must then end the description.
        Some(place) => description.strip_suffix(place.as_str()).unwrap_or(description),
        None => description,
    };
    let quoted = [format!("'{label}'"), format!("\"{label}\""), label.to_owned()];
    quoted.iter().any(|q| body.ends_with(&format!(" to {q}"))).then(|| format!("{body} in {}", named.display()))
}

/// Reword the changes that a declaration explains. See the module documentation.
pub(crate) fn reword(changes: &mut [Value], old: (&Value, &str), new: (&Value, &str), language: &str) {
    if !matches!(language, "python" | "java" | "typescript" | "tsx" | "rust")
        || !changes.iter().any(|c| c["old_node"].is_object() && c["new_node"].is_object())
    {
        return;
    }
    let read = |(tree, source): (&Value, &str)| {
        let tree = SemanticNode::deserialize(tree).ok()?;
        // In a file with a syntax error a declaration can be cut short.
        declarations(&tree, source, language).ok().filter(|d| d.syntax_errors.is_empty())
    };
    let (Some(old_items), Some(new_items)) = (read(old), read(new)) else { return };
    let (old, new) = (Side::new(old.1, language), Side::new(new.1, language));
    let (old_named, new_named) = (old.named(&old_items.items), new.named(&new_items.items));
    let mut found: Vec<(usize, String)> = Vec::new();
    for (i, change) in changes.iter().enumerate() {
        if change["change_type"].as_str().is_none_or(|t| t.contains("RENAME") || t.contains("MOVE")) {
            continue;
        }
        let Some(description) = change["description"].as_str() else { continue };
        let span = |side: &Side<'_>, key: &str| {
            let node = SemanticNode::deserialize(&change[key]).ok()?;
            span_at(&node, side.source, &side.lines).map(|(start, end)| start..end)
        };
        let (Some(a), Some(b)) = (span(&old, "old_node"), span(&new, "new_node")) else { continue };
        let Some((a, b)) = difference((old.source, a), (new.source, b)) else { continue };
        let (Some(from), Some(to)) = (innermost(&old_named, &a), innermost(&new_named, &b)) else { continue };
        if from.item.kind != to.item.kind || from.path != to.path || from.of != to.of
            || !is_only(&old_named, from) || !is_only(&new_named, to)
        {
            continue;
        }
        let edit = Edit { old: (&old, from, a), new: (&new, to, b) };
        let text = edit.type_change().or_else(|| edit.supertype_change()).or_else(|| edit.modifier_change())
            .or_else(|| value_place(description, &edit, change["new_node"]["label"].as_str().unwrap_or("")));
        if let Some(text) = text {
            found.push((i, text));
        }
    }
    // Two edits in one type would read the same. Each keeps the words that tell them apart.
    let mut times: HashMap<String, usize> = HashMap::new();
    for (_, text) in &found {
        *times.entry(text.clone()).or_default() += 1;
    }
    for (i, text) in found {
        if times[&text] == 1 {
            changes[i]["description"] = json!(text);
        }
    }
}

#[cfg(all(test, feature = "tier-c-wasm"))]
#[path = "declaration_words_source_tests.rs"]
mod declaration_words_source_tests;
