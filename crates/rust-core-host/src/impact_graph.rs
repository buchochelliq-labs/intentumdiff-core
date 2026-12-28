//! What else needs a look because of a change (#378): the declarations that use a deleted,
//! renamed or re-signed function, including those in files the change did not touch.
//!
//! The host sends the changes and the sources as they are after them; nothing here reads a file.
//! The answer is a directed graph as plain data. This version covers Python, and JavaScript and
//! TypeScript (`script`): top-level functions and classes, and methods. A use becomes an edge only
//! when the language's own scoping, import and inheritance rules tie it to the change. For a method that takes a receiver whose class the source states:
//! `self`, `super()`, a class, an annotation, or a value made by calling a class. A place that merely shares the name is counted, never linked:
//! measured on real packages, none of those belonged to the function
//! (`docs/evidence/2026-12-23-impact-graph/`).

use crate::*;
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::Node;

mod script;
use script::{is_config, is_script, Export, DEFAULT, WHOLE};

const MAX_CHANGES: usize = 1_000;
const MAX_FILES: usize = 50_000;
/// How many steps from the change the graph may go.
const MAX_STEPS: usize = 20;
/// A larger file is reported, not read.
const MAX_SOURCE_BYTES: usize = 4 * 1024 * 1024;
/// Nesting beyond this is generated or hostile input; the file is reported, not followed.
const MAX_DEPTH: usize = 400;
/// Re-exports followed for one name before giving up.
const MAX_HOPS: usize = 32;
/// Reading nested code recurses up to `MAX_DEPTH`, and a host may call from a thread with little
/// stack, where running out ends the process. Far more than an unoptimised build needs.
const STACK_BYTES: usize = 32 * 1024 * 1024;

