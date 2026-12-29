//! The order of the attributes of one element, in JSX, Vue, Svelte and Astro.
//!
//! Two attributes that cannot affect each other may stand in any order. The rest may not, and a
//! change of their order is reported:
//!
//! * A spread, or a binding whose name is not known, can set any other attribute. Svelte: "Order
//!   matters - if `things.a` exists it will take precedence". Vue 3: "the order of how the
//!   bindings are declared determines how they are merged".
//! * Two attributes of one name: which of them counts depends on the order.
//! * Directives with code of their own (`use:`, `bind:`, `v-model`, custom Vue directives) run in
//!   the order in which they are written, and some of them add an event listener.
//! * The value of a form control is limited by its `type`, `min`, `max` and `step`.
//! * JSX, Svelte and Astro evaluate the values from left to right, so a call, or anything else
//!   that can have an effect, must stay where it is among the values that it can change.
//!
//! Reading a variable or a property is taken to have no effect.
use crate::layout_spelling::{same_text_key, Fingerprints};
use crate::{ChangeDraft, MatchPair, SemanticNode};
use std::collections::{HashMap, HashSet};

/// Elements with more attributes than this are compared in the order in which they are written.
const MAX_ATTRIBUTES: usize = 200;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// Can set or run anything.
    Any,
    Plain,
    Listener,
    /// Runs code of its own when the element is created.
    Directive,
    /// A Vue directive: it runs before the attributes and the listeners are applied.
    HookDirective,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Value {
    /// The same whenever it is evaluated, or evaluated later.
    Constant,
    Reads,
    HasEffect,
}

#[derive(Clone, Debug)]
pub(crate) struct Attribute {
    /// As it is written, for a description.
    name: String,
    /// The attribute that it sets, however the framework spells it.
    key: String,
    kind: Kind,
    value: Value,
    is_static: bool,
}

/// The attributes among the children of *node*, by position in the list of children.
fn attribute_children(node: &SemanticNode) -> Vec<usize> {
    let is_attribute = |child: &SemanticNode| match child.node_type.as_str() {
        "attribute" | "jsx_attribute" => true,
        // `{...props}`
        "spread_element" | "jsx_expression" | "jsx_spread_attribute" => {
            matches!(node.node_type.as_str(), "jsx_opening_element" | "jsx_self_closing_element")
        }
        _ => false,
    };
    // An `attribute` of another grammar, such as a Rust or XML one, is not this one.
    let owner = node.node_type.starts_with("jsx_") || matches!(node.node_type.as_str(), "element" | "script_block" | "style_block" | "template_block" | "custom_block");
    if !owner {
        return Vec::new();
    }
    (0..node.children.len()).filter(|at| is_attribute(&node.children[*at])).collect()
}

/// Whether the source of *node* outside its children is that of an opening tag.
pub(crate) fn owns_attributes(node: &SemanticNode, language: &str) -> bool {
    applies(language) && matches!(node.node_type.as_str(), "element" | "jsx_opening_element" | "jsx_self_closing_element") && !attribute_children(node).is_empty()
}

pub(crate) fn applies(language: &str) -> bool {
    matches!(language, "javascript" | "typescript" | "tsx" | "vue" | "svelte" | "astro" | "mdx")
}

/// Whether an element of *tree* has two attributes, so that they have an order.
pub(crate) fn has_ordered(tree: &SemanticNode, language: &str) -> bool {
    fn any(node: &SemanticNode) -> bool {
        attribute_children(node).len() > 1 || node.children.iter().any(any)
    }
    applies(language) && any(tree)
}

/// How the names of the attributes of an element are compared.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Names {
    /// Two spellings can set one attribute of the page.
    Page,
    /// As `Page`, with the directives of Vue.
    Vue,
    Exact,
}

