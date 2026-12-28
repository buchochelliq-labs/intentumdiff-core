//! JavaScript and TypeScript for the impact graph: the same facts as the Python reader, taken with
//! their own rules for scopes, `this`, exports and modules.

use super::*;

const SUFFIXES: [&str; 8] = [".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"];
/// What an import may leave out, in the order TypeScript tries them.
const ENDINGS: [&str; 9] = [".ts", ".tsx", ".d.ts", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"];
const LISTS: [&str; 8] = ["Array", "ReadonlyArray", "Set", "ReadonlySet", "Iterable", "IterableIterator", "Iterator", "Generator"];
const MAPS: [&str; 4] = ["Map", "ReadonlyMap", "WeakMap", "Record"];
/// Types that are their argument, as far as methods go.
const SAME: [&str; 4] = ["Readonly", "Partial", "Required", "NonNullable"];
/// Methods that call the function they are given with each item of the list.
const EACH_ITEM: [&str; 9] = ["forEach", "map", "filter", "find", "findIndex", "findLast", "some", "every", "flatMap"];
/// The key for `module.exports = ...`, which is the whole module.
pub(super) const WHOLE: &str = "=";
pub(super) const DEFAULT: &str = "default";

pub(super) fn is_script(path: &str) -> bool {
    SUFFIXES.iter().any(|suffix| path.ends_with(suffix))
}

/// Files that say where an import leads.
pub(super) fn is_config(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name == "package.json" || (name.starts_with("tsconfig") || name.starts_with("jsconfig")) && name.ends_with(".json")
}

/// What other files write for a file's default export: its name, or its directory for an index.
pub(super) fn stem(path: &str) -> &str {
    let (directory, name) = path.rsplit_once('/').unwrap_or(("", path));
    let name = ENDINGS.iter().find_map(|ending| name.strip_suffix(ending)).unwrap_or(name);
    if name == "index" && !directory.is_empty() { directory.rsplit('/').next().unwrap_or(directory) } else { name }
}

/// Where an exported name comes from.
#[derive(Clone)]
pub(super) enum Export {
    Local(String),
    From(Import),
}

pub(super) fn read(path: &str, source: &str) -> Result<Facts, &'static str> {
    let typescript = [".ts", ".mts", ".cts"].iter().any(|suffix| path.ends_with(suffix));
    // `<T>x` is a cast in one and an element in the other. The second also reads plain JavaScript.
    let grammar = if typescript { tree_sitter_typescript::LANGUAGE_TYPESCRIPT } else { tree_sitter_typescript::LANGUAGE_TSX };
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&grammar.into()).map_err(|_| "parser_error")?;
    let tree = parser.parse(source, None).ok_or("parser_error")?;
    let mut reader = Script { source: source.as_bytes(), facts: Facts::default(), called: None, given: None };
    reader.facts.syntax_error = tree.root_node().has_error();
    reader.facts.owners.push(Owner { name: String::new(), kind: "module", line: 0 });
    reader.scope(ScopeKind::Module, 0);
    let top = At { scope: 0, owner: 0, depth: 0 };
    reader.children(tree.root_node(), top)?;
    Ok(reader.facts)
}

struct Script<'a> {
    source: &'a [u8],
    facts: Facts,
    /// The function part of the call being read.
    called: Option<usize>,
    /// A function passed to `list.map` and the like, and what it is called with.
    given: Option<(usize, Origin)>,
}

type Done = Result<(), &'static str>;

fn is_function(node: Node) -> bool {
    matches!(node.kind(), "arrow_function" | "function_expression" | "generator_function")
}

/// `memo(() => ...)`.
fn wraps_function(node: Node) -> bool {
    node.kind() == "call_expression" && node.child_by_field_name("arguments").is_some_and(|n| named(n).into_iter().any(is_function))
}

fn has(node: Node, token: &str) -> bool {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).any(|child| child.kind() == token);
    found
}

fn named(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).filter(|child| child.kind() != "comment").collect()
}

/// The expression without the parentheses and types around it.
fn bare(mut node: Node) -> Node {
    while matches!(node.kind(), "parenthesized_expression" | "as_expression" | "satisfies_expression" | "non_null_expression") {
        let Some(inner) = named(node).first().copied() else { break };
        node = inner;
    }
    node
}