fn with_own_stack(work: impl FnOnce() -> Result<Value, String> + Send) -> Result<Value, String> {
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new().stack_size(STACK_BYTES).spawn_scoped(scope, work)
            .map_err(|e| format!("could not start the impact graph: {e}"))?;
        thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

#[derive(Deserialize)]
struct Request {
    changes: Vec<Change>,
    files: Vec<SourceFile>,
    /// 1 is the direct users; 2 adds the users of those, and so on.
    #[serde(default = "one")]
    depth: usize,
}

fn one() -> usize { 1 }

#[derive(Deserialize)]
struct Change {
    file: String,
    name: String,
    change: ChangeKind,
    /// Where the function went, when that is known.
    #[serde(default)]
    now: Option<Now>,
    /// The names it could be imported by, where a language lets those differ from its own.
    #[serde(default)]
    exported: Vec<String>,
    #[serde(skip)]
    kind: Option<&'static str>,
}

#[derive(Deserialize, Serialize)]
struct Now {
    file: String,
    name: String,
}

#[derive(Deserialize, Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
enum ChangeKind {
    Deleted,
    Renamed,
    Signature,
    /// Nothing changed: the question is who uses it.
    #[serde(skip_deserializing)]
    None,
}

impl ChangeKind {
    /// Whether the name is no longer where it was.
    fn removes(&self) -> bool { matches!(self, ChangeKind::Deleted | ChangeKind::Renamed) }
}

#[derive(Deserialize)]
struct SourceFile {
    path: String,
    /// Null when the host could not read the file.
    #[serde(default)]
    source: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum ScopeKind {
    Module,
    Class,
    Function,
    Comprehension,
    /// `{ ... }` in JavaScript, where `let` and `const` live.
    Block,
}

/// `from <module> import <name>`, or `import <module>` when there is no name.
#[derive(Clone)]
struct Import {
    /// Leading dots of a relative import.
    level: usize,
    module: Vec<String>,
    name: Option<String>,
}

/// An expression written in a scope, as the path that leads to its value. `CALL` stands for a call,
/// so `Cart(1).add` is `Cart`, `CALL`, `add`. An annotation `x: Cart` is the value `Cart()`, and
/// `x: list[Cart]` is `Cart`, `CALL`, `LIST`, from which a loop takes `EACH`.
#[derive(Clone)]
struct Origin {
    scope: usize,
    path: Vec<String>,
}

const CALL: &str = "()";
/// What a loop takes from the value.
const EACH: &str = "[each]";
/// `value[key]`.
const AT: &str = "[at]";
/// A collection of the value, or a mapping to it.
const LIST: &str = "[list]";
const MAP: &str = "[map]";
/// `await value`, and the promise it waits for.
const AWAIT: &str = "[await]";
const LATER: &str = "[later]";
/// How the name of a module that `require` gives starts.
const REQUIRE: &str = "\0require";
const LISTS: [&str; 17] = ["list", "List", "set", "Set", "frozenset", "FrozenSet", "Sequence", "MutableSequence",
    "Iterable", "Iterator", "Collection", "Generator", "deque", "Deque", "AbstractSet", "MutableSet", "Reversible"];
const MAPS: [&str; 7] = ["dict", "Dict", "Mapping", "MutableMapping", "defaultdict", "DefaultDict", "OrderedDict"];
const CONSTRUCTORS: [&str; 3] = ["__init__", "__new__", "constructor"];

#[derive(Default, Clone)]
struct Binding {
    imports: Vec<Import>,
    local: bool,
    /// Functions and classes declared under the name, by qualified name.
    defined: Vec<String>,
    /// The first parameter of a method: its class, and whether it is the class itself (`cls`).
    receiver: Option<(String, bool)>,
    /// The annotation, which holds whatever is assigned.
    declared: Option<Origin>,
    values: Vec<Origin>,
    /// Something was assigned that `values` cannot express.
    opaque: bool,
}

struct Class {
    scope: usize,
    bases: Vec<Origin>,
    /// What methods assign to `self.name`.
    attributes: HashMap<String, Binding>,
}

struct Scope {
    kind: ScopeKind,
    parent: usize,
    names: HashMap<String, Binding>,
    globals: HashSet<String>,
    /// The qualified name, for a class body.
    class: Option<String>,
}

/// The declaration a use sits in: what a reader would go and look at.
struct Owner {
    name: String,
    kind: &'static str,
    line: usize,
}

/// A name, or a dotted path starting at a name or a call. An unnameable base (`f().x`) is an empty string.
#[derive(Clone)]
struct Use {
    scope: usize,
    owner: usize,
    line: usize,
    path: Vec<String>,
    called: bool,
}

struct ImportLine {
    owner: usize,
    line: usize,
    import: Import,
}

/// What `__all__` says about the names a `*` import brings in.
#[derive(Default, Clone, Copy, PartialEq)]
enum ExportList {
    #[default]
    Absent,
    /// `exported` is the whole list.
    Literal,
    /// Built at run time, at least in part.
    Computed,
}

#[derive(Default)]
struct Facts {
    scopes: Vec<Scope>,
    owners: Vec<Owner>,
    uses: Vec<Use>,
    imports: Vec<ImportLine>,
    stars: Vec<Import>,
    /// Names listed in `__all__`.
    exported: Vec<(String, usize)>,
    all: ExportList,
    /// How each function can be called, by qualified name; one entry per declaration.
    signatures: BTreeMap<String, Vec<String>>,
    classes: BTreeMap<String, Class>,
    /// What a function says it returns, by qualified name.
    returns: HashMap<String, Vec<Origin>>,
    properties: HashSet<String>,
    /// What a JavaScript file exports, by the name others import.
    exports: BTreeMap<String, Vec<Export>>,
    /// Functions declared with overloads, and the code of each function, by qualified name.
    overloaded: HashSet<String>,
    bodies: BTreeMap<String, String>,
    /// Whether it exports with `module.exports` or `exports.name`.
    common_js: bool,
    /// The parser had to skip something, so uses may be missing.
    syntax_error: bool,
}

impl Facts {
    /// Variables and attributes that may be another name for something: each is assigned a path
    /// that does not end in a call. The number is what `Project::held` takes.
    fn renamed(&self) -> Vec<(String, usize, Binding)> {
        let variables = self.scopes.iter().flat_map(|scope| &scope.names).map(|(name, binding)| (name, 0, binding));
        let attributes = self.classes.values().flat_map(|class| &class.attributes).map(|(name, binding)| (name, 1, binding));
        variables.chain(attributes)
            .filter(|(_, _, binding)| binding.values.iter().any(|v| v.path.last().is_some_and(|part| part != CALL)))
            .map(|(name, own, binding)| (name.clone(), own, binding.clone())).collect()
    }
}

struct Reader<'a> {
    source: &'a [u8],
    facts: Facts,
    /// The function part of the call being read.
    called: Option<usize>,
}

#[derive(Clone, Copy)]
struct At {
    scope: usize,
    owner: usize,
    depth: usize,
}

impl<'a> Reader<'a> {
    fn read(source: &'a str) -> Result<Facts, &'static str> {
        let tree = parse_python_tree(source).map_err(|_| "parser_error")?;
        let mut reader = Reader { source: source.as_bytes(), facts: Facts::default(), called: None };
        reader.facts.syntax_error = tree.root_node().has_error();
        reader.facts.owners.push(Owner { name: String::new(), kind: "module", line: 0 });
        reader.scope(ScopeKind::Module, 0);
        reader.children(tree.root_node(), At { scope: 0, owner: 0, depth: 0 })?;
        Ok(reader.facts)
    }

    fn text(&self, node: Node) -> String {
        node.utf8_text(self.source).unwrap_or_default().to_owned()
    }

    fn scope(&mut self, kind: ScopeKind, parent: usize) -> usize {
        self.facts.scopes.push(Scope { kind, parent, names: HashMap::new(), globals: HashSet::new(), class: None });
        self.facts.scopes.len() - 1
    }

    /// The binding for `name` made in `scope`. `global` sends it to the module, and a
    /// comprehension leaks only its walrus targets, which the caller binds one scope up.
    fn bind(&mut self, scope: usize, name: String) -> &mut Binding {
        let scope = if self.facts.scopes[scope].globals.contains(&name) { 0 } else { scope };
        self.facts.scopes[scope].names.entry(name).or_default()
    }

    /// The path to the value of an expression, when names, attributes and calls are all there is.
    fn origin(&self, node: Node, depth: usize) -> Option<Vec<String>> {
        if depth >= MAX_DEPTH { return None; }
        match node.kind() {
            "identifier" => Some(vec![self.text(node)]),
            "parenthesized_expression" => self.origin(node.named_child(0)?, depth + 1),
            "attribute" => {
                let mut path = self.origin(node.child_by_field_name("object")?, depth + 1)?;
                path.push(self.text(node.child_by_field_name("attribute")?));
                Some(path)
            }
            "call" => {
                let mut path = self.origin(node.child_by_field_name("function")?, depth + 1)?;
                path.push(CALL.to_owned());
                Some(path)
            }
            "subscript" => {
                let mut path = self.origin(node.child_by_field_name("value")?, depth + 1)?;
                // Part of a list is a list.
                if node.child_by_field_name("subscript")?.kind() != "slice" { path.push(AT.to_owned()); }
                Some(path)
            }
            _ => None,
        }
    }

    /// Everything an assigned expression may be: both sides of `a or b` and `a if test else b`.
    /// `None` when any of them has no path. The value `None` is left out.
    fn alternatives(&self, node: Node, depth: usize) -> Option<Vec<Vec<String>>> {
        if depth >= MAX_DEPTH { return None; }
        let both = |a: Option<Node>, b: Option<Node>| {
            let mut all = self.alternatives(a?, depth + 1)?;
            all.extend(self.alternatives(b?, depth + 1)?);
            Some(all)
        };
        match node.kind() {
            "none" => Some(Vec::new()),
            "parenthesized_expression" => self.alternatives(node.named_child(0)?, depth + 1),
            "boolean_operator" if node.child_by_field_name("operator")?.kind() == "or" => {
                both(node.child_by_field_name("left"), node.child_by_field_name("right"))
            }
            // Written `value if test else other`.
            "conditional_expression" => both(node.named_child(0), node.named_child(2)),
            _ => Some(vec![self.origin(node, depth)?]),
        }
    }

    /// The value an annotation promises: `C`, `"C"`, `C | None`, `Optional[C]`, `list[C]` or `dict[K, C]`.
    fn annotation(&self, node: Node, depth: usize) -> Option<Vec<String>> {
        if depth >= MAX_DEPTH { return None; }
        let inner = |node: Option<Node>| self.annotation(node?, depth + 1);
        match node.kind() {
            "type" | "type_parameter" => inner(node.named_child(0)),
            "identifier" | "attribute" => {
                let mut path = self.origin(node, 0)?;
                path.push(CALL.to_owned());
                Some(path)
            }
            "string" => {
                let text = self.text(node);
                let name = text.trim_matches(['"', '\'']).trim_end_matches("| None").trim();
                let part = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_alphanumeric() || c == '_');
                name.split('.').all(part).then(|| name.split('.').chain([CALL]).map(str::to_owned).collect())
            }
            "binary_operator" => {
                let (left, right) = (node.child_by_field_name("left")?, node.child_by_field_name("right")?);
                match (left.kind(), right.kind()) {
                    (_, "none") => inner(Some(left)),
                    ("none", _) => inner(Some(right)),
                    _ => None,
                }
            }
            "generic_type" | "subscript" => {
                let of = self.text(node.named_child(0)?);
                let of = last(&of);
                // `X[A, B]` holds its arguments in the node itself or in one of their own.
                let holder = node.named_child(1).filter(|n| n.kind() == "type_parameter").unwrap_or(node);
                let mut cursor = holder.walk();
                let skip = usize::from(holder.id() == node.id());
                let arguments: Vec<Node> = holder.named_children(&mut cursor).skip(skip).collect();
                let (of, argument) = match of {
                    "Optional" => return inner(arguments.first().copied()),
                    "tuple" | "Tuple" if arguments.get(1).is_some_and(|n| self.text(*n) == "...") => (LIST, 0),
                    _ if LISTS.contains(&of) => (LIST, 0),
                    _ if MAPS.contains(&of) => (MAP, 1),
                    _ => return None,
                };
                let mut path = inner(arguments.get(argument).copied())?;
                // One level is enough for real code, and keeps an entity simple.
                if path.last().is_some_and(|part| part != CALL) { return None; }
                path.push(of.to_owned());
                Some(path)
            }
            _ => None,
        }
    }

    /// The value an annotation promises, as an origin.
    fn promised(&self, node: Option<Node>, scope: usize) -> Option<Origin> {
        Some(Origin { scope, path: self.annotation(node?, 0)? })
    }

    /// `name = value` or `self.name = value`, with or without an annotation.
    fn assigned(&mut self, left: Node, node: Node, at: At) {
        let declared = self.promised(node.child_by_field_name("type"), at.scope);
        let right = node.child_by_field_name("right");
        let values = match right {
            Some(right) if node.kind() != "augmented_assignment" => self.alternatives(right, 0),
            _ => Some(Vec::new()),
        };
        let binding = if left.kind() == "identifier" {
            let name = self.text(left);
            let binding = self.bind(at.scope, name);
            binding.local = true;
            binding
        } else {
            let (Some(object), Some(name)) =
                (left.child_by_field_name("object"), left.child_by_field_name("attribute")) else { return };
            if object.kind() != "identifier" { return; }
            let (object, name) = (self.text(object), self.text(name));
            let mut scope = at.scope;
            while scope != 0 && !self.facts.scopes[scope].names.contains_key(&object) {
                scope = self.facts.scopes[scope].parent;
            }
            let receiver = self.facts.scopes[scope].names.get(&object).and_then(|b| b.receiver.clone());
            let Some(class) = receiver.and_then(|(class, _)| self.facts.classes.get_mut(&class)) else { return };
            class.attributes.entry(name).or_default()
        };
        if declared.is_some() { binding.declared = declared; }
        match values {
            Some(values) => binding.values.extend(values.into_iter().map(|path| Origin { scope: at.scope, path })),
            None => binding.opaque = true,
        }
    }

    /// `for left in right`: one name for each value, or a pattern.
    fn looped(&mut self, node: Node, target: At, source: At) -> Result<(), &'static str> {
        let Some(left) = node.child_by_field_name("left") else { return Ok(()) };
        let path = node.child_by_field_name("right").and_then(|n| self.origin(n, 0));
        match path.filter(|_| left.kind() == "identifier" && node.child(0).is_some_and(|n| n.kind() != "async")) {
            Some(mut path) => {
                path.push(EACH.to_owned());
                let name = self.text(left);
                let binding = self.bind(target.scope, name);
                binding.local = true;
                binding.values.push(Origin { scope: source.scope, path });
                Ok(())
            }
            None => self.target(left, target),
        }
    }

    fn children(&mut self, node: Node, at: At) -> Result<(), &'static str> {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.walk(child, at)?;
        }
        Ok(())
    }

    fn field(&mut self, node: Node, field: &str, at: At) -> Result<(), &'static str> {
        node.child_by_field_name(field).map_or(Ok(()), |child| self.walk(child, at))
    }

    fn walk(&mut self, node: Node, at: At) -> Result<(), &'static str> {
        if at.depth >= MAX_DEPTH {
            return Err("nesting_limit");
        }
        let at = At { depth: at.depth + 1, ..at };
        match node.kind() {
            "import_statement" | "import_from_statement" => self.import(node, at),
            "future_import_statement" | "comment" => {}
            "decorated_definition" => {
                // A decorator runs outside the function, but it is the function it affects.
                let Some(definition) = node.child_by_field_name("definition") else { return Ok(()) };
                let owner = self.own(definition, at);
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor).filter(|c| c.kind() == "decorator") {
                    self.children(child, At { owner, ..at })?;
                }
                self.definition(definition, owner, at)?;
            }
            "function_definition" | "class_definition" => {
                let owner = self.own(node, at);
                self.definition(node, owner, at)?;
            }
            "lambda" => {
                let scope = self.scope(ScopeKind::Function, at.scope);
                if let Some(parameters) = node.child_by_field_name("parameters") {
                    self.parameters(parameters, scope, at)?;
                }
                self.field(node, "body", At { scope, ..at })?;
            }
            "list_comprehension" | "set_comprehension" | "dictionary_comprehension" | "generator_expression" => {
                let inside = At { scope: self.scope(ScopeKind::Comprehension, at.scope), ..at };
                let mut cursor = node.walk();
                let mut first = true;
                for child in node.named_children(&mut cursor) {
                    if child.kind() == "for_in_clause" && std::mem::take(&mut first) {
                        // Python reads the first iterable before it enters the comprehension.
                        self.looped(child, inside, at)?;
                        self.field(child, "right", at)?;
                    } else {
                        self.walk(child, inside)?;
                    }
                }
            }
            "assignment" | "augmented_assignment" => {
                if let Some(left) = node.child_by_field_name("left") {
                    if left.kind() == "identifier" && self.text(left) == "__all__" && at.scope == 0 {
                        if let Some(right) = node.child_by_field_name("right") {
                            self.exports(right);
                        }
                    }
                    if matches!(left.kind(), "identifier" | "attribute") {
                        self.assigned(left, node, at);
                    }
                    if left.kind() != "identifier" {
                        self.target(left, at)?;
                    }
                }
                self.field(node, "type", at)?;
                self.field(node, "right", at)?;
            }
            "for_statement" | "for_in_clause" => {
                self.looped(node, at, at)?;
                let mut cursor = node.walk();
                let left = node.child_by_field_name("left").map(|n| n.id());
                for child in node.named_children(&mut cursor).filter(|c| Some(c.id()) != left) {
                    self.walk(child, at)?;
                }
            }
            "named_expression" => {
                if let Some(name) = node.child_by_field_name("name") {
                    let mut scope = at.scope;
                    while self.facts.scopes[scope].kind == ScopeKind::Comprehension {
                        scope = self.facts.scopes[scope].parent;
                    }
                    self.target(name, At { scope, ..at })?;
                }
                self.field(node, "value", at)?;
            }
            "as_pattern_target" => {
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    self.target(child, at)?;
                }
            }
            "global_statement" => {
                let mut cursor = node.walk();
                for name in node.named_children(&mut cursor) {
                    let name = self.text(name);
                    self.facts.scopes[at.scope].globals.insert(name);
                }
            }
            "nonlocal_statement" => {}
            "keyword_argument" => self.field(node, "value", at)?,
            "call" => {
                self.called = node.child_by_field_name("function").map(|n| n.id());
                self.children(node, at)?;
            }
            "attribute" => self.attribute(node, at)?,
            "identifier" => {
                let path = vec![self.text(node)];
                self.used(node, path, at);
            }
            _ => self.children(node, at)?,
        }
        Ok(())
    }

    fn used(&mut self, node: Node, path: Vec<String>, at: At) {
        let line = node.start_position().row;
        let called = self.called == Some(node.id());
        self.facts.uses.push(Use { scope: at.scope, owner: at.owner, line, path, called });
    }

    /// `a.b.c` is one use with a path. The line is that of the last name, which is where a
    /// reader finds it in a chain split over several lines.
    fn attribute(&mut self, node: Node, at: At) -> Result<(), &'static str> {
        let (mut path, mut base) = (Vec::new(), node);
        while base.kind() == "attribute" {
            let Some(name) = base.child_by_field_name("attribute") else { break };
            path.push((self.text(name), name.start_position().row));
            let Some(object) = base.child_by_field_name("object") else { break };
            base = object;
        }
        path.reverse();
        let line = path.last().map_or(node.start_position().row, |(_, line)| *line);
        let mut names: Vec<String> = path.into_iter().map(|(name, _)| name).collect();
        let called = self.called == Some(node.id());
        if base.kind() == "identifier" {
            names.insert(0, self.text(base));
            if names[0] == "__all__" {
                self.facts.all = ExportList::Computed; // `__all__.append(...)`
            }
        } else {
            let mut from = self.origin(base, 0).unwrap_or_else(|| vec![String::new()]);
            from.append(&mut names);
            names = from;
            self.walk(base, at)?;
        }
        self.facts.uses.push(Use { scope: at.scope, owner: at.owner, line, path: names, called });
        Ok(())
    }

    fn own(&mut self, definition: Node, at: At) -> usize {
        let name = definition.child_by_field_name("name").map(|n| self.text(n)).unwrap_or_default();
        let outer = &self.facts.owners[at.owner];
        let kind = match (definition.kind(), outer.kind) {
            ("class_definition", _) => "class",
            (_, "class") => "method",
            _ => "function",
        };
        let name = if at.owner == 0 { name } else { format!("{}.{name}", outer.name) };
        self.facts.owners.push(Owner { name, kind, line: definition.start_position().row });
        self.facts.owners.len() - 1
    }

    fn definition(&mut self, node: Node, owner: usize, at: At) -> Result<(), &'static str> {
        let qualified = self.facts.owners[owner].name.clone();
        if let Some(name) = node.child_by_field_name("name") {
            let name = self.text(name);
            let binding = self.bind(at.scope, name);
            binding.local = true;
            binding.defined.push(qualified.clone());
        }
        let outside = At { owner, ..at };
        let kind = if node.kind() == "class_definition" { ScopeKind::Class } else { ScopeKind::Function };
        let scope = self.scope(kind, at.scope);
        if kind == ScopeKind::Class {
            let mut bases = Vec::new();
            if let Some(list) = node.child_by_field_name("superclasses") {
                let mut cursor = list.walk();
                for base in list.named_children(&mut cursor) {
                    // `Base[int]` is still `Base`.
                    let base = if base.kind() == "subscript" { base.child_by_field_name("value") } else { Some(base) };
                    bases.extend(base.and_then(|n| self.origin(n, 0)).map(|path| Origin { scope: at.scope, path }));
                }
            }
            self.facts.scopes[scope].class = Some(qualified.clone());
            self.facts.classes.insert(qualified.clone(), Class { scope, bases, attributes: HashMap::new() });
        } else {
            let returned = self.promised(node.child_by_field_name("return_type"), at.scope);
            // Calling an `async def` gives something to await, not the value.
            if node.child(0).is_some_and(|n| n.kind() != "async") {
                self.facts.returns.entry(qualified.clone()).or_default().extend(returned);
            }
        }
        if let Some(parameters) = node.child_by_field_name("parameters") {
            self.parameters(parameters, scope, outside)?;
            let signature = self.signature(node, parameters);
            self.facts.signatures.entry(qualified.clone()).or_default().push(signature);
            if let Some(class) = self.facts.scopes[at.scope].class.clone() {
                self.method(node, parameters, scope, class, qualified);
            }
        }
        self.field(node, "return_type", outside)?;
        self.field(node, "superclasses", outside)?;
        self.field(node, "body", At { scope, ..outside })
    }

    fn method(&mut self, node: Node, parameters: Node, scope: usize, class: String, qualified: String) {
        let mut decorators = Vec::new();
        if let Some(outer) = node.parent().filter(|n| n.kind() == "decorated_definition") {
            let mut cursor = outer.walk();
            decorators = outer.named_children(&mut cursor).filter(|n| n.kind() == "decorator").map(|n| self.text(n)).collect();
        }
        let has = |name: &str| decorators.iter().any(|d| d.ends_with(name));
        if has("property") {
            self.facts.properties.insert(qualified.clone());
        }
        let name = qualified.rsplit('.').next().unwrap_or("");
        if has("staticmethod") { return; }
        let mut cursor = parameters.walk();
        let Some(first) = parameters.named_children(&mut cursor).find(|n| n.kind() != "comment") else { return };
        let first = if first.kind() == "typed_parameter" { first.named_child(0).unwrap_or(first) } else { first };
        if first.kind() != "identifier" { return; }
        let itself = has("classmethod") || matches!(name, "__new__" | "__init_subclass__" | "__class_getitem__");
        let first = self.text(first);
        self.bind(scope, first).receiver = Some((class, itself));
    }

    /// What a caller has to match: names, order, defaults and `async`. Type annotations are left
    /// out, since changing one does not change how the function is called.
    fn signature(&self, function: Node, parameters: Node) -> String {
        let mut signature = String::new();
        if function.child(0).is_some_and(|n| n.kind() == "async") {
            signature.push_str("async");
        }
        let mut cursor = parameters.walk();
        for parameter in parameters.named_children(&mut cursor).filter(|n| n.kind() != "comment") {
            let name = parameter.child_by_field_name("name").or_else(|| {
                (parameter.kind() == "typed_parameter").then(|| parameter.named_child(0)).flatten()
            });
            signature.push('(');
            signature.push_str(&self.text(name.unwrap_or(parameter)));
            if let Some(default) = parameter.child_by_field_name("value") {
                signature.push('=');
                signature.push_str(&self.text(default));
            }
            signature.push(')');
        }
        signature
    }

    /// Parameter names belong to the function; their defaults and types are read outside it.
    fn parameters(&mut self, node: Node, scope: usize, outside: At) -> Result<(), &'static str> {
        let inside = At { scope, ..outside };
        let mut cursor = node.walk();
        for parameter in node.named_children(&mut cursor) {
            match parameter.kind() {
                "default_parameter" | "typed_default_parameter" => {
                    if let Some(name) = parameter.child_by_field_name("name") {
                        self.target(name, inside)?;
                    }
                    self.declare(parameter, parameter.child_by_field_name("name"), inside, outside);
                    self.field(parameter, "type", outside)?;
                    self.field(parameter, "value", outside)?;
                }
                "typed_parameter" => {
                    if let Some(name) = parameter.named_child(0) {
                        self.target(name, inside)?;
                    }
                    self.declare(parameter, parameter.named_child(0), inside, outside);
                    self.field(parameter, "type", outside)?;
                }
                _ => self.target(parameter, inside)?,
            }
        }
        Ok(())
    }

    fn declare(&mut self, parameter: Node, name: Option<Node>, inside: At, outside: At) {
        let Some(name) = name.filter(|n| n.kind() == "identifier").map(|n| self.text(n)) else { return };
        let declared = self.promised(parameter.child_by_field_name("type"), outside.scope);
        self.bind(inside.scope, name).declared = declared;
    }

    /// What an assignment, loop, `as` or parameter names. `a.b = x` and `a[i] = x` read `a`.
    fn target(&mut self, node: Node, at: At) -> Result<(), &'static str> {
        match node.kind() {
            "identifier" => {
                let name = self.text(node);
                let binding = self.bind(at.scope, name);
                binding.local = true;
                binding.opaque = true;
                Ok(())
            }
            "attribute" | "subscript" => self.walk(node, at),
            _ if at.depth >= MAX_DEPTH => Err("nesting_limit"),
            _ => {
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    self.target(child, At { depth: at.depth + 1, ..at })?;
                }
                Ok(())
            }
        }
    }

    fn exports(&mut self, value: Node) {
        let mut cursor = value.walk();
        let literal = matches!(value.kind(), "list" | "tuple")
            && value.named_children(&mut cursor).all(|n| matches!(n.kind(), "string" | "comment"));
        if !literal {
            self.facts.all = ExportList::Computed;
        } else if self.facts.all == ExportList::Absent {
            self.facts.all = ExportList::Literal;
        }
        let mut cursor = value.walk();
        for item in value.named_children(&mut cursor).filter(|n| n.kind() == "string") {
            let name = self.text(item).trim_matches(['"', '\'']).to_owned();
            self.facts.exported.push((name, item.start_position().row));
        }
    }

    fn dotted(&self, node: Node) -> Vec<String> {
        let mut cursor = node.walk();
        node.named_children(&mut cursor).filter(|n| n.kind() == "identifier").map(|n| self.text(n)).collect()
    }

    fn import(&mut self, node: Node, at: At) {
        let (mut level, mut module) = (0, Vec::new());
        let source = node.child_by_field_name("module_name");
        if let Some(source) = source {
            let mut cursor = source.walk();
            if source.kind() == "relative_import" {
                for part in source.named_children(&mut cursor) {
                    match part.kind() {
                        "import_prefix" => level = self.text(part).matches('.').count(),
                        _ => module = self.dotted(part),
                    }
                }
            } else {
                module = self.dotted(source);
            }
        }
        let mut cursor = node.walk();
        if node.named_children(&mut cursor).any(|n| n.kind() == "wildcard_import") {
            self.facts.stars.push(Import { level, module, name: None });
            return;
        }
        let mut cursor = node.walk();
        let items: Vec<Node> = node.children_by_field_name("name", &mut cursor).collect();
        for item in items {
            let alias = item.child_by_field_name("alias").map(|n| self.text(n));
            let path = self.dotted(if alias.is_some() { item.child_by_field_name("name").unwrap_or(item) } else { item });
            let Some(first) = path.first().cloned() else { continue };
            let (local, import) = if source.is_some() {
                (alias.unwrap_or_else(|| first.clone()), Import { level, module: module.clone(), name: Some(first) })
            } else if let Some(alias) = alias {
                (alias, Import { level: 0, module: path, name: None })
            } else {
                // `import a.b` binds `a`; the rest is reached through it.
                (first.clone(), Import { level: 0, module: vec![first], name: None })
            };
            self.facts.imports.push(ImportLine { owner: at.owner, line: item.start_position().row, import: import.clone() });
            self.bind(at.scope, local).imports.push(import);
        }
    }
}