/// Reads one attribute from its source text.
fn read(raw: &str, names: Names) -> Attribute {
    let vue = names == Names::Vue;
    let raw = raw.trim();
    let any = |name: &str| Attribute {
        name: name.to_owned(), key: String::new(), kind: Kind::Any, value: Value::HasEffect, is_static: false,
    };
    if let Some(inner) = raw.strip_prefix('{') {
        let inner = inner.strip_suffix('}').unwrap_or(inner).trim();
        // `{name}` is `name={name}`.
        let short = !inner.is_empty() && inner.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '$'));
        if !short {
            return any(raw);
        }
        let (key, kind) = key_and_kind(inner, names).unwrap_or((String::new(), Kind::Any));
        return Attribute { name: inner.to_owned(), key, kind, value: Value::Reads, is_static: false };
    }
    let (name, text) = match raw.split_once('=') {
        Some((name, text)) => (name.trim(), Some(text.trim())),
        None => (raw, None),
    };
    if name.is_empty() || name.contains(|c: char| c.is_whitespace() || matches!(c, '{' | '}' | '"' | '\'' | '`' | '/' | '<')) {
        return any(raw);
    }
    let Some((key, kind)) = key_and_kind(name, names) else { return any(name) };
    // Vue takes the text between the quotes of a directive as code. A listener runs later.
    let vue_code = vue && name.starts_with([':', '@', '#', '.', 'v']) && (!name.starts_with('v') || name.starts_with("v-"));
    let (value, is_static) = match text {
        None => (if vue_code || key.contains(':') { Value::Reads } else { Value::Constant }, !vue_code),
        Some(_) if vue && kind == Kind::Listener => (Value::Constant, false),
        Some(text) if vue_code => (code(unquoted(text)), false),
        Some(_) if vue => (Value::Constant, true),
        Some(text) if text.starts_with(['"', '\'']) && !text.contains('{') => (Value::Constant, true),
        Some(text) => match text.strip_prefix('{').and_then(|text| text.strip_suffix('}')) {
            Some(inner) => (code(inner.trim()), false),
            // `class="a {b}"` in Svelte, or a template literal in Astro.
            None if text.contains(['{', '`']) => (code_with_text(text), false),
            None => (Value::Constant, true),
        },
    };
    Attribute { name: name.to_owned(), key, kind, value, is_static }
}

fn unquoted(text: &str) -> &str {
    ['"', '\''].iter().find_map(|q| text.strip_prefix(*q)?.strip_suffix(*q)).unwrap_or(text)
}

/// `None` for a name that is known only when the program runs.
fn key_and_kind(name: &str, names: Names) -> Option<(String, Kind)> {
    let vue = names == Names::Vue;
    // One attribute may be written in several ways: `:fooBar` and `foo-bar`, `className` and `class`.
    // The props of a component in JSX are the properties of an object.
    let plain = |name: &str| if names == Names::Exact { name.to_owned() } else { match name.to_lowercase().replace('-', "").as_str() {
        "classname" | "class:list" => "class".to_owned(),
        "htmlfor" => "for".to_owned(),
        other => other.to_owned(),
    } };
    let named = |name: &str| {
        let key = plain(name);
        let kind = if key.starts_with("on") && key.len() > 2 { Kind::Listener } else { Kind::Plain };
        (key, kind)
    };
    if vue {
        // `.prevent` and `.camel` are modifiers of the name before them.
        let base = if name.starts_with([':', '@', '#', '.']) || name.starts_with("v-") {
            name[1..].find('.').map_or(name, |dot| &name[..dot + 1])
        } else {
            name
        };
        if base.contains('[') {
            return None;
        }
        if let Some(event) = base.strip_prefix('@').or_else(|| base.strip_prefix("v-on:")) {
            return Some((plain(&format!("on{event}")).replace(':', ""), Kind::Listener));
        }
        if let Some(bound) = base.strip_prefix("v-bind:").or_else(|| base.strip_prefix([':', '.'])) {
            return Some(named(bound));
        }
        if matches!(base, "v-bind" | "v-on") {
            return None;
        }
        if let Some(model) = base.strip_prefix("v-model") {
            // On a component it is a prop and its `update:` listener.
            let key = model.strip_prefix(':').map(plain).unwrap_or_else(|| "modelvalue".to_owned());
            return Some((key, Kind::Directive));
        }
        if base.starts_with('#') {
            return Some(("v-slot".to_owned(), Kind::Plain));
        }
        if let Some(directive) = base.strip_prefix("v-") {
            let head = directive.split(':').next().unwrap_or(directive);
            let compiled = ["if", "else", "else-if", "for", "slot", "text", "html", "once", "memo", "pre", "cloak"];
            let kind = if compiled.contains(&head) { Kind::Plain } else { Kind::HookDirective };
            return Some((format!("v-{directive}"), kind));
        }
        return Some(named(base));
    }
    if let Some((prefix, rest)) = name.split_once(':') {
        let event = rest.split('|').next().unwrap_or(rest);
        match prefix {
            "on" => return Some((plain(&format!("on{event}")), Kind::Listener)),
            "bind" | "use" | "transition" | "in" | "out" | "animate" => {
                let key = if prefix == "bind" { plain(event) } else { format!("{prefix}:{rest}") };
                return Some((key, Kind::Directive));
            }
            _ => {}
        }
    }
    Some(named(name))
}