impl Script<'_> {
    fn text(&self, node: Node) -> String {
        node.utf8_text(self.source).unwrap_or_default().to_owned()
    }

    /// A string without its quotes.
    fn string(&self, node: Node) -> Option<String> {
        (node.kind() == "string").then(|| self.text(node).trim_matches(['"', '\'']).to_owned())
    }

    /// The name of a member or parameter: `total`, `"total"` or `#total`. A computed one has none.
    fn key(&self, node: Node) -> Option<String> {
        match node.kind() {
            "property_identifier" | "private_property_identifier" | "identifier" | "type_identifier"
            | "shorthand_property_identifier" | "shorthand_property_identifier_pattern" => Some(self.text(node)),
            _ => self.string(node),
        }
    }

    fn scope(&mut self, kind: ScopeKind, parent: usize) -> usize {
        self.facts.scopes.push(Scope { kind, parent, names: HashMap::new(), globals: HashSet::new(), class: None });
        self.facts.scopes.len() - 1
    }

    fn bind(&mut self, scope: usize, name: &str) -> &mut Binding {
        let binding = self.facts.scopes[scope].names.entry(name.to_owned()).or_default();
        binding.local = true;
        binding
    }

    /// The scope `var` declares in.
    fn function_scope(&self, mut scope: usize) -> usize {
        while self.facts.scopes[scope].kind == ScopeKind::Block { scope = self.facts.scopes[scope].parent; }
        scope
    }

    /// A name for the module that `require("./x")` or `import("./x")` gives.
    fn loaded(&mut self, node: Node) -> Option<String> {
        let function = node.child_by_field_name("function")?;
        let by = if function.kind() == "import" { "" } else { REQUIRE };
        if !by.is_empty() && self.text(function) != "require" { return None; }
        let module = self.string(*named(node.child_by_field_name("arguments")?).first()?)?;
        let name = format!("{by}\0{module}");
        let binding = self.facts.scopes[0].names.entry(name.clone()).or_default();
        if binding.imports.is_empty() {
            binding.imports.push(Import { level: 0, module: vec![module], name: None });
        }
        Some(name)
    }

    /// The path to the value of an expression, when names, members and calls are all there is.
    fn origin(&mut self, node: Node, depth: usize) -> Option<Vec<String>> {
        if depth >= MAX_DEPTH { return None; }
        match node.kind() {
            "identifier" | "this" => Some(vec![self.text(node)]),
            "super" => Some(vec!["super".to_owned(), CALL.to_owned()]),
            "parenthesized_expression" | "non_null_expression" | "satisfies_expression" => {
                self.origin(*named(node).first()?, depth + 1)
            }
            "as_expression" => match named(node)[..] {
                [value, promised] => self.annotation(promised, 0).or_else(|| self.origin(value, depth + 1)),
                [value] => self.origin(value, depth + 1),
                _ => None,
            },
            "member_expression" => {
                let name = self.key(node.child_by_field_name("property")?)?;
                let mut path = self.origin(node.child_by_field_name("object")?, depth + 1)?;
                path.push(name);
                Some(path)
            }
            "subscript_expression" => {
                let index = node.child_by_field_name("index").and_then(|n| self.string(n));
                let mut path = self.origin(node.child_by_field_name("object")?, depth + 1)?;
                path.push(index.unwrap_or_else(|| AT.to_owned()));
                Some(path)
            }
            "call_expression" | "new_expression" => {
                if let Some(module) = self.loaded(node) { return Some(vec![module]); }
                let function = node.child_by_field_name("function").or_else(|| node.child_by_field_name("constructor"))?;
                let mut path = self.origin(function, depth + 1)?;
                path.push(CALL.to_owned());
                Some(path)
            }
            "await_expression" => {
                let mut path = self.origin(*named(node).first()?, depth + 1)?;
                path.push(AWAIT.to_owned());
                Some(path)
            }
            _ => None,
        }
    }

    /// Everything an assigned expression may be, or `None` when part of it has no path.
    fn alternatives(&mut self, node: Node, depth: usize) -> Option<Vec<Vec<String>>> {
        if depth >= MAX_DEPTH { return None; }
        let (one, other) = match node.kind() {
            "null" | "undefined" => return Some(Vec::new()),
            "parenthesized_expression" => return self.alternatives(*named(node).first()?, depth + 1),
            "binary_expression" if ["||", "??"].contains(&node.child_by_field_name("operator")?.kind()) => ("left", "right"),
            "ternary_expression" => ("consequence", "alternative"),
            _ => return Some(vec![self.origin(node, depth)?]),
        };
        let mut all = self.alternatives(node.child_by_field_name(one)?, depth + 1)?;
        all.extend(self.alternatives(node.child_by_field_name(other)?, depth + 1)?);
        Some(all)
    }

    /// The value a type promises: `C`, `ns.C`, `C | null`, `C[]`, `Map<K, C>` or `Promise<C>`.
    fn annotation(&self, node: Node, depth: usize) -> Option<Vec<String>> {
        if depth >= MAX_DEPTH { return None; }
        let inner = |node: Option<&Node>| self.annotation(*node?, depth + 1);
        let parts = named(node);
        let within = |node: Option<&Node>, of: &str| {
            let mut path = inner(node)?;
            // One level is enough for real code, and keeps an entity simple.
            if path.last().is_some_and(|part| part != CALL) { return None; }
            path.push(of.to_owned());
            Some(path)
        };
        match node.kind() {
            "type_annotation" | "readonly_type" | "parenthesized_type" => inner(parts.first()),
            "type_identifier" | "nested_type_identifier" | "identifier" | "member_expression" => {
                Some(self.text(node).split('.').map(|part| part.trim().to_owned()).chain([CALL.to_owned()]).collect())
            }
            "object_type" | "intersection_type" => Some(vec![format!("\0{}", node.start_byte()), CALL.to_owned()]),
            "array_type" => within(parts.first(), LIST),
            "union_type" => {
                let empty = |n: &&Node| !(n.kind() == "literal_type" && matches!(self.text(**n).as_str(), "null" | "undefined"));
                let mut some = parts.iter().filter(empty);
                let one = some.next();
                if some.next().is_some() { None } else { inner(one) }
            }
            "generic_type" => {
                let name = self.text(node.child_by_field_name("name")?);
                let arguments = named(node.child_by_field_name("type_arguments")?);
                match name.as_str() {
                    "Promise" => within(arguments.first(), LATER),
                    name if LISTS.contains(&name) => within(arguments.first(), LIST),
                    name if MAPS.contains(&name) => within(arguments.get(1), MAP),
                    name if SAME.contains(&name) => inner(arguments.first()),
                    name => Some(name.split('.').chain([CALL]).map(str::to_owned).collect()),
                }
            }
            _ => None,
        }
    }

    fn promised(&self, node: Node, field: &str, scope: usize) -> Option<Origin> {
        Some(Origin { scope, path: self.annotation(node.child_by_field_name(field)?, 0)? })
    }

    fn children(&mut self, node: Node, at: At) -> Done {
        named(node).into_iter().try_for_each(|child| self.walk(child, at))
    }

    fn fields(&mut self, node: Node, fields: &[&str], at: At) -> Done {
        fields.iter().filter_map(|field| node.child_by_field_name(field)).try_for_each(|child| self.walk(child, at))
    }

    fn used(&mut self, node: Node, path: Vec<String>, at: At) {
        let (line, called) = (node.start_position().row, self.called == Some(node.id()));
        self.facts.uses.push(Use { scope: at.scope, owner: at.owner, line, path, called });
    }

    /// A new owner for uses. Code inside something without a name belongs to what is around it.
    fn own(&mut self, node: Node, name: &str, kind: &'static str, at: At) -> usize {
        let outer = &self.facts.owners[at.owner];
        let member = matches!(outer.kind, "class" | "interface" | "object");
        let kind = if kind == "function" && member { "method" } else { kind };
        let name = if at.owner == 0 { name.to_owned() } else { format!("{}.{name}", outer.name) };
        self.facts.owners.push(Owner { name, kind, line: node.start_position().row });
        self.facts.owners.len() - 1
    }

    fn walk(&mut self, node: Node, at: At) -> Done {
        if at.depth >= MAX_DEPTH { return Err("nesting_limit"); }
        let at = At { depth: at.depth + 1, ..at };
        match node.kind() {
            "comment" | "jsx_closing_element" => {}
            "import_statement" => self.import(node, at),
            "export_statement" => self.export(node, at)?,
            "function_declaration" | "generator_function_declaration" | "function_signature" => {
                let Some(name) = node.child_by_field_name("name").map(|n| self.text(n)) else { return Ok(()) };
                self.define(&name, node, at)?;
            }
            "class_declaration" | "abstract_class_declaration" | "interface_declaration" => {
                let Some(name) = node.child_by_field_name("name").map(|n| self.text(n)) else { return Ok(()) };
                self.class(Some(&name), node, at)?;
            }
            "class" => self.class(None, node, at)?,
            _ if is_function(node) || node.kind() == "method_definition" => self.function(node, None, at)?,
            "lexical_declaration" | "variable_declaration" => {
                let scope = if node.kind() == "variable_declaration" { self.function_scope(at.scope) } else { at.scope };
                for one in named(node).into_iter().filter(|n| n.kind() == "variable_declarator") {
                    self.declarator(one, scope, at)?;
                }
            }
            "type_alias_declaration" | "enum_declaration" => {
                let inside = self.generic(node, at)?;
                self.fields(node, &["value", "body"], inside)?;
                // `type Row = Cart | null` is another name for the class.
                let class = node.child_by_field_name("value").and_then(|n| self.annotation(n, 0))
                    .filter(|path| path.iter().position(|part| part == CALL) == Some(path.len() - 1))
                    .map(|mut path| { path.pop(); Origin { scope: inside.scope, path } });
                if let Some(name) = node.child_by_field_name("name").map(|n| self.text(n)) {
                    let binding = self.bind(at.scope, &name);
                    match class {
                        Some(class) => binding.values.push(class),
                        None => binding.opaque = true,
                    }
                }
            }
            "object_type" | "intersection_type" => self.shape(node, at)?,
            "internal_module" | "module" => {
                let Some(name) = node.child_by_field_name("name").filter(|n| n.kind() == "identifier") else { return Ok(()) };
                let name = self.text(name);
                self.object(&name, node, at)?;
            }
            "assignment_expression" | "augmented_assignment_expression" => self.assignment(node, at)?,
            "statement_block" | "switch_body" | "for_statement" => {
                let scope = self.scope(ScopeKind::Block, at.scope);
                self.children(node, At { scope, ..at })?;
            }
            "for_in_statement" => self.looped(node, at)?,
            "catch_clause" => {
                let inside = At { scope: self.scope(ScopeKind::Block, at.scope), ..at };
                if let Some(parameter) = node.child_by_field_name("parameter") {
                    self.pattern(parameter, inside.scope, None, inside)?;
                }
                self.fields(node, &["body"], inside)?;
            }
            "call_expression" => self.call(node, at)?,
            "new_expression" => {
                self.called = node.child_by_field_name("constructor").map(|n| n.id());
                self.children(node, at)?;
            }
            "member_expression" => self.member(node, at)?,
            "jsx_opening_element" | "jsx_self_closing_element" => {
                for child in named(node) {
                    // `<div>` is an element of the page; `<Cart>` is a name in scope.
                    if child.kind() == "identifier" && self.text(child).starts_with(|c: char| c.is_lowercase()) { continue; }
                    self.walk(child, at)?;
                }
            }
            // Parameters of a type have no body to be used in.
            "required_parameter" | "optional_parameter" => self.fields(node, &["type", "value"], at)?,
            "index_signature" => self.fields(node, &["index_type", "type"], at)?,
            "identifier" | "type_identifier" | "shorthand_property_identifier" => {
                let path = vec![self.text(node)];
                self.used(node, path, at);
            }
            "nested_type_identifier" => {
                let path = self.text(node).split('.').map(|part| part.trim().to_owned()).collect();
                self.used(node, path, at);
            }
            _ => self.children(node, at)?,
        }
        Ok(())
    }

    /// `a.b.c` is one use with a path, at the line of the last name.
    fn member(&mut self, node: Node, at: At) -> Done {
        let (mut path, mut base, mut line) = (Vec::new(), node, None);
        while base.kind() == "member_expression" {
            let (Some(object), Some(property)) = (base.child_by_field_name("object"), base.child_by_field_name("property")) else { break };
            line.get_or_insert(property.start_position().row);
            path.push(self.text(property));
            base = object;
        }
        path.reverse();
        let called = self.called == Some(node.id());
        let mut names = self.origin(base, 0).unwrap_or_else(|| vec![String::new()]);
        names.append(&mut path);
        if !matches!(base.kind(), "identifier" | "this" | "super") { self.walk(base, at)?; }
        let line = line.unwrap_or(node.start_position().row);
        self.facts.uses.push(Use { scope: at.scope, owner: at.owner, line, path: names, called });
        Ok(())
    }

    fn call(&mut self, node: Node, at: At) -> Done {
        let Some(function) = node.child_by_field_name("function") else { return self.children(node, at) };
        if self.loaded(node).is_some() { return Ok(()); }
        self.called = Some(function.id());
        if function.kind() == "super" {
            // The constructor of the class this one extends.
            let mut scope = at.scope;
            while scope != 0 && self.facts.scopes[scope].class.is_none() { scope = self.facts.scopes[scope].parent; }
            let class = self.facts.scopes[scope].class.as_ref().and_then(|name| self.facts.classes.get(name));
            if let Some(Origin { scope, path }) = class.and_then(|class| class.bases.first()).cloned() {
                self.used(function, path, At { scope, ..at });
            }
        }
        let first = node.child_by_field_name("arguments").and_then(|n| named(n).first().copied()).filter(|n| is_function(*n));
        if let Some(first) = first.filter(|_| function.kind() == "member_expression") {
            let each = function.child_by_field_name("property").is_some_and(|n| EACH_ITEM.contains(&self.text(n).as_str()));
            let list = function.child_by_field_name("object").filter(|_| each).and_then(|n| self.origin(n, 0));
            if let Some(mut path) = list {
                path.push(EACH.to_owned());
                self.given = Some((first.id(), Origin { scope: at.scope, path }));
            }
        }
        // A type argument is not called.
        self.children(node, at)
    }

    /// What a declaration, parameter, loop or assignment names. `from` is the path to the value.
    fn pattern(&mut self, node: Node, scope: usize, from: Option<Origin>, at: At) -> Done {
        if at.depth >= MAX_DEPTH { return Err("nesting_limit"); }
        let at = At { depth: at.depth + 1, ..at };
        let part = |name: String| from.clone().map(|Origin { scope, mut path }| { path.push(name); Origin { scope, path } });
        match node.kind() {
            "identifier" | "shorthand_property_identifier_pattern" => {
                let name = self.text(node);
                let binding = self.bind(scope, &name);
                match from {
                    Some(from) => binding.values.push(from),
                    None => binding.opaque = true,
                }
            }
            "object_pattern" => {
                for child in named(node) {
                    let (key, value, default) = match child.kind() {
                        "shorthand_property_identifier_pattern" => (Some(child), Some(child), None),
                        "pair_pattern" => (child.child_by_field_name("key"), child.child_by_field_name("value"), None),
                        "object_assignment_pattern" => {
                            let left = child.child_by_field_name("left");
                            (left, left, child.child_by_field_name("right"))
                        }
                        _ => (None, Some(child), None),
                    };
                    let taken = key.and_then(|key| self.key(key)).and_then(&part);
                    if let (Some(key), Some(taken)) = (key, &taken) {
                        self.used(key, taken.path.clone(), At { scope: taken.scope, ..at });
                    }
                    if let Some(default) = default { self.walk(default, at)?; }
                    if let Some(value) = value {
                        // With a default it may be something else.
                        self.pattern(value, scope, taken.filter(|_| default.is_none()), at)?;
                    }
                }
            }
            "array_pattern" => {
                for child in named(node) { self.pattern(child, scope, part(AT.to_owned()), at)?; }
            }
            "rest_pattern" => {
                for child in named(node) { self.pattern(child, scope, None, at)?; }
            }
            "assignment_pattern" => {
                self.fields(node, &["right"], at)?;
                if let Some(left) = node.child_by_field_name("left") { self.pattern(left, scope, None, at)?; }
            }
            _ => self.walk(node, at)?,
        }
        Ok(())
    }

    fn declarator(&mut self, node: Node, scope: usize, at: At) -> Done {
        let Some(target) = node.child_by_field_name("name") else { return Ok(()) };
        let value = node.child_by_field_name("value");
        self.fields(node, &["type"], at)?;
        if target.kind() != "identifier" {
            let from = self.promised(node, "type", at.scope)
                .or_else(|| Some(Origin { scope: at.scope, path: self.origin(value?, 0)? }));
            self.pattern(target, scope, from, at)?;
            return value.map_or(Ok(()), |value| self.walk(value, at));
        }
        let name = self.text(target);
        if let Some(value) = value.map(bare) {
            if self.declared_value(&name, value, At { scope, ..at })? { return Ok(()); }
        }
        let declared = self.promised(node, "type", at.scope);
        self.assign(scope, &name, declared, value, at);
        value.map_or(Ok(()), |value| self.walk(value, at))
    }

    /// Reads a function, class or object that is given a name by what it is assigned to.
    fn declared_value(&mut self, name: &str, value: Node, at: At) -> Result<bool, &'static str> {
        if is_function(value) {
            self.define(name, value, at)?;
        } else if value.kind() == "class" {
            self.class(Some(name), value, at)?;
        } else if value.kind() == "object" && at.scope == 0 && named(value).iter().any(|member| {
            member.kind() == "method_definition" || member.child_by_field_name("value").is_some_and(|v| is_function(bare(v)))
        }) {
            self.object(name, value, at)?;
        } else if at.scope == 0 && wraps_function(value) {
            // `memo(() => ...)`: its code belongs to the name, but it is called as the wrapper says.
            let owner = self.own(value, name, "function", at);
            self.bind(at.scope, name).opaque = true;
            self.walk(value, At { owner, ..at })?;
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    fn assign(&mut self, scope: usize, name: &str, declared: Option<Origin>, value: Option<Node>, at: At) {
        let values = value.map_or(Some(Vec::new()), |value| self.alternatives(value, 0));
        let binding = self.bind(scope, name);
        Self::hold(binding, declared, values, at.scope);
    }

    fn hold(binding: &mut Binding, declared: Option<Origin>, values: Option<Vec<Vec<String>>>, scope: usize) {
        if declared.is_some() { binding.declared = declared; }
        match values {
            Some(values) => binding.values.extend(values.into_iter().map(|path| Origin { scope, path })),
            None => binding.opaque = true,
        }
    }

    fn assignment(&mut self, node: Node, at: At) -> Done {
        let (Some(left), Some(right)) = (node.child_by_field_name("left"), node.child_by_field_name("right")) else { return Ok(()) };
        let operator = node.child_by_field_name("operator").map_or("=", |n| n.kind());
        if operator == "=" && self.common_js(left, right, at)? { return Ok(()); }
        match left.kind() {
            "identifier" => {
                let name = self.text(left);
                let mut scope = at.scope;
                while scope != 0 && !self.facts.scopes[scope].names.contains_key(&name) { scope = self.facts.scopes[scope].parent; }
                if self.facts.scopes[scope].names.contains_key(&name) {
                    let kept = ["=", "||=", "??="].contains(&operator).then_some(right);
                    self.assign(scope, &name, None, kept, at);
                    if kept.is_none() { self.bind(scope, &name).opaque = true; }
                }
                if operator != "=" { self.walk(left, at)?; }
            }
            "object_pattern" | "array_pattern" => {
                let from = self.origin(right, 0).map(|path| Origin { scope: at.scope, path });
                self.pattern(left, at.scope, from, at)?;
            }
            "member_expression" => {
                if left.child_by_field_name("object").is_some_and(|n| n.kind() == "this") {
                    let name = left.child_by_field_name("property").and_then(|n| self.key(n)).unwrap_or_default();
                    let mut scope = at.scope;
                    while scope != 0 && !self.facts.scopes[scope].names.contains_key("this") { scope = self.facts.scopes[scope].parent; }
                    let receiver = self.facts.scopes[scope].names.get("this").and_then(|b| b.receiver.clone());
                    let values = self.alternatives(right, 0);
                    if let Some(class) = receiver.and_then(|(class, _)| self.facts.classes.get_mut(&class)) {
                        Self::hold(class.attributes.entry(name).or_default(), None, values, at.scope);
                    }
                }
                self.walk(left, at)?;
            }
            _ => self.walk(left, at)?,
        }
        self.walk(right, at)
    }

    /// `module.exports = ...` and `exports.name = ...`.
    fn common_js(&mut self, left: Node, right: Node, at: At) -> Result<bool, &'static str> {
        if at.scope != 0 || left.kind() != "member_expression" { return Ok(false); }
        let text = self.text(left);
        let Some(name) = text.strip_prefix("module.exports").or_else(|| text.strip_prefix("exports")) else { return Ok(false) };
        self.facts.common_js = true;
        let right = bare(right);
        if let Some(name) = name.strip_prefix('.').filter(|name| !name.contains('.')) {
            return self.exported_value(name, name, right, at);
        }
        if !name.is_empty() { return Ok(false); }
        if right.kind() != "object" {
            return self.exported_value(WHOLE, DEFAULT, right, at);
        }
        for member in named(right) {
            let value = member.child_by_field_name("value").map(bare);
            let key = member.child_by_field_name("key").or_else(|| member.child_by_field_name("name")).unwrap_or(member);
            let key = self.key(key);
            let read = match (key, member.kind(), value) {
                (Some(key), "shorthand_property_identifier", _) => self.exported_value(&key, &key, member, at)?,
                (Some(key), "pair", Some(value)) => self.exported_value(&key, &key, value, at)?,
                (Some(key), "method_definition", _) => self.exported_value(&key, &key, member, at)?,
                (_, "spread_element", _) => {
                    let module = named(member).first().filter(|n| n.kind() == "call_expression").and_then(|n| self.loaded(*n));
                    let import = module.and_then(|name| self.facts.scopes[0].names[&name].imports.first().cloned());
                    self.facts.stars.extend(import.clone());
                    import.is_some()
                }
                _ => false,
            };
            if !read { self.children(member, at)?; }
        }
        Ok(true)
    }

    /// Exports `value` as `name`. A function without a name of its own gets `own`.
    fn exported_value(&mut self, name: &str, own: &str, value: Node, at: At) -> Result<bool, &'static str> {
        let export = match value.kind() {
            "identifier" | "shorthand_property_identifier" => {
                let local = self.text(value);
                self.facts.exported.push((local.clone(), value.start_position().row));
                Export::Local(local)
            }
            "call_expression" => match self.loaded(value) {
                Some(module) => Export::From(self.facts.scopes[0].names[&module].imports[0].clone()),
                None => return Ok(false),
            },
            _ => {
                let local = value.child_by_field_name("name").filter(|_| value.kind() != "method_definition")
                    .map_or(own.to_owned(), |n| self.text(n));
                if self.facts.scopes[0].names.contains_key(&local) { return Ok(false); }
                if value.kind() == "method_definition" {
                    self.define(&local, value, at)?;
                } else if !self.declared_value(&local, value, at)? {
                    return Ok(false);
                }
                Export::Local(local)
            }
        };
        self.facts.exports.entry(name.to_owned()).or_default().push(export);
        Ok(true)
    }

    fn looped(&mut self, node: Node, at: At) -> Done {
        let inside = At { scope: self.scope(ScopeKind::Block, at.scope), ..at };
        let from = node.child_by_field_name("right").filter(|_| has(node, "of") && !has(node, "await"))
            .and_then(|n| self.origin(n, 0)).map(|mut path| { path.push(EACH.to_owned()); Origin { scope: at.scope, path } });
        if let Some(left) = node.child_by_field_name("left") {
            let scope = match node.child_by_field_name("kind").map(|n| n.kind()) {
                Some("var") => self.function_scope(at.scope),
                _ => inside.scope,
            };
            self.pattern(left, scope, from, inside)?;
        }
        self.fields(node, &["right"], at)?;
        self.fields(node, &["body"], inside)
    }

    /// Type parameters are names of their own inside what declares them.
    fn generic(&mut self, node: Node, at: At) -> Result<At, &'static str> {
        let Some(parameters) = node.child_by_field_name("type_parameters") else { return Ok(at) };
        let inside = At { scope: self.scope(ScopeKind::Block, at.scope), ..at };
        for parameter in named(parameters) {
            if let Some(name) = parameter.child_by_field_name("name").map(|n| self.text(n)) {
                self.bind(inside.scope, &name).opaque = true;
            }
            self.fields(parameter, &["constraint", "value"], inside)?;
        }
        Ok(inside)
    }

    /// A function with a name, however it got it.
    fn define(&mut self, name: &str, node: Node, at: At) -> Done {
        // A function inside what a field starts with is not a method of the class.
        let member = matches!(self.facts.owners[at.owner].kind, "class" | "interface" | "object");
        if member && self.facts.scopes[self.function_scope(at.scope)].kind == ScopeKind::Function {
            self.bind(at.scope, name).opaque = true;
            return self.function(node, None, at);
        }
        let owner = self.own(node, name, "function", at);
        self.bind(at.scope, name);
        self.declare(name, owner, node, at.scope);
        self.function(node, None, At { owner, ..at })
    }

    /// Records how a function is called and what it returns.
    fn declare(&mut self, name: &str, owner: usize, node: Node, scope: usize) {
        let qualified = self.facts.owners[owner].name.clone();
        self.facts.scopes[scope].names.entry(name.to_owned()).or_default().defined.push(qualified.clone());
        let setter = has(node, "set");
        if has(node, "get") { self.facts.properties.insert(qualified.clone()); }
        if !setter {
            let returned = self.promised(node, "return_type", scope);
            self.facts.returns.entry(qualified.clone()).or_default().extend(returned);
        }
        // Inside a block of the module's own code, nothing else can name it.
        let hidden = scope != 0 && self.facts.scopes[scope].kind == ScopeKind::Block && !self.facts.classes.contains_key(
            qualified.rsplit_once('.').map_or("", |(outer, _)| outer));
        if setter || hidden { return; }
        let overload = matches!(node.kind(), "function_signature" | "method_signature" | "abstract_method_signature");
        // Callers see the overloads, not the implementation after them.
        if !overload && self.facts.overloaded.contains(&qualified) { return; }
        if overload { self.facts.overloaded.insert(qualified.clone()); }
        let signature = self.signature(node);
        self.facts.signatures.entry(qualified.clone()).or_default().push(signature);
        if let Some(body) = node.child_by_field_name("body") {
            let mut tokens = Vec::new();
            self.tokens(node.child_by_field_name("parameters"), name, &mut tokens);
            self.tokens(Some(body), name, &mut tokens);
            self.facts.bodies.insert(qualified, tokens.join(" "));
        }
    }

    /// The code without comments and layout, and with the function's own name left out.
    fn tokens(&self, node: Option<Node>, own: &str, tokens: &mut Vec<String>) {
        let Some(node) = node else { return };
        let mut open = vec![node];
        while let Some(node) = open.pop() {
            if node.kind() == "comment" { continue; }
            if node.child_count() == 0 {
                let text = self.text(node);
                tokens.push(if text == own { "\0".to_owned() } else { text });
                continue;
            }
            let mut cursor = node.walk();
            let children: Vec<Node> = node.children(&mut cursor).collect();
            open.extend(children.into_iter().rev());
        }
    }

    /// What a caller has to match: the number of parameters, which can be left out, their defaults,
    /// the names taken from an object, and `async`. Parameter names and types are left out.
    fn signature(&self, node: Node) -> String {
        let mut signature = String::from(if has(node, "async") { "async" } else { "" });
        if node.child_by_field_name("parameter").is_some() { signature.push_str("()"); }
        for parameter in node.child_by_field_name("parameters").map(named).unwrap_or_default() {
            let Some(pattern) = parameter.child_by_field_name("pattern") else { continue };
            signature.push('(');
            match pattern.kind() {
                "this" => { signature.pop(); continue; }
                "rest_pattern" => signature.push_str("..."),
                "object_pattern" => {
                    let mut keys: Vec<String> = named(pattern).into_iter().filter_map(|part| {
                        let key = part.child_by_field_name("key").or_else(|| part.child_by_field_name("left")).unwrap_or(part);
                        let default = part.child_by_field_name("right").map(|n| format!("={}", self.text(n))).unwrap_or_default();
                        Some(self.key(key)? + &default)
                    }).collect();
                    keys.sort(); // An object has no order.
                    signature.push_str(&keys.join(","));
                }
                _ => {}
            }
            if parameter.kind() == "optional_parameter" { signature.push('?'); }
            if let Some(default) = parameter.child_by_field_name("value") {
                signature.push('=');
                signature.push_str(&self.text(default));
            }
            signature.push(')');
        }
        signature
    }

    /// The inside of a function. `this` is the class it belongs to, and whether it is static.
    fn function(&mut self, node: Node, this: Option<(String, bool)>, at: At) -> Done {
        let given = self.given.take_if(|(id, _)| *id == node.id()).map(|(_, origin)| origin);
        let inside = At { scope: self.scope(ScopeKind::Function, at.scope), ..at };
        if node.kind() != "arrow_function" {
            let binding = self.bind(inside.scope, "this");
            binding.opaque = this.is_none();
            binding.receiver = this.clone();
        }
        if node.kind() == "function_expression" {
            if let Some(name) = node.child_by_field_name("name").map(|n| self.text(n)) {
                self.bind(inside.scope, &name).opaque = true;
            }
        }
        let inside = At { scope: self.generic(node, inside)?.scope, ..inside };
        if let Some(parameter) = node.child_by_field_name("parameter") {
            self.pattern(parameter, inside.scope, given.clone(), inside)?;
        }
        for (index, parameter) in node.child_by_field_name("parameters").map(named).unwrap_or_default().into_iter().enumerate() {
            let Some(pattern) = parameter.child_by_field_name("pattern").filter(|n| n.kind() != "this") else { continue };
            self.fields(parameter, &["type", "value"], inside)?;
            let declared = self.promised(parameter, "type", inside.scope);
            let from = declared.clone().or_else(|| given.clone().filter(|_| index == 0));
            // `...rows: Cart[]` is the list its type says.
            let rest = pattern.kind() == "rest_pattern";
            let name = if rest { named(pattern).first().copied().unwrap_or(pattern) } else { pattern };
            self.pattern(name, inside.scope, from, inside)?;
            // `constructor(private cart: Cart)` declares a field as well.
            let field = named(parameter).iter().any(|n| matches!(n.kind(), "accessibility_modifier" | "override_modifier"))
                || has(parameter, "readonly");
            if let Some((class, _)) = this.as_ref().filter(|_| field) {
                let name = self.text(name);
                if let Some(class) = self.facts.classes.get_mut(class) {
                    class.attributes.entry(name).or_default().declared = declared;
                }
            }
        }
        self.fields(node, &["return_type", "body"], inside)
    }

    fn class(&mut self, name: Option<&str>, node: Node, at: At) -> Done {
        let kind = if node.kind() == "interface_declaration" { "interface" } else { "class" };
        let owner = name.map_or(at.owner, |name| self.own(node, name, kind, at));
        let qualified = self.facts.owners[owner].name.clone();
        let bound = |facts: &Facts| facts.scopes[at.scope].names.get(name.unwrap_or("")).is_some_and(|b| b.defined.contains(&qualified));
        // Declarations of one name in one scope add up. In another scope it is another class.
        let merged = self.facts.classes.get(&qualified).filter(|_| bound(&self.facts)).map(|class| class.scope);
        let own = name.is_some() && (merged.is_some() || !self.facts.classes.contains_key(&qualified));
        let class = if own { qualified } else { format!("\0{}", node.start_byte()) };
        if let Some(name) = name { self.bind(at.scope, name).defined.push(class.clone()); }
        let outside = self.generic(node, At { owner, ..at })?;
        let mut bases = Vec::new();
        for clause in named(node).into_iter().flat_map(|n| if n.kind() == "class_heritage" { named(n) } else { vec![n] }) {
            match clause.kind() {
                "extends_clause" | "extends_type_clause" => {
                    let mut cursor = clause.walk();
                    let field = if clause.kind() == "extends_clause" { "value" } else { "type" };
                    for base in clause.children_by_field_name(field, &mut cursor).collect::<Vec<_>>() {
                        let base = if base.kind() == "generic_type" { base.child_by_field_name("name").unwrap_or(base) } else { base };
                        let path = match base.kind() {
                            "type_identifier" | "nested_type_identifier" => Some(self.text(base).split('.').map(str::to_owned).collect()),
                            _ => self.origin(base, 0),
                        };
                        bases.extend(path.map(|path| Origin { scope: outside.scope, path }));
                    }
                    self.children(clause, outside)?;
                }
                "implements_clause" | "decorator" => self.children(clause, outside)?,
                _ => {}
            }
        }
        let scope = merged.unwrap_or_else(|| self.scope(ScopeKind::Class, outside.scope));
        self.facts.scopes[scope].class = Some(class.clone());
        self.facts.classes.entry(class.clone()).or_insert_with(|| Class { scope, bases: Vec::new(), attributes: HashMap::new() })
            .bases.extend(bases);
        let Some(body) = node.child_by_field_name("body") else { return Ok(()) };
        for member in named(body) {
            self.class_part(member, own, &class, At { scope, owner, ..outside })?;
        }
        Ok(())
    }

    /// `{ cart: Cart }` and `Props & { cart: Cart }` are classes without a name of their own.
    fn shape(&mut self, node: Node, at: At) -> Done {
        let class = format!("\0{}", node.start_byte());
        // One that starts where the other does is a part of it.
        if self.facts.classes.contains_key(&class) { return self.children(node, at); }
        self.bind(at.scope, &class).defined.push(class.clone());
        let scope = self.scope(ScopeKind::Class, at.scope);
        self.facts.scopes[scope].class = Some(class.clone());
        self.facts.classes.insert(class.clone(), Class { scope, bases: Vec::new(), attributes: HashMap::new() });
        if node.kind() == "object_type" {
            for member in named(node) { self.class_part(member, false, &class, At { scope, ..at })?; }
            return Ok(());
        }
        for part in named(node) {
            if part.kind() == "object_type" {
                for member in named(part) { self.class_part(member, false, &class, At { scope, ..at })?; }
                continue;
            }
            self.walk(part, at)?;
            let base = self.annotation(part, 0).filter(|path| path.iter().position(|part| part == CALL) == Some(path.len() - 1));
            if let Some(mut path) = base {
                path.pop();
                if let Some(info) = self.facts.classes.get_mut(&class) { info.bases.push(Origin { scope: at.scope, path }); }
            }
        }
        Ok(())
    }

    fn class_part(&mut self, node: Node, visible: bool, class: &str, at: At) -> Done {
        let this = (class.to_owned(), has(node, "static"));
        let name = node.child_by_field_name("name").and_then(|n| self.key(n));
        let value = node.child_by_field_name("value").map(bare);
        match (node.kind(), name) {
            ("method_definition" | "method_signature" | "abstract_method_signature", Some(name)) => {
                let owner = self.member_owner(node, &name, visible, at);
                self.function(node, Some(this), At { owner, ..at })
            }
            ("method_definition", None) => {
                self.fields(node, &["name"], at)?;
                self.function(node, Some(this), at)
            }
            ("public_field_definition" | "property_signature", name) => {
                // What a field starts with is read as if in a method.
                let inside = At { scope: self.scope(ScopeKind::Function, at.scope), ..at };
                self.bind(inside.scope, "this").receiver = Some(this);
                if name.is_none() { self.fields(node, &["name"], at)?; }
                self.fields(node, &["type"], at)?;
                for decorator in named(node).into_iter().filter(|n| n.kind() == "decorator") { self.children(decorator, at)?; }
                if let (Some(name), Some(value)) = (&name, value.filter(|n| is_function(*n))) {
                    let owner = self.member_owner(value, name, visible, at);
                    return self.function(value, None, At { owner, ..inside });
                }
                let mut inside = inside;
                if let Some((name, value)) = name.as_ref().zip(value).filter(|(_, value)| visible && wraps_function(*value)) {
                    inside.owner = self.own(value, name, "function", at);
                }
                if let Some(name) = name {
                    let declared = self.promised(node, "type", at.scope);
                    let values = value.map_or(Some(Vec::new()), |value| self.alternatives(value, 0));
                    Self::hold(self.bind(at.scope, &name), declared, values, inside.scope);
                }
                value.map_or(Ok(()), |value| self.walk(value, inside))
            }
            ("class_static_block", _) => {
                let inside = At { scope: self.scope(ScopeKind::Function, at.scope), ..at };
                self.bind(inside.scope, "this").receiver = Some((class.to_owned(), true));
                self.fields(node, &["body"], inside)
            }
            _ => self.children(node, at),
        }
    }

    fn member_owner(&mut self, node: Node, name: &str, visible: bool, at: At) -> usize {
        self.bind(at.scope, name);
        if !visible { return at.owner; }
        let owner = self.own(node, name, "function", at);
        self.declare(name, owner, node, at.scope);
        owner
    }

    /// `const api = { total() {} }` or `namespace api {}`: a holder of functions, used as `api.total`.
    fn object(&mut self, name: &str, node: Node, at: At) -> Done {
        let owner = self.own(node, name, "object", at);
        let object = self.facts.owners[owner].name.clone();
        self.bind(at.scope, name).defined.push(object.clone());
        let kind = if node.kind() == "object" { ScopeKind::Class } else { ScopeKind::Block };
        let scope = self.scope(kind, at.scope);
        // A namespace may add to a class of the same name.
        self.facts.classes.entry(object.clone()).or_insert_with(|| Class { scope, bases: Vec::new(), attributes: HashMap::new() });
        let inside = At { scope, owner, ..at };
        if kind == ScopeKind::Block {
            return node.child_by_field_name("body").map_or(Ok(()), |body| self.children(body, inside));
        }
        for member in named(node) {
            let value = member.child_by_field_name("value").map(bare);
            let key = member.child_by_field_name("key").or_else(|| member.child_by_field_name("name")).unwrap_or(member);
            let function = if member.kind() == "method_definition" { Some(member) } else { value.filter(|n| is_function(*n)) };
            match (self.key(key), function) {
                (Some(key), Some(function)) => {
                    let owner = self.member_owner(function, &key, true, inside);
                    self.function(function, Some((object.clone(), true)), At { owner, scope: at.scope, ..inside })?;
                }
                (Some(key), None) => {
                    let value = value.unwrap_or(member);
                    let values = if value.id() == member.id() { Some(vec![vec![key.clone()]]) } else { self.alternatives(value, 0) };
                    Self::hold(self.bind(scope, &key), None, values, at.scope);
                    self.walk(value, At { scope: at.scope, ..inside })?;
                }
                _ => self.children(member, At { scope: at.scope, ..inside })?,
            }
        }
        Ok(())
    }

    fn import(&mut self, node: Node, at: At) {
        let mut parts = named(node);
        let Some(source) = node.child_by_field_name("source")
            .or_else(|| parts.iter().find(|n| n.kind() == "import_require_clause")?.child_by_field_name("source"))
            .and_then(|n| self.string(n)) else { return };
        while let Some(part) = parts.pop() {
            let (local, name) = match part.kind() {
                "import_clause" | "named_imports" => { parts.extend(named(part)); continue; }
                "identifier" => (self.text(part), Some(DEFAULT.to_owned())),
                "namespace_import" | "import_require_clause" => {
                    let Some(name) = named(part).into_iter().find(|n| n.kind() == "identifier") else { continue };
                    (self.text(name), None)
                }
                "import_specifier" => {
                    let Some(name) = part.child_by_field_name("name").and_then(|n| self.key(n)) else { continue };
                    (part.child_by_field_name("alias").map_or_else(|| name.clone(), |n| self.text(n)), Some(name))
                }
                _ => continue,
            };
            let import = Import { level: 0, module: vec![source.clone()], name };
            self.facts.imports.push(ImportLine { owner: at.owner, line: part.start_position().row, import: import.clone() });
            self.facts.scopes[at.scope].names.entry(local).or_default().imports.push(import);
        }
    }

    fn export(&mut self, node: Node, at: At) -> Done {
        // Inside a namespace, everything is reached through its name.
        if at.scope != 0 { return self.children(node, at); }
        let source = node.child_by_field_name("source").and_then(|n| self.string(n));
        let from = |name: Option<String>| source.clone().map(|module| Import { level: 0, module: vec![module], name });
        for part in named(node) {
            match part.kind() {
                "export_clause" => for item in named(part) {
                    let Some(name) = item.child_by_field_name("name").and_then(|n| self.key(n)) else { continue };
                    let outside = item.child_by_field_name("alias").and_then(|n| self.key(n)).unwrap_or_else(|| name.clone());
                    let line = item.start_position().row;
                    let export = match from(Some(name.clone())) {
                        Some(import) => {
                            self.facts.imports.push(ImportLine { owner: at.owner, line, import: import.clone() });
                            Export::From(import)
                        }
                        None => {
                            self.facts.exported.push((name.clone(), line));
                            Export::Local(name)
                        }
                    };
                    self.facts.exports.entry(outside).or_default().push(export);
                },
                "namespace_export" => {
                    let name = named(part).first().and_then(|n| self.key(*n));
                    if let (Some(name), Some(import)) = (name, from(None)) {
                        self.facts.exports.entry(name).or_default().push(Export::From(import));
                    }
                }
                "decorator" => self.children(part, at)?,
                _ => {}
            }
        }
        if has(node, "*") { self.facts.stars.extend(from(None)); }
        if let Some(declaration) = node.child_by_field_name("declaration") {
            let mut names = Vec::new();
            match declaration.kind() {
                "lexical_declaration" | "variable_declaration" => for one in named(declaration) {
                    let mut open: Vec<Node> = one.child_by_field_name("name").into_iter().collect();
                    while let Some(node) = open.pop() {
                        match node.kind() {
                            "identifier" | "shorthand_property_identifier_pattern" => names.push(self.text(node)),
                            "object_assignment_pattern" | "assignment_pattern" => open.extend(node.child_by_field_name("left")),
                            "pair_pattern" => open.extend(node.child_by_field_name("value")),
                            _ => open.extend(named(node)),
                        }
                    }
                },
                _ => names.extend(declaration.child_by_field_name("name").map(|n| self.text(n))),
            }
            let default = has(node, "default");
            for name in names {
                let outside = if default { DEFAULT.to_owned() } else { name.clone() };
                self.facts.exports.entry(outside).or_default().push(Export::Local(name));
            }
            return self.walk(declaration, at);
        }
        let whole = has(node, "=");
        let value = node.child_by_field_name("value").or_else(|| named(node).first().copied().filter(|_| whole));
        if let Some(value) = value {
            if !self.exported_value(if whole { WHOLE } else { DEFAULT }, DEFAULT, bare(value), at)? {
                self.walk(value, at)?;
            }
        }
        Ok(())
    }
}