#[derive(Clone, PartialEq)]
enum Entity {
    /// A module, as its path without the suffix or `__init__`.
    Module(String),
    /// A top-level name in a file, or something in a class (`Cart.add`).
    Symbol(usize, String),
    /// An object of a class.
    Instance(usize, String),
    /// A collection of such objects, and a mapping to them.
    List(usize, String),
    Map(usize, String),
    /// Gives such an object when it is called or awaited: a promise, or `carts.get`.
    Later(usize, String),
}

/// An entity a name may stand for, and whether a `*` import was needed to get there.
type Found = Vec<(Entity, bool)>;

struct Project<'a> {
    files: &'a [SourceFile],
    /// Module path to its file: `pkg/mod` and, for a package, `pkg`.
    modules: HashMap<String, usize>,
    directories: HashSet<String>,
    roots: BTreeSet<String>,
    targets: HashMap<(usize, String), usize>,
    /// JavaScript files by path, and what the changed functions could be imported as.
    scripts: script::Modules,
    exported: HashMap<(usize, String), Vec<String>>,
    facts: Vec<Option<Result<Facts, &'static str>>>,
    /// Lookups left for the use being resolved, so code that assigns in circles ends.
    fuel: usize,
}

const FUEL: usize = 2_000;

fn join(base: &str, name: &str) -> String {
    if base.is_empty() { name.to_owned() } else { format!("{base}/{name}") }
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(directory, _)| directory)
}

fn is_python(path: &str) -> bool {
    path.ends_with(".py") || path.ends_with(".pyw")
}

fn is_followed(path: &str) -> bool {
    is_python(path) || is_script(path)
}

fn read(path: &str, source: &str) -> Result<Facts, &'static str> {
    if is_script(path) { script::read(path, source) } else { Reader::read(source) }
}

impl<'a> Project<'a> {
    fn new(files: &'a [SourceFile]) -> Self {
        let (mut modules, mut directories) = (HashMap::new(), HashSet::new());
        for (index, file) in files.iter().enumerate().filter(|(_, f)| is_python(&f.path)) {
            let stem = file.path.rsplit_once('.').map_or(file.path.as_str(), |(stem, _)| stem);
            let module = if stem == "__init__" { "" } else { stem.strip_suffix("/__init__").unwrap_or(stem) };
            modules.insert(module.to_owned(), index);
            let mut directory = parent(&file.path);
            while !directory.is_empty() && directories.insert(directory.to_owned()) {
                directory = parent(directory);
            }
        }
        for (index, file) in files.iter().enumerate().filter(|(_, f)| is_script(&f.path)) {
            modules.insert(file.path.clone(), index);
        }
        let mut project = Project {
            files, modules, directories, roots: BTreeSet::from([String::new()]), targets: HashMap::new(),
            scripts: script::Modules::new(files), exported: HashMap::new(),
            facts: files.iter().map(|_| None).collect(), fuel: FUEL,
        };
        project.roots = files.iter().filter(|f| is_python(&f.path)).map(|f| project.root(&f.path)).collect();
        project.roots.insert(String::new());
        project
    }

    /// The directory a file's top-level package is imported from.
    fn root(&self, path: &str) -> String {
        let mut directory = parent(path);
        while !directory.is_empty()
            && self.modules.get(directory).is_some_and(|i| self.files[*i].path.ends_with("__init__.py"))
        {
            directory = parent(directory);
        }
        directory.to_owned()
    }

    fn exists(&self, module: &str) -> bool {
        self.modules.contains_key(module) || self.directories.contains(module)
    }

    /// Where an import points, or nothing when it leaves the project or could mean two places.
    fn module(&self, file: usize, import: &Import) -> Option<String> {
        let path = &self.files[file].path;
        if is_script(path) { return self.scripts.find(path, import.module.first()?); }
        if import.level > 0 {
            let mut base = parent(path);
            for _ in 1..import.level {
                if base.is_empty() { return None; }
                base = parent(base);
            }
            let module = import.module.iter().fold(base.to_owned(), |at, part| join(&at, part));
            return (module.is_empty() || self.exists(&module)).then_some(module);
        }
        let relative = import.module.join("/");
        let near = [self.root(path), parent(path).to_owned()];
        if let Some(found) = near.iter().map(|root| join(root, &relative)).find(|m| self.exists(m)) {
            return Some(found);
        }
        let mut found = self.roots.iter().map(|root| join(root, &relative)).filter(|m| self.exists(m));
        found.next().filter(|_| found.next().is_none())
    }

    fn load(&mut self, file: usize) -> Option<&Facts> {
        if self.facts[file].is_none() {
            let SourceFile { path, source } = &self.files[file];
            let read = source.as_deref().map_or(Err("unreadable"), |source| read(path, source));
            self.facts[file] = Some(read);
        }
        self.facts[file].as_ref().and_then(|read| read.as_ref().ok())
    }

    fn follow(&mut self, file: usize, imports: &[Import], hops: usize) -> Found {
        let mut found = Found::new();
        for import in imports {
            let Some(module) = self.module(file, import) else { continue };
            match &import.name {
                None => match self.modules.get(&module).copied().filter(|_| is_script(&module)) {
                    // Without any exports left, it was the function that is gone.
                    Some(file) if self.load(file).is_some_and(|f| f.exports.contains_key(WHOLE))
                        || self.was_whole(file) && self.load(file).is_some_and(|f| f.exports.is_empty() && f.stars.is_empty()) => {
                        found.extend(self.script_member(file, WHOLE, hops + 1));
                    }
                    _ => found.push((Entity::Module(module), false)),
                },
                Some(name) => found.extend(self.member(&module, name, hops + 1)),
            }
        }
        found
    }

    /// What `module.name` stands for.
    fn member(&mut self, module: &str, name: &str, hops: usize) -> Found {
        let mut found = Found::new();
        if hops > MAX_HOPS { return found; }
        if let Some(&file) = self.modules.get(module) {
            if is_script(module) { return self.script_member(file, name, hops); }
            found = self.top_level(file, name, hops);
        }
        let submodule = join(module, name);
        if found.is_empty() && self.exists(&submodule) {
            found.push((Entity::Module(submodule), false));
        }
        found
    }

    fn was_whole(&self, file: usize) -> bool {
        self.exported.iter().any(|((of, _), names)| *of == file && names.iter().any(|name| name == WHOLE))
    }

    /// What a JavaScript file exports as `name`.
    fn script_member(&mut self, file: usize, name: &str, hops: usize) -> Found {
        let mut found = Found::new();
        if hops > MAX_HOPS || self.fuel == 0 { return found; }
        self.fuel -= 1;
        let Some(facts) = self.load(file) else { return found };
        // A CommonJS module is its own default export.
        let whole = facts.exports.get(WHOLE).is_some();
        let key = if name == DEFAULT && whole && !facts.exports.contains_key(DEFAULT) { WHOLE } else { name };
        let common_js = facts.common_js;
        let (exports, stars) = (facts.exports.get(key).cloned().unwrap_or_default(), facts.stars.clone());
        for export in &exports {
            found.extend(match export {
                Export::Local(local) => self.top_level(file, local, hops),
                Export::From(import) => self.follow(file, std::slice::from_ref(import), hops),
            });
        }
        if !exports.is_empty() { return found; }
        // `import price from "./price.cjs"` gives what `require` does.
        if name == DEFAULT && common_js && !whole { return vec![(Entity::Module(self.files[file].path.to_owned()), false)]; }
        if whole && name != WHOLE {
            let module = self.script_member(file, WHOLE, hops + 1);
            found = self.step(&module, name, hops + 1);
        }
        for star in stars.iter().filter(|_| name != DEFAULT) {
            if let Some(module) = self.module(file, star) { found.extend(self.member(&module, name, hops + 1)); }
        }
        // It may have moved from one of those to another.
        let here = |entity: &Entity, project: &Self| match entity {
            Entity::Symbol(file, name) => {
                let gone = project.exported.contains_key(&(*file, name.clone()));
                !gone || project.facts[*file].as_ref().is_some_and(|f| f.as_ref().is_ok_and(|f| f.scopes[0].names.contains_key(name)))
            }
            _ => true,
        };
        if found.iter().any(|(entity, _)| here(entity, self)) { found.retain(|(entity, _)| here(entity, self)); }
        // One that is gone is no longer among the exports, unless something took its place.
        let gone = self.exported.iter().find(|((of, _), names)| *of == file && names.iter().any(|n| n == name || n == WHOLE && name == DEFAULT));
        if let Some(((_, target), _)) = gone.filter(|_| found.is_empty()) {
            found.push((Entity::Symbol(file, target.clone()), false));
        }
        found
    }

    /// Whether `from module import *` brings in `name`.
    fn star_exports(&mut self, module: &str, name: &str) -> bool {
        let Some(&file) = self.modules.get(module) else { return false };
        self.load(file).is_some_and(|facts| match facts.all {
            ExportList::Absent => !name.starts_with('_'),
            ExportList::Literal => facts.exported.iter().any(|(exported, _)| exported == name),
            ExportList::Computed => true,
        })
    }

    /// What a file's own top level means by `name`.
    fn top_level(&mut self, file: usize, name: &str, hops: usize) -> Found {
        let is_target = self.targets.contains_key(&(file, name.to_owned()));
        let Some(facts) = self.load(file) else { return Found::new() };
        let binding = facts.scopes[0].names.get(name).cloned();
        let local = binding.as_ref().is_some_and(|b| b.local);
        let imports = binding.as_ref().map(|b| b.imports.clone()).unwrap_or_default();
        let stars = if binding.is_none() && !is_target && facts.exports.is_empty() { facts.stars.clone() } else { Vec::new() };
        let mut found = self.follow(file, &imports, hops);
        // A deleted function is no longer bound where it was, unless something replaced it there.
        if local || (is_target && imports.is_empty()) {
            found.push((Entity::Symbol(file, name.to_owned()), false));
        }
        if let Some(binding) = binding {
            found.extend(self.held(file, 0, (0, name), &binding, hops));
        }
        for star in stars {
            if hops > MAX_HOPS { break; }
            if let Some(module) = self.module(file, &star).filter(|module| self.star_exports(module, name)) {
                found.extend(self.member(&module, name, hops + 1).into_iter().map(|(entity, _)| (entity, true)));
            }
        }
        found
    }