/// As `code`, where the text may hold quotes that do not begin a string.
fn code_with_text(text: &str) -> Value {
    if has_effect(text) { Value::HasEffect } else { Value::Reads }
}

/// What evaluating an expression can do. A form that is not surely harmless has an effect.
fn code(text: &str) -> Value {
    let text = text.trim();
    let whole_string = ['"', '\''].iter().any(|q| {
        text.len() > 1 && text.starts_with(*q) && text.ends_with(*q) && !text[1..text.len() - 1].contains([*q, '\\'])
    });
    if whole_string || matches!(text, "true" | "false" | "null") || text.parse::<f64>().is_ok() || is_function(text) {
        return Value::Constant;
    }
    // Markup, a regular expression and a template can hold a quote that begins no string.
    if text.contains(['<', '/', '`', '\\']) {
        return code_with_text(text);
    }
    let mut outside = String::new();
    let mut quote = None;
    for c in text.chars() {
        match quote {
            Some(open) if c == open => { quote = None; outside.push('0'); }
            Some(_) => {}
            None if matches!(c, '"' | '\'') => quote = Some(c),
            None => outside.push(c),
        }
    }
    code_with_text(if quote.is_some() { text } else { &outside })
}

/// `(a, b) => ...`: the body runs later.
fn is_function(text: &str) -> bool {
    let text = text.strip_prefix("async").map(str::trim_start).unwrap_or(text);
    let rest = if let Some(rest) = text.strip_prefix('(') {
        match rest.split_once(')') {
            Some((parameters, rest)) if !parameters.contains('(') => rest,
            _ => return false,
        }
    } else {
        text.trim_start_matches(|c: char| c.is_alphanumeric() || matches!(c, '_' | '$'))
    };
    rest.len() < text.len() && rest.trim_start().starts_with("=>")
}

fn has_effect(text: &str) -> bool {
    let bytes = text.as_bytes();
    let words = text.split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$')));
    if words.into_iter().any(|word| matches!(word, "new" | "await" | "yield" | "delete" | "function" | "import")) {
        return true;
    }
    (0..bytes.len()).any(|at| {
        let before = text[..].get(..at).and_then(|head| head.trim_end().chars().last());
        let next = bytes.get(at + 1);
        match bytes[at] {
            // A call, or a tagged template.
            b'(' | b'`' => before.is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '$' | ')' | ']' | '>' | '.' | '}' | '!' | '`')),
            b'+' | b'-' => next == Some(&bytes[at]),
            b'=' => !matches!(next, Some(b'=' | b'>')) && !(at > 0 && matches!(bytes[at - 1], b'=' | b'!' | b'<' | b'>')),
            _ => false,
        }
    })
}

/// Whether the two mean the same in either order.
fn independent(a: &Attribute, b: &Attribute) -> bool {
    if a.kind == Kind::Any || b.kind == Kind::Any || a.key == b.key {
        return false;
    }
    let runs = |x: &Attribute| matches!(x.kind, Kind::Directive | Kind::HookDirective);
    if runs(a) && runs(b) {
        return false;
    }
    let one_is = |kind| a.kind == kind || b.kind == kind;
    if one_is(Kind::Directive) && one_is(Kind::Listener) {
        return false;
    }
    let of_value = |x: &Attribute| matches!(x.key.as_str(), "value" | "checked" | "group" | "modelvalue");
    let of_limit = |x: &Attribute| matches!(x.key.as_str(), "type" | "min" | "max" | "step" | "multiple" | "value" | "checked");
    if ((of_value(a) && of_limit(b)) || (of_limit(a) && of_value(b))) && !(a.is_static && b.is_static) {
        return false;
    }
    !matches!(
        (a.value, b.value),
        (Value::HasEffect, Value::HasEffect | Value::Reads) | (Value::Reads, Value::HasEffect)
    )
}