/// Where imports lead, from the paths of the files and the project's own configuration.
#[derive(Default)]
pub(super) struct Modules {
    /// Whether the file has gone, by path.
    files: HashMap<String, bool>,
    /// `paths` and `baseUrl`, by the directory of the configuration that has them.
    aliases: HashMap<String, Vec<(String, String)>>,
    /// The directory of each package in the repository, and the file it names as its entry.
    packages: HashMap<String, (String, Vec<String>)>,
}

/// `a/b` and `../c` give `a/c`; nothing when it leaves the repository.
fn within(directory: &str, relative: &str) -> Option<String> {
    let mut parts: Vec<&str> = directory.split('/').filter(|part| !part.is_empty()).collect();
    for part in relative.split('/') {
        match part {
            "" | "." => {}
            ".." => { parts.pop()?; }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// Configuration files may hold comments and commas that JSON does not allow.
fn relaxed(source: &str) -> Option<Value> {
    if let Ok(value) = serde_json::from_str(source) { return Some(value); }
    let (mut plain, mut rest, mut quoted) = (String::new(), source.chars().peekable(), false);
    while let Some(c) = rest.next() {
        match c {
            '\\' if quoted => { plain.push(c); plain.extend(rest.next()); }
            '"' => { quoted = !quoted; plain.push(c); }
            '/' if !quoted && rest.peek() == Some(&'/') => while rest.next_if(|c| *c != '\n').is_some() {},
            '/' if !quoted && rest.peek() == Some(&'*') => {
                rest.next();
                let mut last = ' ';
                for c in rest.by_ref() {
                    if last == '*' && c == '/' { break; }
                    last = c;
                }
            }
            '}' | ']' if !quoted => {
                let end = plain.trim_end().len();
                if plain[..end].ends_with(',') { plain.truncate(end - 1); }
                plain.push(c);
            }
            c => plain.push(c),
        }
    }
    serde_json::from_str(&plain).ok()
}

impl Modules {
    pub(super) fn new(files: &[SourceFile]) -> Self {
        let mut modules = Modules::default();
        for file in files {
            if is_script(&file.path) {
                modules.files.insert(file.path.clone(), file.source.as_deref() == Some(""));
                continue;
            }
            if !is_config(&file.path) { continue; }
            let Some(config) = file.source.as_deref().and_then(relaxed) else { continue };
            let directory = parent(&file.path).to_owned();
            if file.path.ends_with("package.json") {
                let Some(name) = config["name"].as_str() else { continue };
                let entries = ["source", "types", "module", "main"].iter().filter_map(|key| config[*key].as_str().map(str::to_owned)).collect();
                modules.packages.insert(name.to_owned(), (directory, entries));
                continue;
            }
            let options = &config["compilerOptions"];
            let base = options["baseUrl"].as_str();
            let Some(root) = within(&directory, base.unwrap_or(".")) else { continue };
            let aliases = modules.aliases.entry(directory).or_default();
            for (pattern, places) in options["paths"].as_object().into_iter().flatten() {
                for place in places.as_array().into_iter().flatten().filter_map(Value::as_str) {
                    aliases.extend(within(&root, place).map(|place| (pattern.clone(), place)));
                }
            }
            if base.is_some() { aliases.push(("*".to_owned(), join(&root, "*"))); }
        }
        modules
    }

    /// The file an import from `file` loads, or nothing when it leaves the repository.
    pub(super) fn find(&self, file: &str, module: &str) -> Option<String> {
        if module.starts_with('.') { return self.file(&within(parent(file), module)?); }
        let mut directory = parent(file);
        loop {
            for (pattern, place) in self.aliases.get(directory).into_iter().flatten() {
                let part = match pattern.split_once('*') {
                    Some((before, after)) => module.strip_prefix(before).and_then(|rest| rest.strip_suffix(after)),
                    None => (module == pattern).then_some(""),
                };
                if let Some(found) = part.and_then(|part| self.file(&place.replace('*', part))) { return Some(found); }
            }
            if directory.is_empty() { break; }
            directory = parent(directory);
        }
        let end = module.match_indices('/').nth(usize::from(module.starts_with('@'))).map_or(module.len(), |(at, _)| at);
        let (directory, entries) = self.packages.get(&module[..end])?;
        let inside = module[end..].trim_start_matches('/');
        // What it publishes is usually built, so the source has to be found by convention.
        let places: Vec<String> = if inside.is_empty() {
            entries.iter().map(String::as_str).chain(["src/index", "index", "lib/index"]).filter_map(|entry| within(directory, entry)).collect()
        } else {
            [inside.to_owned(), format!("src/{inside}")].iter().filter_map(|entry| within(directory, entry)).collect()
        };
        places.iter().find_map(|place| self.file(place))
    }

    fn file(&self, path: &str) -> Option<String> {
        let mut places = vec![path.to_owned()];
        // TypeScript is imported by the name of the JavaScript it becomes.
        for (built, sources) in [(".js", &[".ts", ".tsx", ".d.ts"][..]), (".jsx", &[".tsx"]), (".mjs", &[".mts"]), (".cjs", &[".cts"])] {
            if let Some(stem) = path.strip_suffix(built) { places.extend(sources.iter().map(|source| format!("{stem}{source}"))); }
        }
        places.extend(ENDINGS.iter().map(|ending| format!("{path}{ending}")));
        let index = join(path, "index");
        places.extend(ENDINGS.iter().map(|ending| format!("{index}{ending}")));
        let gone = |place: &&String| self.files.get(*place).copied();
        places.iter().find(|place| gone(place) == Some(false)).or_else(|| places.iter().find(|place| gone(place) == Some(true))).cloned()
    }
}