    /// What a variable, parameter or attribute holds, when the source states its class. `own` is
    /// where its name would be in a path that starts from itself: 0, or 1 after `self`.
    /// `at` is the scope that binds `name`, 0 for an attribute.
    fn held(&mut self, file: usize, at: usize, (own, name): (usize, &str), binding: &Binding, hops: usize) -> Found {
        if let Some((class, itself)) = binding.receiver.clone() {
            return vec![(if itself { Entity::Symbol(file, class) } else { Entity::Instance(file, class) }, false)];
        }
        let origins = match &binding.declared {
            Some(declared) => std::slice::from_ref(declared),
            None if binding.opaque => &[],
            None => &binding.values,
        };
        // `node = node.next()` starts from what the other assignments give. A comprehension reads its
        // first iterable in the scope around it, so there the same name is another variable.
        let (again, others): (Vec<_>, Vec<_>) = origins.iter().partition(|origin| {
            origin.scope >= at && origin.path.len() > own + 1 && origin.path[own] == name
        });
        let mut found = Found::new();
        for origin in others {
            let values = self.resolve(file, origin, hops + 1);
            // It may be this instead, whatever this is.
            if values.is_empty() { return Found::new(); }
            self.hold(values, &mut found, hops);
        }
        let before = found.clone();
        for origin in again {
            let mut values = before.clone();
            for part in &origin.path[own + 1..] {
                values = self.step(&values, part, hops + 1);
            }
            if values.is_empty() { return Found::new(); }
            self.hold(values, &mut found, hops);
        }
        found
    }

    /// Adds values to what a name can be. Reading a property gives its value, not the property.
    fn hold(&mut self, values: Found, found: &mut Found, hops: usize) {
        for (entity, star) in values {
            let value = match &entity {
                Entity::Symbol(file, name) if self.load(*file).is_some_and(|f| f.properties.contains(name)) => {
                    self.returned(*file, name, hops + 1)
                }
                _ => vec![(entity, star)],
            };
            for entity in value {
                if !found.contains(&entity) { found.push(entity); }
            }
        }
    }

    fn resolve(&mut self, file: usize, origin: &Origin, hops: usize) -> Found {
        if hops > MAX_HOPS || self.fuel == 0 { return Found::new(); }
        self.fuel -= 1;
        let (mut found, start) = self.first(file, origin.scope, &origin.path, hops);
        for name in &origin.path[start..] {
            found = self.step(&found, name, hops);
        }
        found
    }

    /// What a path starts with, and how many of its parts that took.
    fn first(&mut self, file: usize, scope: usize, path: &[String], hops: usize) -> (Found, usize) {
        if path.len() < 3 || path[0] != "super" || path[1] != CALL {
            return (self.lookup(file, scope, &path[0], hops), 1);
        }
        let mut at = scope;
        let Some(facts) = self.load(file) else { return (Found::new(), 3) };
        while at != 0 && facts.scopes[at].class.is_none() { at = facts.scopes[at].parent; }
        let Some(class) = facts.scopes[at].class.clone() else { return (Found::new(), 3) };
        (self.inherited(file, &class, &path[2], hops).unwrap_or_default(), 3)
    }

    /// Go from each entity to its attribute `name`, or through a call.
    fn step(&mut self, from: &Found, name: &str, hops: usize) -> Found {
        let mut found = Found::new();
        for (entity, star) in from {
            let next = match entity {
                Entity::Instance(file, class) if name == LIST => vec![(Entity::List(*file, class.clone()), false)],
                Entity::Instance(file, class) if name == MAP => vec![(Entity::Map(*file, class.clone()), false)],
                Entity::List(file, class) if name == EACH || name == AT => vec![(Entity::Instance(*file, class.clone()), false)],
                Entity::Instance(file, class) if name == LATER => vec![(Entity::Later(*file, class.clone()), false)],
                Entity::Instance(..) | Entity::Module(_) if name == AWAIT => vec![(entity.clone(), false)],
                Entity::Later(file, class) if name == CALL || name == AWAIT => vec![(Entity::Instance(*file, class.clone()), false)],
                Entity::Map(file, class) if name == "get" => vec![(Entity::Later(*file, class.clone()), false)],
                Entity::List(file, class) if ["pop", "shift", "at", "find", "findLast"].contains(&name) => {
                    vec![(Entity::Later(*file, class.clone()), false)]
                }
                Entity::List(..) if ["filter", "slice", "concat"].contains(&name) => vec![(entity.clone(), false)],
                Entity::Map(file, class) if name == AT => vec![(Entity::Instance(*file, class.clone()), false)],
                // `.values()`: the call after it changes nothing.
                Entity::Map(file, class) if name == "values" => vec![(Entity::List(*file, class.clone()), false)],
                Entity::List(..) if name == CALL => vec![(entity.clone(), false)],
                Entity::List(..) | Entity::Map(..) | Entity::Later(..) => continue,
                Entity::Module(_) | Entity::Instance(..) if [CALL, EACH, AT, LIST, MAP, LATER].contains(&name) => continue,
                Entity::Module(module) => self.member(module, name, hops),
                Entity::Instance(file, class) => self.class_member(*file, class, name, hops).unwrap_or_default(),
                Entity::Symbol(file, symbol) => {
                    let Some(facts) = self.load(*file) else { continue };
                    if [EACH, AT, LIST, MAP, AWAIT, LATER].contains(&name) && !facts.properties.contains(symbol) {
                        continue;
                    } else if facts.classes.contains_key(symbol) {
                        if name == CALL {
                            vec![(Entity::Instance(*file, symbol.clone()), false)]
                        } else {
                            self.class_member(*file, symbol, name, hops).unwrap_or_default()
                        }
                    } else if name == CALL {
                        self.returned(*file, symbol, hops)
                    } else if facts.properties.contains(symbol) {
                        let value = self.returned(*file, symbol, hops);
                        self.step(&value, name, hops + 1)
                    } else {
                        continue;
                    }
                }
            };
            found.extend(next.into_iter().map(|(entity, through)| (entity, through || *star)));
        }
        found
    }

    fn returned(&mut self, file: usize, function: &str, hops: usize) -> Found {
        let origins = self.load(file).and_then(|f| f.returns.get(function)).cloned().unwrap_or_default();
        origins.iter().flat_map(|origin| self.resolve(file, origin, hops + 1)).collect()
    }

    /// What `class.name` stands for, or `None` when neither the class nor its bases have it.
    fn class_member(&mut self, file: usize, class: &str, name: &str, hops: usize) -> Option<Found> {
        self.own_member(file, class, name, hops).or_else(|| self.inherited(file, class, name, hops))
    }

    fn own_member(&mut self, file: usize, class: &str, name: &str, hops: usize) -> Option<Found> {
        if hops > MAX_HOPS || self.fuel == 0 { return None; }
        self.fuel -= 1;
        let qualified = format!("{class}.{name}");
        let is_target = self.targets.contains_key(&(file, qualified.clone()));
        let facts = self.load(file)?;
        let info = facts.classes.get(class)?;
        let body = facts.scopes[info.scope].names.get(name).cloned();
        let attribute = info.attributes.get(name).cloned();
        if body.is_none() && attribute.is_none() {
            // A deleted method is no longer in the class it was in.
            return is_target.then(|| vec![(Entity::Symbol(file, qualified), false)]);
        }
        let mut found = Found::new();
        for (own, binding) in [body, attribute].into_iter().enumerate() {
            let Some(binding) = binding.filter(|_| found.is_empty()) else { continue };
            found = self.follow(file, &binding.imports, hops);
            found.extend(binding.defined.iter().map(|name| (Entity::Symbol(file, name.clone()), false)));
            found.extend(self.held(file, 0, (own, name), &binding, hops));
        }
        Some(found)
    }

    fn inherited(&mut self, file: usize, class: &str, name: &str, hops: usize) -> Option<Found> {
        let order = self.order(file, class, hops);
        order.iter().skip(1).find_map(|(file, class)| self.own_member(*file, class, name, hops + 1))
    }

    /// The class and its bases in the order Python searches them (C3), leaving out bases from
    /// outside the project.
    fn order(&mut self, file: usize, class: &str, hops: usize) -> Vec<(usize, String)> {
        let mut order = vec![(file, class.to_owned())];
        if hops > MAX_HOPS || self.fuel == 0 { return order; }
        self.fuel -= 1;
        let origins = self.load(file).and_then(|f| f.classes.get(class)).map(|c| c.bases.clone()).unwrap_or_default();
        let mut bases = Vec::new();
        for origin in &origins {
            for (entity, _) in self.resolve(file, origin, hops + 1) {
                let Entity::Symbol(file, class) = entity else { continue };
                if self.load(file).is_some_and(|f| f.classes.contains_key(&class)) && !bases.contains(&(file, class.clone())) {
                    bases.push((file, class));
                }
            }
        }
        let mut lists: Vec<Vec<(usize, String)>> =
            bases.iter().map(|(file, class)| self.order(*file, class, hops + 1)).collect();
        lists.push(bases);
        loop {
            lists.retain(|list| !list.is_empty());
            // The first that nothing else puts later. Python refuses classes where there is none.
            let next = lists.iter().map(|list| &list[0])
                .find(|head| lists.iter().all(|list| !list[1..].contains(head)))
                .or_else(|| lists.first().map(|list| &list[0])).cloned();
            let Some(next) = next else { return order };
            lists.iter_mut().for_each(|list| list.retain(|class| *class != next));
            if !order.contains(&next) { order.push(next); }
        }
    }

    /// What `name` means in a scope: Python looks outwards, past any enclosing class body.
    fn lookup(&mut self, file: usize, start: usize, name: &str, hops: usize) -> Found {
        let Some(facts) = self.load(file) else { return Found::new() };
        let mut at = start;
        // `function bill(require) { require("./x") }` loads something else.
        let shadowed = |scope: &Scope| name.starts_with(REQUIRE) && scope.names.get("require").is_some_and(|binding| {
            !binding.values.iter().any(|value| value.path.iter().any(|part| part == "createRequire"))
        });
        if shadowed(&facts.scopes[0]) { return Found::new(); }
        while at != 0 {
            let scope = &facts.scopes[at];
            if scope.globals.contains(name) { break; }
            if shadowed(scope) { return Found::new(); }
            if scope.kind != ScopeKind::Class || at == start {
                if let Some(binding) = scope.names.get(name).cloned() {
                    let mut found = self.follow(file, &binding.imports, hops);
                    found.extend(binding.defined.iter().map(|name| (Entity::Symbol(file, name.clone()), false)));
                    found.extend(self.held(file, at, (0, name), &binding, hops));
                    return found;
                }
            }
            at = scope.parent;
        }
        self.top_level(file, name, hops)
    }

    fn target(&self, found: &Found) -> Option<(usize, bool)> {
        found.iter().find_map(|(entity, star)| match entity {
            Entity::Symbol(file, name) => self.targets.get(&(*file, name.clone())).map(|t| (*t, *star)),
            _ => None,
        })
    }

    /// The change a use refers to and how that was established.
    fn meaning(&mut self, file: usize, at: &Use) -> Option<(usize, &'static str)> {
        let path = &at.path;
        if path[0].is_empty() { return None; }
        self.fuel = FUEL;
        // What comes before a call or an index is a use of its own.
        let own = path.iter().rposition(|part| part == CALL || part == AT).map_or(0, |call| call + 1);
        let (mut found, start) = self.first(file, at.scope, path, 0);
        let mut reason = "method";
        if start == 1 {
            let here = self.targets.contains_key(&(file, path[0].clone()));
            // `add = cart.add`, then `add(1)`.
            let method = found.iter().any(|(e, _)| matches!(e, Entity::Symbol(_, name) if name.contains('.')));
            reason = if here { "same_file" } else if method { "method" } else { "import" };
        }
        for next in start..=path.len() {
            if next > own {
                if let Some((target, star)) = self.target(&found) {
                    return Some((target, if star { "star_import" } else { reason }));
                }
            }
            let Some(name) = path.get(next) else { break };
            let module = found.iter().any(|(entity, _)| matches!(entity, Entity::Module(_)));
            reason = if module { "module_attribute" } else { "method" };
            found = self.step(&found, name, 0);
        }
        if !at.called { return None; }
        for (entity, _) in found {
            if let Some((target, star)) = self.constructor(&entity) {
                return Some((target, if star { "star_import" } else { "constructor" }));
            }
        }
        None
    }

    /// The change to what runs when a class is called.
    fn constructor(&mut self, entity: &Entity) -> Option<(usize, bool)> {
        let Entity::Symbol(file, class) = entity else { return None };
        let script = is_script(&self.files[*file].path);
        CONSTRUCTORS.iter().filter(|name| (**name == "constructor") == script).find_map(|name| {
            let found = self.class_member(*file, class, name, 0)?;
            self.target(&found)
        })
    }

    /// The words that lead to a changed name.
    fn searched(&self, file: usize, name: &str) -> Vec<String> {
        let mut words = searched(name);
        let path = &self.files[file].path;
        if !is_script(path) { return words; }
        let exported = self.exported.get(&(file, name.to_owned())).cloned().unwrap_or_default();
        let by_file = |name: &String| name == DEFAULT || name == WHOLE;
        // `default` is in most files, and says nothing.
        if name == DEFAULT || exported.iter().any(by_file) { words.push(script::stem(path).to_owned()); }
        words.extend(exported);
        words.retain(|word| !by_file(word));
        words
    }

    /// What a changed name still stands for, where it was.
    fn remains(&mut self, file: usize, name: &str) -> bool {
        match name.rsplit_once('.') {
            Some((class, method)) => self.class_member(file, class, method, 0).is_some(),
            None => match self.exported.get(&(file, name.to_owned())).cloned() {
                Some(names) => names.iter().all(|outside| {
                    let itself = (Entity::Symbol(file, name.to_owned()), false);
                    self.script_member(file, outside, 0).iter().any(|found| *found != itself)
                }),
                _ => !self.top_level(file, name, 0).is_empty(),
            },
        }
    }
}