fn attributes_of(node: &SemanticNode, at: &[usize], source: &str, lines: &[usize], language: &str) -> Vec<Attribute> {
    let text = |child: &SemanticNode| {
        crate::opaque_payload::span_at(child, source, lines).and_then(|(start, end)| source.get(start..end)).unwrap_or("")
    };
    let component = node.label.starts_with(char::is_uppercase) || node.label.contains('.');
    let names = match language {
        "vue" => Names::Vue,
        "javascript" | "typescript" | "tsx" | "mdx" if component => Names::Exact,
        _ => Names::Page,
    };
    at.iter().map(|at| read(text(&node.children[*at]), names)).collect()
}

/// One order for all the orders that mean the same: the children of *node*, by position. At each
/// step the smallest key goes first of those that no earlier attribute holds back.
pub(crate) fn canonical_order(node: &SemanticNode, keys: &[&str], source: &str, lines: &[usize], language: &str) -> Vec<usize> {
    let mut order: Vec<usize> = (0..node.children.len()).collect();
    if !applies(language) {
        return order;
    }
    order_values_in_tags(node, keys, source, lines, &mut order);
    let places = attribute_children(node);
    if places.len() < 2 || places.len() > MAX_ATTRIBUTES {
        return order;
    }
    let attributes = attributes_of(node, &places, source, lines, language);
    let mut left: Vec<usize> = (0..places.len()).collect();
    for place in &places {
        let free = (0..left.len()).filter(|at| left[..*at].iter().all(|before| independent(&attributes[*before], &attributes[left[*at]])));
        let first = free.min_by_key(|at| (keys[places[left[*at]]], *at)).unwrap_or(0);
        order[*place] = places[left.remove(first)];
    }
    order
}

/// Some parsers list the expression in `b={c}` twice: in the attribute, and beside the element.
/// The attributes tell the order, so those of one tag are put in the order of their keys.
fn order_values_in_tags(node: &SemanticNode, keys: &[&str], source: &str, lines: &[usize], order: &mut [usize]) {
    let span = |child: &SemanticNode| crate::opaque_payload::span_at(child, source, lines);
    let children = node.children.iter().enumerate();
    let tags: Vec<_> = children.clone().filter(|(_, child)| child.node_type == "element" && !child.children.is_empty())
        .filter_map(|(_, child)| span(child)).collect();
    if tags.is_empty() {
        return;
    }
    let mut values: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    for (at, child) in children.filter(|(_, child)| child.node_type == "interpolation") {
        let Some((start, end)) = span(child) else { continue };
        // The tags are in the order of the source, and none is inside another.
        let next = tags.partition_point(|tag| tag.0 <= start);
        if let Some(tag) = next.checked_sub(1).map(|at| tags[at]).filter(|tag| end <= tag.1) {
            values.entry(tag).or_default().push(at);
        }
    }
    for places in values.into_values() {
        let mut sorted = places.clone();
        sorted.sort_by_key(|at| keys[*at]);
        for (place, at) in places.into_iter().zip(sorted) {
            order[place] = at;
        }
    }
}