/// `add` for `Cart.add`.
fn last(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

/// The names to search the text for: a constructor is used through the name of its class.
fn searched(name: &str) -> Vec<String> {
    match name.rsplit_once('.') {
        Some((class, method)) if CONSTRUCTORS.contains(&method) => {
            vec![method.to_owned(), last(class).to_owned(), "cls".to_owned()]
        }
        _ => vec![last(name).to_owned()],
    }
}

/// Python calls these itself, for an operator or a statement, so most uses never name them.
fn special(name: &str) -> bool {
    let name = last(name);
    name.starts_with("__") && name.ends_with("__") && !CONSTRUCTORS.contains(&name)
}

/// Whether the text has any of the names as a whole word.
fn mentions(source: &str, names: &BTreeSet<String>) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    names.iter().any(|name| source.match_indices(name.as_str()).any(|(at, _)| {
        !source[..at].chars().next_back().is_some_and(word)
            && !source[at + name.len()..].chars().next().is_some_and(word)
    }))
}

/// The impact graph of a Git change: what was deleted, renamed or re-signed between two versions
/// of a repository, and who uses it. `new_ref` takes the same values as a review: a commit, `""`
/// for the working tree, `":staged"` or `":unpushed"`. `depth` is how many steps to follow.
///
/// Adds two fields to the graph: `other_languages`, the changed files this version cannot
/// follow, and entries in `not_followed` for changed methods and deleted classes.
pub fn impact_review_impl(repo_path: &str, old_ref: &str, new_ref: &str, depth: usize) -> Result<Value, String> {
    with_own_stack(|| review(repo_path, old_ref, new_ref, depth))
}

fn review(repo_path: &str, old_ref: &str, new_ref: &str, depth: usize) -> Result<Value, String> {
    let rows = crate::git_source::changed_sources(repo_path, old_ref, new_ref)?;
    // Only a language that has a change can have users of one.
    let changed = |language: fn(&str) -> bool| rows.iter().any(|row| row[2].as_str().is_some_and(language));
    let (python, scripts) = (changed(is_python), changed(is_script));
    let wanted = |path: &str| python && is_python(path) || scripts && (is_script(path) || is_config(path));
    let mut files: Vec<SourceFile> = crate::git_source::sources_at(repo_path, new_ref, MAX_SOURCE_BYTES, wanted)?
        .into_iter().map(|(path, source)| SourceFile { path, source }).collect();
    let mut present: HashSet<String> = files.iter().map(|f| f.path.clone()).collect();
    let (mut changes, mut not_followed, mut unread) = (Vec::new(), Vec::new(), Vec::new());
    let mut other_languages = BTreeSet::new();
    for row in &rows {
        let field = |at: usize| row.get(at).and_then(Value::as_str).unwrap_or("");
        let (old_source, new_source, old_path, new_path) = (field(0), field(1), field(2), field(3));
        if !is_followed(old_path) {
            // A new file has no earlier users; another language is outside this version.
            if !is_followed(new_path) { other_languages.insert(new_path.to_owned()); }
            continue;
        }
        if old_source.is_empty() { continue; }
        // Whatever imported the old path no longer can, wherever the code went.
        let moved = old_path != new_path;
        if present.insert(old_path.to_owned()) {
            files.push(SourceFile { path: old_path.to_owned(), source: Some(String::new()) });
        }
        let read = |path: &str, source: &str| read(path, source)
            .and_then(|facts| if facts.syntax_error { Err("syntax_error") } else { Ok(facts) });
        let (old, new) = match (read(old_path, old_source), read(new_path, new_source)) {
            (Ok(old), Ok(new)) => (old, new),
            (Err(code), _) | (_, Err(code)) => {
                // Half a file would look like deleted functions.
                unread.push(json!({"path": if new_source.is_empty() { old_path } else { new_path }, "code": code}));
                continue;
            }
        };
        let gone = moved || new_source.is_empty();
        let mut renames: Option<Vec<(String, String)>> = None;
        let classes = old.classes.keys().filter(|name| !name.contains('.') && !name.starts_with('\0')).map(|name| (name, None));
        for (name, signature) in classes.chain(old.signatures.iter().map(|(name, s)| (name, Some(s)))) {
            let after = signature.and_then(|_| new.signatures.get(name));
            let within = name.rsplit_once('.').map(|(class, _)| class);
            // A function inside a function has no users elsewhere; a class that is gone is the change.
            if within.is_some_and(|class| gone || !new.classes.contains_key(class)) { continue; }
            // Nor does one declared inside a block of a file.
            if within.is_none() && !old.scopes[0].names.contains_key(name) { continue; }
            let names = &new.scopes[within.map_or(0, |class| new.classes[class].scope)].names;
            let (change, now) = if gone {
                let there = after.is_some() || signature.is_none() && new.classes.contains_key(name);
                let now = (moved && there).then(|| Now { file: new_path.to_owned(), name: name.clone() });
                (ChangeKind::Deleted, now)
            } else if !names.contains_key(last(name)) {
                let renames = renames.get_or_insert_with(|| {
                    if is_script(old_path) { same_code(&old, &new) } else { renamed(old_source, new_source, old_path) }
                });
                let sibling = |new_name: &str| within.map_or(new_name.to_owned(), |class| format!("{class}.{new_name}"));
                let known = |facts: &Facts, name: &str| match signature {
                    Some(_) => facts.signatures.contains_key(name),
                    None => facts.classes.contains_key(name),
                };
                match renames.iter().filter(|(from, _)| from == last(name)).map(|(_, to)| sibling(to))
                    .find(|to| known(&new, to) && !known(&old, to)) {
                    Some(name) => (ChangeKind::Renamed, Some(Now { file: new_path.to_owned(), name })),
                    None => (ChangeKind::Deleted, None),
                }
            } else if after.is_some_and(|after| Some(after) != signature) {
                (ChangeKind::Signature, None)
            } else {
                continue;
            };
            if changes.len() == MAX_CHANGES {
                not_followed.push(json!({"file": old_path, "name": name, "reason": "too_many_changes"}));
            } else {
                let kind = signature.is_none().then(|| old.owners.iter().find(|o| o.name == *name).map_or("class", |o| o.kind));
                changes.push(Change { file: old_path.to_owned(), name: name.clone(), change, now, exported: exported_as(&old, name), kind });
            }
        }
    }
    let mut result = graph(&Request { changes, files, depth })?;
    for (field, mut entries) in [("not_followed", not_followed), ("unread_files", unread)] {
        let listed = result[field].as_array_mut().expect("the graph lists both");
        entries.retain(|entry| !listed.contains(entry));
        listed.extend(entries);
        if !listed.is_empty() { result["status"] = json!("partial"); }
    }
    result["other_languages"] = json!(other_languages);
    Ok(result)
}

/// The names a file exports something as.
fn exported_as(facts: &Facts, name: &str) -> Vec<String> {
    facts.exports.iter().filter(|(_, exports)| exports.iter().any(|e| matches!(e, Export::Local(local) if local == name)))
        .map(|(outside, _)| outside.clone()).collect()
}

/// Old and new name of the functions whose code stayed the same under another name, where only one
/// function has that code.
fn same_code(old: &Facts, new: &Facts) -> Vec<(String, String)> {
    let only = |facts: &Facts, body: &str| facts.bodies.values().filter(|b| *b == body).count() == 1;
    old.bodies.iter().filter(|(name, body)| !new.bodies.contains_key(*name) && only(old, body)).filter_map(|(name, body)| {
        let (other, _) = new.bodies.iter().find(|(other, b)| *b == body && !old.bodies.contains_key(*other))?;
        (only(new, body) && name.rsplit_once('.').map(|n| n.0) == other.rsplit_once('.').map(|n| n.0))
            .then(|| (last(name).to_owned(), last(other).to_owned()))
    }).collect()
}

/// Old and new name of the functions, methods and classes the diff engine reports as renamed.
fn renamed(old_source: &str, new_source: &str, path: &str) -> Vec<(String, String)> {
    let request = json!({"schema_version": 1, "mode": "commit_batch", "python_parser_backend": "native",
        "files": [{"old_source": old_source, "new_source": new_source, "old_filename": path, "new_filename": path,
            "language": "python", "parser_plugin_id": "python", "parser_wasm_path": ""}]});
    let Ok(result) = crate::diff_batch_impl(&request.to_string()) else { return Vec::new() };
    let changes = result["diffs"][0]["diff"]["changes"].as_array().cloned().unwrap_or_default();
    changes.iter().filter(|c| c["refactoring_kind"] == "RENAME_SYMBOL"
            && ["function_definition", "class_definition"].iter().any(|kind| c["old_node"]["node_type"] == *kind))
        .filter_map(|c| Some((c["old_node"]["label"].as_str()?.to_owned(), c["new_node"]["label"].as_str()?.to_owned())))
        .collect()
}

/// Answer an `impact_graph` request. The error is a message for the caller.
pub fn impact_graph_impl(request_json: &str) -> Result<Value, String> {
    let request: Request =
        serde_json::from_str(request_json).map_err(|e| format!("invalid impact_graph request: {e}"))?;
    with_own_stack(|| graph(&request))
}

/// The uses of one function, method or class in the working tree: the graph a change of it would have, imports included.
pub fn symbol_uses_impl(repo_path: &str, file: &str, name: &str, depth: usize) -> Result<Value, String> {
    with_own_stack(|| {
        let file = file.trim_start_matches("./");
        if !is_followed(file) { return Err(format!("{file} is not Python, JavaScript or TypeScript.")); }
        let wanted = |path: &str| if is_python(file) { is_python(path) } else { is_script(path) || is_config(path) };
        let files: Vec<SourceFile> = crate::git_source::sources_at(repo_path, "", MAX_SOURCE_BYTES, wanted)?
            .into_iter().map(|(path, source)| SourceFile { path, source }).collect();
        let source = files.iter().find(|f| f.path == file).ok_or_else(|| format!("There is no file {file} in the repository."))?;
        let source = source.source.as_deref().ok_or_else(|| format!("{file} could not be read."))?;
        let facts = read(file, source).map_err(|code| format!("{file} could not be read: {}", code.replace('_', " ")))?;
        let known: BTreeSet<&String> = facts.signatures.keys().chain(facts.classes.keys()).filter(|n| !n.starts_with('\0')).collect();
        let methods: Vec<&&String> = known.iter().filter(|n| n.contains('.') && last(n) == name).collect();
        let name = match (known.iter().find(|n| **n == name), &methods[..]) {
            (Some(name), _) => (*name).clone(),
            (None, [method]) => (**method).clone(),
            _ => {
                let all: Vec<&str> = known.iter().take(40).map(|n| n.as_str()).collect();
                return Err(format!("{file} has no function, method or class {name}. It has: {}.", all.join(", ")));
            }
        };
        let change = Change { exported: exported_as(&facts, &name), file: file.to_owned(), change: ChangeKind::None, now: None,
            kind: facts.owners.iter().find(|o| o.name == name).map(|o| o.kind), name };
        graph(&Request { changes: vec![change], files, depth })
    })
}

/// A function whose users are looked for.
struct Point {
    id: String,
    file: String,
    name: String,
    /// It can no longer be imported, so an import or export of it fails by itself.
    gone: bool,
}

/// Steps from the change, the node that is used, the node that uses it, and how.
type Edge = (usize, String, String, &'static str);

/// Whether an exported object or class holds a changed method, so that importing it is a way there.
fn targets_within(project: &Project, found: &Found) -> bool {
    found.iter().any(|(entity, _)| matches!(entity, Entity::Symbol(file, name)
        if project.targets.keys().any(|(of, target)| of == file && target.rsplit_once('.').is_some_and(|(class, _)| class == name))))
}

/// Add everything that uses `points`, which `project.targets` refers to by position. Returns how
/// many places share only the name of each.
fn users(
    project: &mut Project, points: &[Point], mut names: BTreeSet<String>, step: usize,
    nodes: &mut BTreeMap<String, Value>, edges: &mut BTreeMap<Edge, BTreeSet<usize>>,
) -> Vec<usize> {
    let files = project.files;
    let constructors = points.iter().any(|p| p.name.contains('.') && CONSTRUCTORS.contains(&last(&p.name)));
    // An alias hides the original name from the files behind it (`from a import f as g`), so
    // each one found is searched for as well.
    let mut selected = BTreeSet::new();
    loop {
        let before = (names.len(), selected.len());
        for (index, file) in files.iter().enumerate() {
            if selected.contains(&index) || !is_followed(&file.path) { continue; }
            if !file.source.as_deref().is_none_or(|source| mentions(source, &names)) { continue; }
            selected.insert(index);
            let Some(facts) = project.load(index) else { continue };
            let aliases: Vec<(String, Vec<Import>)> = facts.scopes.iter().flat_map(|scope| &scope.names)
                .filter(|(local, b)| b.imports.iter().any(|i| match &i.name {
                    Some(name) => name != *local,
                    None => is_script(&file.path) && !local.starts_with('\0'),
                }))
                .map(|(local, b)| (local.clone(), b.imports.clone())).collect();
            for (local, imports) in aliases {
                let found = project.follow(index, &imports, 0);
                // Or an alias of a class whose constructor is one.
                if project.target(&found).is_some()
                    || constructors && found.iter().any(|(entity, _)| project.constructor(entity).is_some())
                {
                    names.insert(local);
                }
            }
            // Others import it by the name it is exported as. For a default export that is any
            // name, so they are found by the file they load.
            let exports: Vec<String> = project.load(index).map(|f| f.exports.keys().cloned().collect()).unwrap_or_default();
            for name in exports {
                project.fuel = FUEL;
                let found = project.script_member(index, &name, 0);
                if project.target(&found).is_some()
                    || constructors && found.iter().any(|(entity, _)| project.constructor(entity).is_some())
                    || name == WHOLE && targets_within(project, &found)
                {
                    names.insert(if name == DEFAULT || name == WHOLE { script::stem(&file.path).to_owned() } else { name });
                }
            }
            // `run = cart.add` gives it a second name as well.
            for (name, own, binding) in project.load(index).map(Facts::renamed).unwrap_or_default() {
                project.fuel = FUEL;
                let found = project.held(index, 0, (own, &name), &binding, 0);
                if project.target(&found).is_some()
                    || constructors && found.iter().any(|(entity, _)| project.constructor(entity).is_some())
                {
                    names.insert(name);
                }
            }
            if !constructors { continue; }
            // A subclass may take its constructor from the class that changed.
            let classes: Vec<String> = project.load(index).map(|f| f.classes.keys().cloned().collect()).unwrap_or_default();
            for class in classes {
                project.fuel = FUEL;
                if project.constructor(&Entity::Symbol(index, class.clone())).is_some() {
                    names.insert(last(&class).to_owned());
                }
            }
        }
        if names.is_empty() || before == (names.len(), selected.len()) { break; }
    }

    let mut name_only = vec![0usize; points.len()];
    for &index in &selected {
        if project.load(index).is_none() { continue; }
        // Copied out, because resolving a name may load other files.
        let facts = project.facts[index].as_ref().and_then(|f| f.as_ref().ok()).expect("loaded above");
        let uses: Vec<Use> = facts.uses.iter().filter(|u| u.path.iter().any(|p| names.contains(p))).cloned().collect();
        let imports: Vec<(usize, usize, Import)> = facts.imports.iter()
            .map(|i| (i.owner, i.line, i.import.clone())).collect();
        let exported: Vec<(String, usize)> =
            facts.exported.iter().filter(|(name, _)| names.contains(name)).cloned().collect();
        let mut found: Vec<(usize, usize, usize, &'static str)> = Vec::new();
        for at in uses {
            if let Some((target, reason)) = project.meaning(index, &at) {
                found.push((target, at.owner, at.line, reason));
                continue;
            }
            let own = at.path.iter().rposition(|part| part == CALL || part == AT).unwrap_or(0) + 1;
            for (count, point) in name_only.iter_mut().zip(points) {
                // Another language has no way to mean it.
                if is_script(&files[index].path) != is_script(&point.file) { continue; }
                let name = last(&point.name);
                *count += usize::from(!name.starts_with("__") && at.path[own..].iter().any(|part| part == name));
            }
        }
        // An import or export of a name that is gone fails by itself, before any use of it.
        let gone = |target: usize| points[target].gone;
        project.fuel = FUEL;
        for (owner, line, import) in imports.into_iter().filter(|(_, _, i)| i.name.is_some()) {
            let entity = project.follow(index, &[import], 0);
            if let Some((target, _)) = project.target(&entity).filter(|(t, _)| gone(*t)) {
                found.push((target, owner, line, "import_statement"));
            }
        }
        for (name, line) in exported {
            let entity = project.top_level(index, &name, 0);
            if let Some((target, _)) = project.target(&entity).filter(|(t, _)| gone(*t)) {
                found.push((target, 0, line, "exported_name"));
            }
        }
        let facts = project.load(index).expect("loaded above");
        let path = &files[index].path;
        for (target, owner, line, reason) in found {
            let owner = &facts.owners[owner];
            let id = format!("{path}::{}", owner.name);
            if id == points[target].id { continue; }
            nodes.entry(id.clone()).or_insert_with(|| json!({"id": id, "file": path, "name": owner.name,
                "kind": owner.kind, "start_line": owner.line, "change": null}));
            edges.entry((step, points[target].id.clone(), id, reason)).or_default().insert(line);
        }
    }
    name_only
}

fn graph(request: &Request) -> Result<Value, String> {
    if request.changes.len() > MAX_CHANGES || request.files.len() > MAX_FILES {
        return Err(format!("the impact graph takes at most {MAX_CHANGES} changes and {MAX_FILES} files"));
    }
    let mut project = Project::new(&request.files);
    let by_path: HashMap<&str, usize> = request.files.iter().enumerate().map(|(i, f)| (f.path.as_str(), i)).collect();
    if !(1..=MAX_STEPS).contains(&request.depth) {
        return Err(format!("the impact graph's depth must be between 1 and {MAX_STEPS}"));
    }
    if by_path.len() != request.files.len() {
        return Err("impact_graph was sent the same path twice".to_owned());
    }
    let mut not_followed = Vec::new();
    for change in request.changes.iter().filter(|c| is_script(&c.file) && c.change.removes()) {
        let Some(&file) = by_path.get(change.file.as_str()) else { continue };
        let names = if change.exported.is_empty() { vec![change.name.clone()] } else { change.exported.clone() };
        project.exported.insert((file, change.name.clone()), names);
    }
    // A deleted file is sent with an empty source: its users still import the module it was.
    let mut names = BTreeSet::new();
    let mut targets = HashMap::new();
    for (index, change) in request.changes.iter().enumerate() {
        let reason = if !is_followed(&change.file) {
            "unsupported_language"
        } else if let Some(&file) = by_path.get(change.file.as_str()) {
            let class = change.name.rsplit_once('.').map(|(class, _)| class);
            let known = project.load(file).is_some_and(|f| class.is_none_or(|class| f.classes.contains_key(class)));
            if change.name.is_empty() || class.is_some() && !known {
                not_followed.push(json!({"file": change.file, "name": change.name, "reason": "unknown_class"}));
                continue;
            }
            if is_python(&change.file) && special(&change.name) {
                not_followed.push(json!({"file": change.file, "name": change.name, "reason": "special_method"}));
            }
            // Gone from here but still importable from here, through a re-export: nobody notices.
            let kept = change.change.removes() && project.remains(file, &change.name);
            if !kept {
                targets.insert((file, change.name.clone()), index);
                names.extend(project.searched(file, &change.name));
            }
            continue;
        } else {
            "file_not_sent"
        };
        not_followed.push(json!({"file": change.file, "name": change.name, "reason": reason}));
    }
    project.targets = targets;

    let mut nodes: BTreeMap<String, Value> = BTreeMap::new();
    let mut edges: BTreeMap<Edge, BTreeSet<usize>> = BTreeMap::new();
    let mut points: Vec<Point> = request.changes.iter().map(|change| Point {
        id: format!("{}::{}", change.file, change.name),
        file: change.file.clone(),
        name: change.name.clone(),
        gone: change.change != ChangeKind::Signature,
    }).collect();
    // Followed already, so a cycle ends.
    let mut seen: BTreeSet<String> = points.iter().map(|p| p.id.clone()).collect();
    let name_only = users(&mut project, &points, names, 1, &mut nodes, &mut edges);
    for step in 2..=request.depth {
        let mut next: Vec<(usize, String)> = Vec::new();
        for (id, node) in &nodes {
            if !seen.insert(id.clone()) { continue; }
            let (file, name) = (node["file"].as_str().unwrap_or(""), node["name"].as_str().unwrap_or(""));
            // Code at the top of a file has no name to be used by.
            if name.is_empty() { continue; }
            if is_python(file) && special(name) {
                not_followed.push(json!({"file": file, "name": name, "reason": "special_method"}));
            }
            let followed = node["kind"] == "method" || node["kind"] == "function" && !name.contains('.');
            let reason = if !followed {
                "affected_class_or_nested_function"
            } else if next.len() == MAX_CHANGES {
                "too_many_changes"
            } else {
                next.push((by_path[file], name.to_owned()));
                continue;
            };
            not_followed.push(json!({"file": file, "name": name, "reason": reason}));
        }
        if next.is_empty() { break; }
        points = next.iter().map(|(file, name)| Point {
            id: format!("{}::{name}", request.files[*file].path), file: request.files[*file].path.clone(), name: name.clone(), gone: false,
        }).collect();
        let names = next.iter().flat_map(|(file, name)| project.searched(*file, name)).collect();
        project.targets = next.into_iter().enumerate().map(|(at, key)| (key, at)).collect();
        users(&mut project, &points, names, step, &mut nodes, &mut edges);
    }
    for (index, change) in request.changes.iter().enumerate() {
        let Some(&file) = by_path.get(change.file.as_str()) else { continue };
        if !is_followed(&change.file) || change.name.is_empty() { continue; }
        let owner = project.load(file).and_then(|f| f.owners.iter().find(|o| o.name == change.name));
        let line = owner.map(|o| o.line);
        // One that is gone is described by the change.
        let kind = owner.map_or(change.kind.unwrap_or(if change.name.contains('.') { "method" } else { "function" }), |o| o.kind);
        let id = format!("{}::{}", change.file, change.name);
        nodes.insert(id.clone(), json!({"id": id, "file": change.file, "name": change.name, "kind": kind,
            "start_line": line, "change": change.change, "now": change.now, "name_only_matches": name_only[index]}));
    }

    let unread: Vec<Value> = project.facts.iter().zip(&request.files).filter_map(|(read, file)| {
        let code = match read {
            Some(Err(code)) => *code,
            Some(Ok(facts)) if facts.syntax_error => "syntax_error",
            None if file.source.is_none() && is_followed(&file.path) => "unreadable",
            _ => return None,
        };
        Some(json!({"path": file.path, "code": code}))
    }).collect();
    let complete = unread.is_empty() && not_followed.is_empty();
    Ok(json!({
        "kind": "impact_graph",
        "status": if complete { "complete" } else { "partial" },
        "depth": request.depth,
        "nodes": nodes.into_values().collect::<Vec<_>>(),
        "edges": edges.into_iter().map(|((step, used, affected, reason), lines)| json!({
            "used": used, "affected": affected, "reason": reason, "step": step,
            // A `*` import can be overridden by any later one, so it is not certain.
            "confidence": if reason == "star_import" { "likely" } else { "resolved" },
            "lines": lines,
        })).collect::<Vec<_>>(),
        "not_followed": not_followed,
        "unread_files": unread,
    }))
}

#[cfg(test)]
mod script_tests;
#[cfg(test)]
mod tests {
    use super::*;

    fn graph(change: (&str, &str, &str), files: &[(&str, &str)]) -> Value {
        let files: Vec<Value> = files.iter().map(|(path, source)| json!({"path": path, "source": source})).collect();
        let request = json!({"changes": [{"file": change.0, "name": change.1, "change": change.2}], "files": files});
        impact_graph_impl(&request.to_string()).unwrap()
    }

    /// Each edge as `affected reason lines`.
    pub(super) fn edges(graph: &Value) -> Vec<String> {
        graph["edges"].as_array().unwrap().iter()
            .map(|e| format!("{} {} {}", e["affected"].as_str().unwrap(), e["reason"].as_str().unwrap(), e["lines"]))
            .collect()
    }

    /// Edges in `app.py` for a signature change to `total` in `price.py`.
    fn users(app: &str) -> Vec<String> {
        edges(&graph(("price.py", "total", "signature"), &[("price.py", "def total(rows): ...\n"), ("app.py", app)]))
    }

    #[test]
    fn a_use_is_followed_through_each_way_of_importing() {
        for (app, reason) in [
            ("from price import total\ndef bill():\n    total(1)\n", "import"),
            ("from price import total as t\ndef bill():\n    t(1)\n", "import"),
            ("from price import (  # why\n    total)\ndef bill(): total(1)\n", "import"),
            ("import price\ndef bill():\n    price.total(1)\n", "module_attribute"),
            ("import price as p\ndef bill():\n    p.total(1)\n", "module_attribute"),
            ("def bill():\n    from price import total\n    total(1)\n", "import"),
            ("from price import *\ndef bill():\n    total(1)\n", "star_import"),
            ("try:\n    from price import total\nexcept ImportError:\n    total = None\ndef bill(): total(1)\n", "import"),
        ] {
            let found = users(app);
            assert_eq!(found.len(), 1, "{app}: {found:?}");
            assert!(found[0].starts_with(&format!("app.py::bill {reason} ")), "{app}: {found:?}");
        }
    }

    #[test]
    fn a_use_need_not_be_a_call_and_belongs_to_what_it_affects() {
        assert_eq!(users("from price import total\ndef bill(rows):\n    return map(total, rows)\n"),
            ["app.py::bill import [2]"]);
        assert_eq!(users("from price import total\n@total\ndef bill(): ...\n"), ["app.py::bill import [1]"]);
        assert_eq!(users("from price import total\ndef bill(total=total): return total\n"), ["app.py::bill import [1]"]);
        assert_eq!(users("from price import total\nclass Bill:\n    def add(self):\n        return f'{total(1)}'\n"),
            ["app.py::Bill.add import [3]"]);
        assert_eq!(users("from price import total\nROWS = total(1)\n"), ["app.py:: import [1]"]);
    }

    #[test]
    fn the_same_name_for_something_else_is_not_a_use() {
        for app in [
            "def total(): ...\ndef bill(): total()\n",
            "from other import total\ndef bill(): total()\n",
            "from price import total\ndef bill(total): return total\n",
            "from price import total\ndef bill():\n    for total in []: print(total)\n",
            "from price import total\ndef bill():\n    with open('f') as total: total.read()\n",
            "from price import total\ndef bill(): return [total for total in []]\n",
            "from price import total\ndef bill(): return lambda total: total\n",
            "from price import total\ndef bill(): f(total=1)\n",
            "def bill(cart): return cart.total()\n",
        ] {
            assert_eq!(users(app), Vec::<String>::new(), "{app}");
        }
    }

    #[test]
    fn scoping_follows_python_not_nesting() {
        // A class body is not an enclosing scope for its methods.
        assert_eq!(users("from price import total\nclass Bill:\n    total = 1\n    def add(self): return total(1)\n"),
            ["app.py::Bill.add import [3]"]);
        // A walrus in a comprehension binds in the function around it.
        assert_eq!(users("from price import total\ndef bill():\n    [0 for x in [] if (total := x)]\n    return total\n"),
            Vec::<String>::new());
        assert_eq!(users("from price import total\ndef bill():\n    global total\n    total(1)\n"), ["app.py::bill import [3]"]);
    }

    #[test]
    fn an_alias_made_inside_a_function_is_followed() {
        assert_eq!(users("def bill():\n    from price import total as t\n    return t()\n"), ["app.py::bill import [2]"]);
    }

    #[test]
    fn the_first_iterable_of_a_comprehension_is_read_outside_it() {
        for app in ["return [total for total in total()]", "return {total: 1 for total in total() if total}"] {
            assert_eq!(users(&format!("from price import total\ndef bill():\n    {app}\n")), ["app.py::bill import [2]"], "{app}");
        }
        // Later clauses run inside, where the name is already the loop's own.
        assert_eq!(users("from price import total\ndef bill():\n    return [x for total in [] for x in total()]\n"),
            Vec::<String>::new());
    }

    #[test]
    fn a_star_import_brings_in_only_what_the_module_exports() {
        for (price, name, linked) in [
            ("def total(): ...\n", "total", true),
            ("__all__ = ['total']\ndef total(): ...\n", "total", true),
            ("__all__ = ['_total']\ndef _total(): ...\n", "_total", true),
            ("__all__ = []\ndef total(): ...\n", "total", false),
            ("__all__ = ('other',)\ndef total(): ...\n", "total", false),
            ("def _total(): ...\n", "_total", false),
            // Built at run time, so it may well be listed.
            ("__all__ = []\n__all__ += names()\ndef total(): ...\n", "total", true),
            ("__all__ = []\n__all__.append('total')\ndef total(): ...\n", "total", true),
        ] {
            let app = format!("from price import *\ndef bill(): {name}()\n");
            let found = edges(&graph(("price.py", name, "signature"), &[("price.py", price), ("app.py", &app)]));
            assert_eq!(!found.is_empty(), linked, "{price}: {found:?}");
        }
    }

    #[test]
    fn a_place_that_only_shares_the_name_is_counted_not_linked() {
        let found = graph(("price.py", "total", "signature"),
            &[("price.py", "def total(rows): ...\n"), ("app.py", "def bill(cart): return cart.total()\n")]);
        assert_eq!(edges(&found), Vec::<String>::new());
        assert_eq!(found["nodes"][0]["name_only_matches"], 1, "{found:#}");
        assert_eq!(found["status"], "complete");
    }

    const SHOP: &str = "class Base:\n    def add(self, x): ...\nclass Cart(Base):\n    def total(self): ...\n    def next(self) -> 'Cart': ...\n";

    /// Edges in `app.py` for a change to something in `shop.py`.
    fn shop(name: &str, app: &str) -> Vec<String> {
        edges(&graph(("shop.py", name, "signature"), &[("shop.py", SHOP), ("app.py", app)]))
    }

    #[test]
    fn a_method_is_followed_when_the_source_states_the_class() {
        for app in [
            "from shop import Cart\ndef bill():\n    c = Cart()\n    c.total()\n",
            "from shop import Cart\ndef bill(c: Cart):\n\n    c.total()\n",
            "from shop import Cart\ndef bill(c: 'Cart'):\n\n    c.total()\n",
            "from shop import Cart\ndef bill(c: Cart | None = None):\n\n    c.total()\n",
            "import shop\ndef bill(c: Optional[shop.Cart]):\n\n    c.total()\n",
            "import shop\ndef bill():\n    c: shop.Cart = load()\n    c.total()\n",
            "from shop import Cart as C\ndef bill():\n\n    C().total()\n",
            "from shop import Cart\ndef bill(c):\n\n    Cart.total(c)\n",
            "from shop import Cart\nc = Cart()\ndef bill():\n    c.total()\n",
            "from shop import Cart\ndef bill(c: Cart):\n\n    total = c.total\n",
            "from shop import Cart\ndef bill():\n    c = Cart(); c = c.next()\n    c.total()\n",
            "from shop import Cart\ndef bill(cs: list[Cart]):\n    for c in cs:\n        c.total()\n",
            "from shop import Cart\ndef bill(cs: t.Iterable['Cart']):\n\n    [c.total() for c in cs]\n",
            "from shop import Cart\ndef bill(cs: dict[str, Cart]):\n    for c in cs.values():\n        c.total()\n",
            "from shop import Cart\ndef bill(cs: Dict[str, Cart]):\n\n    cs['a'].total()\n",
            "from shop import Cart\ndef bill(cs: tuple[Cart, ...]):\n    for c in cs[1:]:\n        c.total()\n",
            "from shop import Cart\ndef bill(c: list[Cart]):\n\n    [c.total() for c in c]\n",
            "from shop import Cart\ndef new() -> list[Cart]: ...\ndef bill():\n    [c.total() for c in new()]\n",
            "from shop import Cart\ndef bill(c: Cart | None):\n    d = c or Cart()\n    d.total()\n",
            "from shop import Cart\ndef bill(c: Cart, x):\n    d = c if x else None\n    d.total()\n",
            "from shop import Cart\ndef new() -> Cart: ...\ndef bill():\n    new().total()\n",
        ] {
            assert_eq!(shop("Cart.total", app), ["app.py::bill method [3]"], "{app}");
        }
        // Giving it a second name is a use, and so is each use of that name.
        for name in ["total", "run"] {
            let app = format!("from shop import Cart\n{name} = Cart.total\ndef bill(c): {name}(c)\n");
            assert_eq!(shop("Cart.total", &app), ["app.py:: method [1]", "app.py::bill method [2]"]);
        }
        assert_eq!(shop("Cart.total", "from shop import Cart\nclass Bill:\n    def __init__(self, c: Cart): self.run = c.total\n    def go(self): self.run()\n"),
            ["app.py::Bill.__init__ method [2]", "app.py::Bill.go method [3]"]);
    }

    #[test]
    fn bases_are_searched_in_the_order_python_uses() {
        let source = "class A:\n    def total(self): ...\nclass B(A): ...\nclass C(A):\n    def total(self): ...\nclass D(B, C): ...\n";
        let users = |name: &str| edges(&graph(("shop.py", name, "signature"),
            &[("shop.py", source), ("app.py", "from shop import D\ndef bill(): return D().total()\n")]));
        assert_eq!(users("C.total"), ["app.py::bill method [1]"]);
        assert_eq!(users("A.total"), Vec::<String>::new());
    }

    #[test]
    fn a_method_is_followed_through_self_attributes_and_inheritance() {
        assert_eq!(shop("Base.add", "from shop import Cart\ndef bill(c: Cart): c.add(1)\n"), ["app.py::bill method [1]"]);
        assert_eq!(shop("Base.add", "from shop import Cart\nclass Mine(Cart):\n    def add(self, x): super().add(x)\n    def two(self): self.add(2)\n"),
            ["app.py::Mine.add method [2]"]);
        assert_eq!(shop("Base.add", "from shop import Cart\nclass Mine(Cart):\n    def two(self):\n        def later(): self.add(2)\n"),
            ["app.py::Mine.two.later method [3]"]);
        assert_eq!(shop("Base.add", "from shop import Cart\nclass Mine(Cart):\n    @classmethod\n    def two(cls): cls().add(2)\n"),
            ["app.py::Mine.two method [3]"]);
        assert_eq!(shop("Cart.total", "from shop import Cart\nclass Bill:\n    def __init__(self, c: Cart):\n        self.c = c\n    def sum(self): self.c.total()\n"),
            ["app.py::Bill.sum method [4]"]);
        // `c` is what the property returned, so only the first line uses the property.
        assert_eq!(edges(&graph(("app.py", "Bill.c", "signature"), &[("app.py",
            "class Bill:\n    @property\n    def c(self): ...\n    def sum(self):\n        c = self.c\n        return c, c.x\n")])),
            ["app.py::Bill.sum method [4]"]);
        assert_eq!(shop("Cart.total", "from shop import Cart\nclass Bill:\n    @property\n    def c(self) -> Cart: ...\n    def sum(self): self.c.total()\n"),
            ["app.py::Bill.sum method [4]"]);
    }

    #[test]
    fn the_same_method_name_on_something_else_is_not_a_use() {
        for app in [
            "def bill(c): c.total()\n",
            "class Cart:\n    def total(self): ...\ndef bill(): Cart().total()\n",
            "from shop import Cart\ndef bill(c: Cart):\n    c.items.total()\n",
            "from shop import Cart\nclass Mine(Cart):\n    def total(self): ...\ndef bill(m: Mine): m.total()\n",
            "from shop import Cart\ndef bill():\n    c = Cart()\n    c = other()\n    c.total()\n",
            "from shop import Cart\nasync def new() -> Cart: ...\ndef bill(): new().total()\n",
            "from shop import Cart\nclass Mine(Cart):\n    @staticmethod\n    def of(c): c.total()\n",
            "from shop import Cart\ndef bill(cs: list[Cart]): cs.total()\n",
            "from shop import Cart\ndef bill(cs: dict[Cart, int]):\n    for c in cs.values(): c.total()\n",
            "from shop import Cart\ndef bill(cs: dict[str, Cart]):\n    for c in cs: c.total()\n",
            "from shop import Cart\ndef bill():\n    c = Cart()\n    for c in c.children: c.total()\n",
            "from shop import Cart\ndef bill():\n    c = Cart()\n    c = c.owner()\n    c.total()\n",
            "from shop import Cart\ndef bill(cs: tuple[Cart, int]):\n    for c in cs: c.total()\n",
            "from shop import Cart\ndef bill(c: Cart, x):\n    d = x or c\n    d.total()\n",
            "from shop import Cart\ndef bill(c: Cart, x):\n    d = x and c\n    d.total()\n",
        ] {
            assert_eq!(shop("Cart.total", app), Vec::<String>::new(), "{app}");
        }
    }

    #[test]
    fn a_constructor_is_used_where_its_class_is_called() {
        let source = "class Base:\n    def __init__(self, x): ...\nclass Cart(Base): ...\nclass Own(Base):\n    def __init__(self): ...\n";
        let app = "from shop import Cart as C, Own\ndef bill(): return C(1)\ndef own(): return Own()\n\
            def check(x: C): return isinstance(x, C)\nclass Mine(C):\n    def __init__(self): super().__init__(1)\n    @classmethod\n    def two(cls): return Mine\n\
            Factory = C\ndef make(): return Factory(2)\n";
        assert_eq!(edges(&graph(("shop.py", "Base.__init__", "signature"), &[("shop.py", source), ("app.py", app)])),
            ["app.py::Mine.__init__ method [5]", "app.py::bill constructor [1]", "app.py::make constructor [9]"]);
    }

    #[test]
    fn a_class_or_method_that_is_gone_breaks_its_users() {
        let app = "from shop import Cart\ndef bill(c: Cart): c.total()\n";
        assert_eq!(edges(&graph(("shop.py", "Cart", "deleted"), &[("shop.py", ""), ("app.py", app)])),
            ["app.py:: import_statement [0]", "app.py::bill import [1]"]);
        assert_eq!(edges(&graph(("shop.py", "Cart.total", "deleted"), &[("shop.py", "class Cart: ...\n"), ("app.py", app)])),
            ["app.py::bill method [1]"]);
        // Moved to a base class, so every use still works.
        let moved = "class Base:\n    def total(self): ...\nclass Cart(Base): ...\n";
        assert_eq!(edges(&graph(("shop.py", "Cart.total", "deleted"), &[("shop.py", moved), ("app.py", app)])), Vec::<String>::new());
    }

    #[test]
    fn code_that_assigns_in_circles_ends() {
        let mut app = "from shop import Cart\nx0 = Cart()\n".to_owned();
        for n in 0..60 {
            app += &format!("x{0} = x{n}\nx{0} = x{n}.next()\nx{n} = x{0}\n", n + 1);
        }
        app += "class A(B): ...\nclass B(A): ...\ndef bill(): return x60.total(), A().total()\n";
        shop("Cart.total", &app);
    }

    #[test]
    fn methods_are_followed_to_the_depth_asked_for() {
        let files = json!([{"path": "shop.py", "source": SHOP},
            {"path": "app.py", "source": "from shop import Cart\nclass Bill:\n    def sum(self): return Cart().total()\n    def __len__(self): return self.sum()\ndef send(): return Bill().sum()\n"}]);
        let found = impact_graph_impl(&json!({"changes": [{"file": "shop.py", "name": "Cart.total", "change": "signature"}],
            "files": files, "depth": 3}).to_string()).unwrap();
        assert_eq!(edges(&found), ["app.py::Bill.sum method [2]", "app.py::Bill.__len__ method [3]", "app.py::send method [4]"]);
        assert_eq!(found["not_followed"], json!([{"file": "app.py", "name": "Bill.__len__", "reason": "special_method"}]));
    }

    #[test]
    fn re_exports_and_renaming_on_the_way_are_followed() {
        let found = graph(("src/shop/price.py", "total", "signature"), &[
            ("src/shop/__init__.py", "from .price import total as grand_total\n"),
            ("src/shop/price.py", "def total(rows): ...\n"),
            ("src/shop/ui/__init__.py", ""),
            ("src/shop/ui/page.py", "from .. import grand_total\ndef page(): grand_total(1)\n"),
            ("tests/test_shop.py", "import shop.price\nfrom shop import grand_total as g\ndef test(): g(1); shop.price.total(1)\n"),
        ]);
        assert_eq!(edges(&found), ["src/shop/ui/page.py::page import [1]", "tests/test_shop.py::test import [2]",
            "tests/test_shop.py::test module_attribute [2]"]);
    }

    #[test]
    fn a_deleted_function_also_breaks_its_imports_and_exports() {
        let found = graph(("price.py", "total", "deleted"), &[("price.py", "__all__ = ['total']\n"),
            ("app.py", "from price import total\ndef bill(): total(1)\n")]);
        assert_eq!(edges(&found), ["app.py:: import_statement [0]", "app.py::bill import [1]",
            "price.py:: exported_name [0]"]);
        assert_eq!(found["nodes"][3]["start_line"], Value::Null, "{found:#}");
        // The whole file is gone.
        let found = graph(("price.py", "total", "deleted"), &[("price.py", ""), ("app.py", "from price import total\n")]);
        assert_eq!(edges(&found), ["app.py:: import_statement [0]"]);
    }

    #[test]
    fn a_function_that_moved_but_is_still_importable_affects_nobody() {
        let found = graph(("price.py", "total", "deleted"), &[("price.py", "from sums import total\n"),
            ("sums.py", "def total(rows): ...\n"), ("app.py", "from price import total\ndef bill(): total(1)\n")]);
        assert_eq!(edges(&found), Vec::<String>::new());
    }

    fn steps(depth: usize, files: &[(&str, &str)]) -> Value {
        let files: Vec<Value> = files.iter().map(|(path, source)| json!({"path": path, "source": source})).collect();
        impact_graph_impl(&json!({"changes": [{"file": "price.py", "name": "total", "change": "signature"}],
            "files": files, "depth": depth}).to_string()).unwrap()
    }

    #[test]
    fn users_of_users_are_followed_to_the_depth_asked_for() {
        let files = [
            ("price.py", "def total(x): ...\n"),
            // An alias on the way, and a loop back.
            ("bill.py", "from price import total\ndef bill(): return total(1)\ndef again(): return report()\n"),
            ("report.py", "from bill import bill as make\ndef report(): return make()\n"),
            ("app.py", "import report\nclass App:\n    def run(self): return report.report()\n"),
            ("cli.py", "from app import App\nApp().run()\n"),
            ("web.py", "from app import App\ndef serve():\n    def inner(): App().run()\n    return inner\n"),
        ];
        let links = |found: &Value| -> Vec<String> {
            found["edges"].as_array().unwrap().iter().map(|e| format!("{} {} <- {}", e["step"],
                e["used"].as_str().unwrap(), e["affected"].as_str().unwrap())).collect()
        };
        let direct = steps(1, &files);
        assert_eq!(links(&direct), ["1 price.py::total <- bill.py::bill"]);
        assert_eq!((&direct["depth"], &direct["status"]), (&json!(1), &json!("complete")));
        assert_eq!(links(&steps(2, &files)).len(), 2);
        let all = steps(9, &files);
        assert_eq!(links(&all), ["1 price.py::total <- bill.py::bill", "2 bill.py::bill <- report.py::report",
            "3 report.py::report <- app.py::App.run", "4 app.py::App.run <- cli.py::", "4 app.py::App.run <- web.py::serve.inner"], "{all:#}");
        // The way on from a nested function is not known, which is said, not left to look like the end.
        assert_eq!(all["not_followed"],
            json!([{"file": "web.py", "name": "serve.inner", "reason": "affected_class_or_nested_function"}]));
        assert_eq!(all["status"], "partial");
    }

    #[test]
    fn a_circle_of_users_ends_and_changed_functions_are_followed_once() {
        let found = steps(20, &[("price.py", "def total(x): return a()\ndef a(): return b()\ndef b(): return total(1)\n")]);
        let links: Vec<String> = found["edges"].as_array().unwrap().iter().map(|e| format!("{} {} <- {}", e["step"],
            e["used"].as_str().unwrap(), e["affected"].as_str().unwrap())).collect();
        assert_eq!(links, ["1 price.py::total <- price.py::b", "2 price.py::b <- price.py::a", "3 price.py::a <- price.py::total"]);
        assert!(impact_graph_impl(r#"{"changes":[],"files":[],"depth":0}"#).is_err());
        assert!(impact_graph_impl(r#"{"changes":[],"files":[],"depth":21}"#).is_err());
    }

    #[test]
    fn calling_itself_is_not_impact() {
        assert_eq!(edges(&graph(("a.py", "f", "signature"), &[("a.py", "def f(): f()\ndef g(): f()\n")])),
            ["a.py::g same_file [1]"]);
    }

    #[test]
    fn import_cycles_end() {
        let found = graph(("c.py", "total", "signature"), &[("a.py", "from b import *\nfrom b import total\ntotal()\n"),
            ("b.py", "from a import *\nfrom a import total\ntotal()\n"), ("c.py", "def total(): ...\n")]);
        assert_eq!(edges(&found), Vec::<String>::new());
    }

    #[test]
    fn the_uses_of_code_that_did_not_change_are_found() {
        let dir = std::env::temp_dir().join(format!("idf_uses_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        for (path, source) in [
            ("cart.py", "class Cart:\n    def add(self, row):\n        pass\n\ndef total():\n    pass\n"),
            ("pkg.py", "from cart import total, Cart as Basket\n"),
            ("app.py", "from pkg import total, Basket\n\ndef run():\n    basket = Basket()\n    basket.add(1)\n    return total()\n"),
            ("other.py", "def total():\n    pass\n\ntotal()\n"),
            ("cart.ts", "export default class Cart { add(row: number) {} }\nexport { total as sum };\nfunction total() {}\n"),
            ("app.ts", "import Basket, { sum } from './cart';\nexport function run() {\n  new Basket().add(1);\n  return sum();\n}\n"),
        ] {
            std::fs::write(dir.join(path), source).unwrap();
        }
        git(&dir, &["init", "-q"]);
        let uses = |file: &str, name: &str| -> Vec<String> {
            let graph = symbol_uses_impl(dir.to_str().unwrap(), file, name, 1).unwrap();
            graph["edges"].as_array().unwrap().iter()
                .map(|e| format!("{} {}", e["affected"].as_str().unwrap(), e["lines"])).collect()
        };
        assert_eq!(uses("cart.py", "total"), ["app.py:: [0]", "app.py::run [5]", "pkg.py:: [0]"]);
        assert_eq!(uses("./cart.py", "Cart"), ["app.py:: [0]", "app.py::run [3]", "pkg.py:: [0]"]);
        assert_eq!(uses("cart.py", "Cart.add"), ["app.py::run [4]"]);
        assert_eq!(uses("cart.py", "add"), uses("cart.py", "Cart.add"));
        assert_eq!(uses("cart.ts", "total"), ["app.ts:: [0]", "app.ts::run [3]", "cart.ts:: [1]"]);
        assert_eq!(uses("cart.ts", "Cart"), ["app.ts:: [0]", "app.ts::run [2]"]);
        assert_eq!(uses("cart.ts", "add"), ["app.ts::run [2]"]);
        for (file, name, says) in [("cart.py", "nope", "It has: Cart, Cart.add, total."), ("gone.py", "f", "no file"), ("a.go", "f", "not Python")] {
            let error = symbol_uses_impl(dir.to_str().unwrap(), file, name, 1).unwrap_err();
            assert!(error.contains(says), "{error}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    fn git(dir: &std::path::Path, args: &[&str]) {
        let done = Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
            .args(args).output().expect("git");
        assert!(done.status.success(), "{args:?}: {}", String::from_utf8_lossy(&done.stderr));
    }

    /// Commit `before`, then put `after` in the working tree (`None` removes a file).
    /// The impact of an uncommitted change.
    pub(super) fn git_review(before: &[(&str, &str)], after: &[(&str, Option<&str>)]) -> Value {
        let dir = repository(before, after);
        let found = impact_review_impl(dir.to_str().unwrap(), "HEAD", "", 1).unwrap();
        fs::remove_dir_all(dir).unwrap();
        found
    }

    fn repository(before: &[(&str, &str)], after: &[(&str, Option<&str>)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("idf_impact_{}", uuid::Uuid::new_v4()));
        let write = |path: &str, source: &str| {
            fs::create_dir_all(dir.join(path).parent().unwrap()).unwrap();
            fs::write(dir.join(path), source).unwrap();
        };
        fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q"]);
        before.iter().for_each(|(path, source)| write(path, source));
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", "before"]);
        for (path, source) in after {
            match source {
                Some(source) => write(path, source),
                None => fs::remove_file(dir.join(path)).unwrap(),
            }
        }
        dir
    }

    #[test]
    fn a_git_change_is_turned_into_starting_points() {
        let price = "def total(rows):\n    kept = [r for r in rows if r]\n    return sum(kept)\n\
            def tax(x): return x\ndef old(): return 1\ndef same(a: int): return a\nclass Cart:\n    def add(self): ...\n";
        let after = "def grand_total(rows):\n    kept = [r for r in rows if r]\n    return sum(kept)\n\
            def tax(x, rate): return x\ndef same(a: str): return a + a\nclass Cart:\n    def add(self, n): ...\n";
        let app = "from price import total, tax, old, same\ndef bill(): return total([]), tax(1), old(), same(1)\n";
        let dir = repository(&[("price.py", price), ("app.py", app), ("a.go", "1")],
            &[("price.py", Some(after)), ("a.go", Some("2"))]);
        let path = dir.to_str().unwrap();
        let check = |found: &Value| {
            let changed: Vec<String> = found["nodes"].as_array().unwrap().iter().filter(|n| !n["change"].is_null())
                .map(|n| format!("{} {} {}", n["name"].as_str().unwrap(), n["change"].as_str().unwrap(), n["now"])).collect();
            assert_eq!(changed, ["Cart.add signature null", "old deleted null", "tax signature null",
                "total renamed {\"file\":\"price.py\",\"name\":\"grand_total\"}"], "{found:#}");
            assert_eq!(edges(found).iter().filter(|e| e.starts_with("app.py::bill import")).count(), 3);
            assert_eq!(found["not_followed"], json!([]));
            assert_eq!(found["other_languages"], json!(["a.go"]));
            assert_eq!(found["status"], "complete");
        };
        check(&impact_review_impl(path, "HEAD", "", 1).unwrap());
        git(&dir, &["add", "."]);
        check(&impact_review_impl(path, "HEAD", ":staged", 1).unwrap());
        git(&dir, &["commit", "-qm", "after"]);
        check(&impact_review_impl(path, "HEAD~1", "HEAD", 1).unwrap());
        assert_eq!(impact_review_impl(path, "HEAD", "", 1).unwrap()["edges"], json!([]));
        assert!(impact_review_impl(path, "nowhere", "", 1).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_git_change_to_classes_and_methods_is_followed() {
        let body = "        kept = [r for r in self.rows if r]\n        return sum(kept)\n";
        let before = format!("class Cart:\n    def total(self):\n{body}    def old(self): ...\n    def tax(self, x): ...\nclass Gone:\n    def m(self): ...\n");
        let after = format!("class Cart:\n    def grand_total(self):\n{body}    def tax(self, x, rate): ...\n");
        let app = "from shop import Cart, Gone\ndef bill(c: Cart): return c.total(), c.old(), c.tax(1), Gone().m()\n";
        let dir = repository(&[("shop.py", &before), ("app.py", app)], &[("shop.py", Some(&after))]);
        let found = impact_review_impl(dir.to_str().unwrap(), "HEAD", "", 1).unwrap();
        let changed: Vec<String> = found["nodes"].as_array().unwrap().iter().filter(|n| !n["change"].is_null())
            .map(|n| format!("{} {} {} {}", n["kind"].as_str().unwrap(), n["name"].as_str().unwrap(), n["change"].as_str().unwrap(), n["now"]["name"])).collect();
        assert_eq!(changed, ["method Cart.old deleted null", "method Cart.tax signature null",
            "method Cart.total renamed \"Cart.grand_total\"", "class Gone deleted null"], "{found:#}");
        assert_eq!(edges(&found), ["app.py::bill method [1]", "app.py::bill method [1]", "app.py::bill method [1]",
            "app.py:: import_statement [0]", "app.py::bill import [1]"]);
        assert_eq!(found["status"], "complete");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn moving_a_file_breaks_what_imported_it() {
        let source = "def total(rows):\n    return sum(rows)\n";
        let dir = repository(&[("price.py", source), ("app.py", "from price import total\n")],
            &[("price.py", None), ("sums.py", Some(source))]);
        git(&dir, &["add", "."]);
        let found = impact_review_impl(dir.to_str().unwrap(), "HEAD", ":staged", 1).unwrap();
        assert_eq!(edges(&found), ["app.py:: import_statement [0]"]);
        assert_eq!(found["nodes"][1]["now"], json!({"file": "sums.py", "name": "total"}), "{found:#}");
        // Left behind for compatibility, so nothing breaks.
        fs::write(dir.join("price.py"), "from sums import *\n").unwrap();
        git(&dir, &["add", "."]);
        assert_eq!(impact_review_impl(dir.to_str().unwrap(), "HEAD", ":staged", 1).unwrap()["edges"], json!([]));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_that_does_not_parse_has_no_deleted_functions() {
        let dir = repository(&[("price.py", "def total(): ...\n"), ("app.py", "from price import total\n")],
            &[("price.py", Some("def total(: ...\n"))]);
        let found = impact_review_impl(dir.to_str().unwrap(), "HEAD", "", 1).unwrap();
        assert_eq!(found["edges"], json!([]));
        assert_eq!(found["unread_files"], json!([{"path": "price.py", "code": "syntax_error"}]));
        assert_eq!(found["status"], "partial");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn deeply_nested_code_is_read_from_a_thread_with_little_stack() {
        let nested = format!("from price import total\nx = {}total(1){}\n", "(".repeat(380), ")".repeat(380));
        let found = std::thread::Builder::new().stack_size(256 * 1024).spawn(move || users(&nested)).unwrap().join().unwrap();
        assert_eq!(found, ["app.py:: import [1]"]);
    }

    #[test]
    fn what_could_not_be_read_or_followed_is_reported() {
        let deep = format!("from price import total\nx = {}1{}\n", "(".repeat(2_000), ")".repeat(2_000));
        let request = json!({"changes": [
            {"file": "price.py", "name": "total", "change": "signature"},
            {"file": "price.py", "name": "Cart.add", "change": "deleted"},
            {"file": "price.go", "name": "total", "change": "deleted"},
            {"file": "gone.py", "name": "f", "change": "deleted"},
        ], "files": [{"path": "price.py", "source": "def total(): ...\n"}, {"path": "locked.py", "source": null},
            {"path": "deep.py", "source": deep}, {"path": "broken.py", "source": "from price import total\ndef (:\n"},
            {"path": "unrelated.py", "source": "def (:\n"}, {"path": "notes.md", "source": "total"}]});
        let found = impact_graph_impl(&request.to_string()).unwrap();
        assert_eq!(found["status"], "partial");
        assert_eq!(found["unread_files"], json!([{"path": "locked.py", "code": "unreadable"},
            {"path": "deep.py", "code": "nesting_limit"}, {"path": "broken.py", "code": "syntax_error"}]));
        let reasons: Vec<&Value> = found["not_followed"].as_array().unwrap().iter().map(|n| &n["reason"]).collect();
        assert_eq!(reasons, ["unknown_class", "unsupported_language", "file_not_sent"]);
        assert!(impact_graph_impl("{}").is_err());
    }
}