/// Adds a change for each element whose attributes changed places in a way that can matter.
pub(crate) fn report_reorders<'a>(
    changes: &mut Vec<ChangeDraft<'a>>,
    old: &'a SemanticNode,
    new: &'a SemanticNode,
    sources: (&str, &str, &str),
    matching: &[MatchPair<'_>],
) {
    let (old_source, new_source, language) = sources;
    if old.structural_hash == new.structural_hash || !(has_ordered(old, language) && has_ordered(new, language)) {
        return;
    }
    let (old_lines, new_lines) = (crate::rust_line_offsets(old_source), crate::rust_line_offsets(new_source));
    let old_keys = Fingerprints::of(old, old_source, language);
    let new_keys = Fingerprints::of(new, new_source, language);
    for (o, n) in element_pairs(old, new, matching, &old_keys, &new_keys) {
        if o.structural_hash == n.structural_hash {
            continue;
        }
        let (op, np) = (attribute_children(o), attribute_children(n));
        if op.len() < 2 || np.len() < 2 || op.len().max(np.len()) > MAX_ATTRIBUTES {
            continue;
        }
        let oa = attributes_of(o, &op, old_source, &old_lines, language);
        let na = attributes_of(n, &np, new_source, &new_lines, language);
        let key = |keys: &Fingerprints, node: &SemanticNode| keys.get(node).to_owned();
        // The same attribute first, and then an edited one by its name.
        let mut partner: Vec<Option<usize>> = vec![None; op.len()];
        let mut taken = HashSet::new();
        for by_name in [false, true] {
            for a in 0..op.len() {
                if partner[a].is_some() {
                    continue;
                }
                let same = |b: usize| if by_name {
                    oa[a].name == na[b].name || (oa[a].kind == Kind::Any && na[b].kind == Kind::Any)
                } else {
                    key(&old_keys, &o.children[op[a]]) == key(&new_keys, &n.children[np[b]])
                };
                let hit = (0..np.len()).find(|b| !taken.contains(b) && same(*b));
                if let Some(b) = hit {
                    taken.insert(b);
                    partner[a] = Some(b);
                }
            }
        }
        let mut moved = std::collections::BTreeSet::new();
        for a in 0..op.len() {
            for b in a + 1..op.len() {
                let (Some(x), Some(y)) = (partner[a], partner[b]) else { continue };
                if x > y && !(independent(&oa[a], &oa[b]) && independent(&na[x], &na[y])) {
                    moved.extend([a, b]);
                }
            }
        }
        let Some(first) = moved.first().copied() else { continue };
        let ids: HashSet<&str> = moved.iter().map(|a| o.children[op[*a]].id.as_str()).collect();
        changes.retain(|change| {
            !(matches!(change.change_type, "REORDER" | "MOVE") && change.old_node.is_some_and(|node| ids.contains(node.id.as_str())))
        });
        let mut after: Vec<usize> = moved.iter().filter_map(|a| partner[*a]).collect();
        after.sort_unstable();
        let list = |names: Vec<&Attribute>| {
            let shown: Vec<String> = names.iter().take(4).map(|a| format!("'{}'", short(&a.name))).collect();
            format!("{}{}", shown.join(", "), if names.len() > 4 { ", …" } else { "" })
        };
        let to = partner[first].unwrap_or(0);
        changes.push(ChangeDraft {
            change_type: "MODIFICATION",
            old_node: Some(&o.children[op[first]]),
            new_node: Some(&n.children[np[to]]),
            old_index: Some(first),
            new_index: Some(to),
            confidence: 1.0,
            description: format!(
                "Reorder attributes {} -> {}; their order can change the result",
                list(moved.iter().map(|a| &oa[*a]).collect()),
                list(after.iter().map(|b| &na[*b]).collect()),
            ),
            refactoring_kind: None,
            text_diff: None,
        });
    }
}

fn short(name: &str) -> String {
    let name = same_text_key(name);
    if name.chars().count() <= 40 { name } else { format!("{}…", name.chars().take(39).collect::<String>()) }
}

/// The elements of both trees that are the same element: those that the matcher paired, and then
/// those that have the same attributes, when there is only one such element on each side.
fn element_pairs<'a>(
    old: &'a SemanticNode,
    new: &'a SemanticNode,
    matching: &[MatchPair<'_>],
    old_keys: &Fingerprints,
    new_keys: &Fingerprints,
) -> Vec<(&'a SemanticNode, &'a SemanticNode)> {
    let owners = |tree: &'a SemanticNode| {
        let all = std::iter::once(tree).chain(tree.descendants());
        all.filter(|node| attribute_children(node).len() > 1).collect::<Vec<_>>()
    };
    let (old, new) = (owners(old), owners(new));
    let by_id: HashMap<&str, &'a SemanticNode> = new.iter().map(|node| (node.id.as_str(), *node)).collect();
    let partner: HashMap<&str, &str> = matching.iter().map(|pair| (pair.old_node.id.as_str(), pair.new_node.id.as_str())).collect();
    let mut taken = HashSet::new();
    let mut pairs = Vec::new();
    let mut rest = Vec::new();
    for o in old {
        match partner.get(o.id.as_str()).and_then(|id| by_id.get(id)) {
            Some(n) => {
                taken.insert(n.id.as_str());
                pairs.push((o, *n));
            }
            None => rest.push(o),
        }
    }
    let signature = |node: &SemanticNode, keys: &Fingerprints| {
        let mut all: Vec<&str> = attribute_children(node).iter().map(|at| keys.get(&node.children[*at])).collect();
        all.sort_unstable();
        format!("{}\u{1f}{}\u{1f}{}", node.node_type, node.label, all.join("\u{1f}"))
    };
    let mut same: HashMap<String, (Vec<&SemanticNode>, Vec<&SemanticNode>)> = HashMap::new();
    for o in rest {
        same.entry(signature(o, old_keys)).or_default().0.push(o);
    }
    for n in new.iter().filter(|node| !taken.contains(node.id.as_str())) {
        same.entry(signature(n, new_keys)).or_default().1.push(n);
    }
    for (o, n) in same.into_values() {
        if let ([o], [n]) = (o.as_slice(), n.as_slice()) {
            pairs.push((o, n));
        }
    }
    pairs.sort_by(|a, b| (a.0.position.start_line, a.0.position.start_col, &a.0.id).cmp(&(b.0.position.start_line, b.0.position.start_col, &b.0.id)));
    pairs
}

#[cfg(test)]
mod tests {
    use super::{independent, read, Names};

    #[test]
    fn what_can_change_places() {
        for (vue, a, b, expected) in [
            (false, "a='1'", "b={c}", true),
            (false, "a={x.y}", "b={c + 1}", true),
            (false, "a={x.y}", "b={f(c)}", false),
            (false, "a={`${f(x)}`}", "b={c}", false),
            (false, "a={<i b=\"don't\" c={f()} />}", "b={c}", false),
            (false, "a={(x) => f(x)}", "b={f(c)}", true),
            (false, "a={(() => f())()}", "b={c}", false),
            (false, "a={x == 1}", "b={c}", true),
            (false, "a={x++}", "b={c}", false),
            (false, "a={\"f()\"}", "b={g()}", true),
            (false, "className=\"a\"", "class=\"b\"", false),
            (false, "onClick={f}", "on:click={g}", false),
            (false, "type=\"range\"", "value={v}", false),
            (false, "type=\"range\"", "value=\"1\"", true),
            (false, "style:color={a}", "style=\"b\"", true),
            (true, ":foo-bar=\"a\"", "fooBar=\"b\"", false),
            (true, ":a.camel=\"b\"", ":a=\"c\"", false),
            (true, "@click=\"f()\"", ":a=\"g()\"", true),
            (true, "v-if=\"f()\"", ":a=\"b\"", false),
            (true, "title=\"f()\"", ":a=\"g()\"", true),
            (true, "étiquette=\"x\"", ":é.ü=\"y\"", true),
            (true, "@[e]=\"f\"", "id=\"a\"", false),
            // Text that is not an attribute proves nothing.
            (false, "", "b", false),
            (false, "é {", "b", false),
        ] {
            let names = if vue { Names::Vue } else { Names::Page };
            let (x, y) = (read(a, names), read(b, names));
            assert_eq!(independent(&x, &y), expected, "{a} | {b}: {x:?} {y:?}");
            assert_eq!(independent(&y, &x), expected, "{b} | {a}");
        }
        for (a, b, expected) in [("fooBar='a'", "foobar='b'", true), ("a='1'", "a='2'", false), ("{...p}", "a='1'", false)] {
            assert_eq!(independent(&read(a, Names::Exact), &read(b, Names::Exact)), expected, "{a} | {b}");
        }
    }
}
