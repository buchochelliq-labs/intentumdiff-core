//! A file that the parser could only read in part: review the rest, and mark the unread parts.
//!
//! A parser puts text that its grammar does not know in an `ERROR` node. [`split`] cuts those nodes
//! from the tree and blanks their text in the source, so every position stays what it was, and the
//! ordinary review runs on what is left. What a parser did read whole inside such a node, such as a
//! function in a file with an unknown macro at its top, stays. An error can also shift how the parser reads the text after
//! it, so that review is not believed on its own. [`finish`] holds it against the text of the file:
//!
//! * a difference in an unread part is always reported, with its lines;
//! * a difference in words that no change points at is reported as text;
//! * a change that points only at text which is the same on both sides is dropped: the parser read
//!   the same text in two ways, and nothing was edited there.
//!
//! The result never says "equivalent" or "style only". After an open quote or comment, what the
//! parser took for a comment can be code, so nothing here would prove it.
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// `metadata.review_status` of a file of which some parts could not be read.
pub(crate) const PARTIALLY_REVIEWED: &str = "partially_reviewed";
/// `incomplete.reason` of such a file.
pub(crate) const REASON_UNREAD_PARTS: &str = "unread_parts";
/// The file is refused when more than one part in this many of its text is unread.
const MOST_UNREAD: usize = 4;
/// What is smaller than this inside an error is a loose piece of it.
pub(crate) const WHOLE_LINES: u64 = 3;
/// How many places a message names before it only counts them.
const NAMED_PLACES: usize = 5;
/// The most characters of the source that a node of an unread part quotes.
const LABEL: usize = 160;
/// Line tables larger than this are not compared cell by cell.
const MAX_CELLS: usize = 4_000_000;

type Span = (usize, usize);

/// One version of a file, without its unread parts.
pub(crate) struct Side {
    pub tree: Value,
    pub source: String,
    unread: Vec<Span>,
}

pub(crate) fn is_partial(diff: &Value) -> bool {
    diff["metadata"]["review_status"] == PARTIALLY_REVIEWED
}

fn is_unread(node: &Value) -> bool {
    node["node_type"] == "ERROR" || node["type"] == "ERROR" || node["is_error"] == true || node["is_missing"] == true
}

/// A construct of [`WHOLE_LINES`] or more, which the parser finished although an error is around it.
fn is_whole(node: &Value) -> bool {
    let line = |key: &str| node["position"][key].as_u64().unwrap_or(0);
    !is_unread(node) && children(node).next().is_some() && line("end_line") + 1 >= line("start_line") + WHOLE_LINES
}

/// The whole constructs in an error, and in the errors directly inside it.
fn read_inside(error: &Value) -> Vec<&Value> {
    children(error).flat_map(|child| {
        if is_unread(child) { read_inside(child) } else if is_whole(child) { vec![child] } else { Vec::new() }
    }).collect()
}

fn children(node: &Value) -> impl Iterator<Item = &Value> {
    node["children"].as_array().into_iter().flatten()
}

fn line_starts(source: &str) -> Vec<usize> {
    std::iter::once(0).chain(source.match_indices('\n').map(|(at, _)| at + 1)).collect()
}

/// `None` when the position is not in the source.
fn span_of(node: &Value, source: &str, lines: &[usize]) -> Option<Span> {
    let at = |line: &str, col: &str| {
        let position = &node["position"];
        let line = usize::try_from(position[line].as_u64()?).ok()?;
        let offset = *lines.get(line)? + usize::try_from(position[col].as_u64()?).ok()?;
        let end = lines.get(line + 1).copied().unwrap_or(source.len());
        (offset <= end && source.is_char_boundary(offset)).then_some(offset)
    };
    let span = (at("start_line", "start_col")?, at("end_line", "end_col")?);
    (span.0 <= span.1).then_some(span)
}

/// Without the blanks at its ends.
fn trimmed(source: &str, (start, end): Span) -> Span {
    let text = &source[start..end];
    let start = start + (text.len() - text.trim_start().len());
    (start, start + text.trim().len())
}

/// Cuts the unread parts from one version. `None` when the rest cannot be trusted: too much of the
/// file is unread, nothing is left, or the parser does not say where an unread part is.
fn split(tree: &Value, source: &str, language: &str) -> Option<Side> {
    /// The text of each error that is in no whole construct.
    fn collect(node: &Value, source: &str, lines: &[usize], out: &mut Vec<Span>) -> Option<()> {
        if !is_unread(node) {
            return children(node).try_for_each(|child| collect(child, source, lines, out));
        }
        let (start, end) = span_of(node, source, lines)?;
        let (mut at, before) = (start, out.len());
        for child in read_inside(node) {
            let (from, to) = span_of(child, source, lines)?;
            if from < at || to > end { continue; }
            out.extend(Some(trimmed(source, (at, from))).filter(|part| part.0 < part.1));
            collect(child, source, lines, out)?;
            at = to;
        }
        out.extend(Some(trimmed(source, (at, end))).filter(|part| part.0 < part.1 || out.len() == before));
        Some(())
    }
    /// Whether anything in the node was cut. Its hash covers what was cut, so it gets another one.
    fn cut(node: &mut Value, source: &str, lines: &[usize], unread: &[Span]) -> bool {
        let root = is_unread(node);
        let Some(all) = node["children"].as_array_mut() else { return false };
        let mut changed = root;
        let mut kept = Vec::with_capacity(all.len());
        for child in std::mem::take(all) {
            let read = if is_unread(&child) {
                changed = true;
                read_inside(&child).into_iter().cloned().collect()
            } else if root && !is_whole(&child) { Vec::new() } else { vec![child] };
            for child in read {
                let span = span_of(&child, source, lines).map(|span| trimmed(source, span));
                let inside = span.is_some_and(|(start, end)| {
                    start < end && unread.iter().any(|part| part.0 <= start && end <= part.1)
                });
                changed |= inside;
                if !inside { kept.push(child); }
            }
        }
        for child in &mut kept {
            changed |= cut(child, source, lines, unread);
        }
        node["children"] = json!(kept);
        if changed {
            let mut hasher = Sha256::new();
            hasher.update(node["node_type"].as_str().unwrap_or(""));
            hasher.update(b"\0");
            hasher.update(node["label"].as_str().unwrap_or(""));
            for child in children(node) {
                hasher.update(b"\0");
                hasher.update(child["structural_hash"].as_str().unwrap_or(""));
            }
            node["structural_hash"] = json!(hex::encode(hasher.finalize()));
        }
        changed
    }
    let lines = line_starts(source);
    let mut unread = Vec::new();
    collect(tree, source, &lines, &mut unread)?;
    if tree.is_object() {
        let found = crate::source_fallback::native_error_spans(source, language);
        unread.extend(found.into_iter().map(|span| trimmed(source, span)));
    }
    unread.sort_unstable();
    unread.dedup();
    // One part inside another says nothing more.
    let mut parts: Vec<Span> = Vec::new();
    for part in unread {
        match parts.last_mut() {
            Some(last) if part.0 < last.1 => last.1 = last.1.max(part.1),
            _ => parts.push(part),
        }
    }
    let mut blanked = source.as_bytes().to_vec();
    for &(start, end) in &parts {
        blanked[start..end].iter_mut().filter(|byte| !matches!(byte, b'\n' | b'\r')).for_each(|byte| *byte = b' ');
    }
    let blanked = String::from_utf8(blanked).ok()?;
    let size = |text: &str| text.split_whitespace().map(str::len).sum::<usize>();
    let (all, read) = (size(source), size(&blanked));
    if (all - read) * MOST_UNREAD > all {
        return None;
    }
    let mut tree = tree.clone();
    cut(&mut tree, source, &lines, &parts);
    if !parts.is_empty() && children(&tree).next().is_none() {
        return None;
    }
    Some(Side { tree, source: blanked, unread: parts })
}

/// Both versions without their unread parts. `None` when there are none, or when the file has to be
/// refused.
pub(crate) fn prepare(old_tree: &Value, new_tree: &Value, old: &str, new: &str, language: &str) -> Option<(Side, Side)> {
    let mut sides = (split(old_tree, old, language)?, split(new_tree, new, language)?);
    // A root that is an error itself holds a file like the other one.
    let kind = [&sides.0.tree, &sides.1.tree].into_iter().find(|tree| tree.is_object() && !is_unread(tree))
        .map_or(json!("source_file"), |tree| tree["node_type"].clone());
    for tree in [&mut sides.0.tree, &mut sides.1.tree].into_iter().filter(|tree| is_unread(tree)) {
        for key in ["is_error", "is_missing", "type"] {
            tree.as_object_mut().map(|tree| tree.remove(key));
        }
        tree["node_type"] = kind.clone();
        tree["label"] = kind.clone();
    }
    (!sides.0.unread.is_empty() || !sides.1.unread.is_empty()).then_some(sides)
}

/// The finalized review of the readable rest, in the form of `finalize_review`.
pub(crate) fn finalize(old_tree: &str, new_tree: &str, old: &str, new: &str, language: &str, config: &str)
    -> Result<Option<String>, String> {
    let tree = |text: &str| serde_json::from_str::<Value>(text).map_err(|e| format!("tree: {e}"));
    let Some((a, b)) = prepare(&tree(old_tree)?, &tree(new_tree)?, old, new, language) else { return Ok(None) };
    let mut config: Value = if config.trim().is_empty() { json!({}) } else {
        serde_json::from_str(config).map_err(|e| format!("config: {e}"))?
    };
    // The unread parts are out of the trees, so there is nothing left to fall back for.
    config["fallback_to_token_diff"] = json!(false);
    let raw = crate::finalize_review_impl(&a.tree.to_string(), &b.tree.to_string(), &a.source, &b.source,
        language, &config.to_string())?;
    let mut review: Value = serde_json::from_str(&raw).map_err(|e| format!("finalize json: {e}"))?;
    if review["used"] != true {
        return Ok(None);
    }
    review["is_style_only"] = json!(false);
    review["completeness"] = json!(crate::completeness::INCOMPLETE);
    Ok(Some(review.to_string()))
}

/// One place where the lines of the two versions differ.
struct Hunk {
    old: Range<usize>,
    new: Range<usize>,
}

/// Equal items, in the order of both lists.
fn pairs<T: AsRef<str>>(a: &[T], b: &[T]) -> Vec<(usize, usize)> {
    let (a, b): (Vec<&str>, Vec<&str>) = (a.iter().map(AsRef::as_ref).collect(), b.iter().map(AsRef::as_ref).collect());
    let (n, m) = (a.len(), b.len());
    if n.saturating_mul(m) <= MAX_CELLS {
        let mut best = vec![0u32; (n + 1) * (m + 1)];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                best[i * (m + 1) + j] = if a[i] == b[j] { best[(i + 1) * (m + 1) + j + 1] + 1 }
                    else { best[(i + 1) * (m + 1) + j].max(best[i * (m + 1) + j + 1]) };
            }
        }
        let (mut i, mut j, mut out) = (0, 0, Vec::new());
        while i < n && j < m {
            if a[i] == b[j] {
                out.push((i, j));
                (i, j) = (i + 1, j + 1);
            } else if best[(i + 1) * (m + 1) + j] >= best[i * (m + 1) + j + 1] { i += 1 } else { j += 1 }
        }
        return out;
    }
    let mut seen: HashMap<&str, (usize, usize, usize, usize)> = HashMap::new();
    for (i, line) in a.iter().enumerate() {
        let entry = seen.entry(line).or_default();
        (entry.0, entry.1) = (entry.0 + 1, i);
    }
    for (j, line) in b.iter().enumerate() {
        let entry = seen.entry(line).or_default();
        (entry.2, entry.3) = (entry.2 + 1, j);
    }
    let mut once: Vec<_> = seen.values().filter(|e| e.0 == 1 && e.2 == 1).map(|e| (e.1, e.3)).collect();
    once.sort_unstable();
    // The longest run of them that keeps its order.
    let (mut ends, mut before): (Vec<usize>, Vec<Option<usize>>) = (Vec::new(), Vec::new());
    for (at, pair) in once.iter().enumerate() {
        let place = ends.partition_point(|&end| once[end].1 < pair.1);
        before.push(place.checked_sub(1).map(|p| ends[p]));
        if place == ends.len() { ends.push(at) } else { ends[place] = at }
    }
    let mut out = Vec::new();
    let mut next = ends.last().copied();
    while let Some(at) = next {
        out.push(once[at]);
        next = before[at];
    }
    out.reverse();
    out
}

/// Where the lines differ. Equal lines are found from both ends, then by the lines that each
/// version has once, then cell by cell. What is too large for that is one hunk.
fn hunks(old: &str, new: &str) -> Vec<Hunk> {
    fn walk(a: &[&str], b: &[&str], (at, bt): (usize, usize), out: &mut Vec<Hunk>) {
        let head = a.iter().zip(b).take_while(|(x, y)| x == y).count();
        let (a, b, at, bt) = (&a[head..], &b[head..], at + head, bt + head);
        let tail = a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count();
        let (a, b) = (&a[..a.len() - tail], &b[..b.len() - tail]);
        if a.is_empty() && b.is_empty() {
            return;
        }
        let pairs = if a.is_empty() || b.is_empty() { Vec::new() } else { pairs(a, b) };
        if pairs.is_empty() {
            out.push(Hunk { old: at..at + a.len(), new: bt..bt + b.len() });
            return;
        }
        let (mut i, mut j) = (0, 0);
        for (x, y) in pairs.into_iter().chain([(a.len(), b.len())]) {
            walk(&a[i..x], &b[j..y], (at + i, bt + j), out);
            (i, j) = ((x + 1).min(a.len()), (y + 1).min(b.len()));
        }
    }
    let (a, b): (Vec<&str>, Vec<&str>) = (old.split_inclusive('\n').collect(), new.split_inclusive('\n').collect());
    let mut out: Vec<Hunk> = Vec::new();
    walk(&a, &b, (0, 0), &mut out);
    out
}

/// What the checks need to know about one version.
struct Text<'a> {
    source: &'a str,
    side: &'a Side,
    lines: Vec<usize>,
    /// The words of the readable text, without comments, each with its place.
    words: Vec<(usize, &'a str)>,
}

impl<'a> Text<'a> {
    fn new(source: &'a str, side: &'a Side, language: &str) -> Self {
        let base = side.source.as_ptr() as usize;
        let words = crate::unparsed_text::split(&side.source, language, |_| false);
        let mut words: Vec<_> = words.into_iter().map(|word| (word.as_ptr() as usize - base, word)).collect();
        words.sort_unstable();
        Text { source, side, lines: line_starts(source), words }
    }

    fn bytes(&self, lines: &Range<usize>) -> Span {
        let at = |line: usize| self.lines.get(line).copied().unwrap_or(self.source.len());
        (at(lines.start), at(lines.end))
    }

    fn words_in(&self, lines: &Range<usize>) -> &[(usize, &'a str)] {
        let (start, end) = self.bytes(lines);
        let at = |offset: usize| self.words.partition_point(|word| word.0 < offset);
        &self.words[at(start)..at(end)]
    }

    /// The readable text of these lines, whatever its layout.
    fn readable(&self, lines: &Range<usize>) -> Vec<&'a str> {
        let (start, end) = self.bytes(lines);
        self.side.source[start..end].split_whitespace().collect()
    }

    /// The pieces of unread text in these lines.
    fn unread(&self, lines: &Range<usize>) -> Vec<Span> {
        let (start, end) = self.bytes(lines);
        let pieces = self.side.unread.iter().map(|part| (part.0.max(start), part.1.min(end)));
        pieces.filter(|part| part.0 < part.1).map(|part| trimmed(self.source, part)).filter(|part| part.0 < part.1).collect()
    }

    fn point(&self, offset: usize) -> (usize, usize) {
        let line = self.lines.partition_point(|&start| start <= offset) - 1;
        (line, offset - self.lines[line])
    }

    fn position(&self, (start, end): Span) -> Value {
        let ((start_line, start_col), (end_line, end_col)) = (self.point(start), self.point(end));
        json!({"start_line":start_line,"start_col":start_col,"end_line":end_line,"end_col":end_col})
    }

    fn node(&self, span: Span, id: String) -> Value {
        let text = &self.source[span.0..span.1];
        json!({"id":id,"node_type":"unparsed_source","label":text.chars().take(LABEL).collect::<String>(),
            "position":self.position(span),"structural_hash":hex::encode(Sha256::digest(text)),"children":[]})
    }

    fn places(&self, spans: &[Span]) -> String {
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        for span in spans {
            let (start, end) = (self.point(span.0).0 + 1, self.point(span.1).0 + 1);
            match ranges.last_mut() {
                Some(last) if start <= last.1 + 1 => last.1 = last.1.max(end),
                _ => ranges.push((start, end)),
            }
        }
        let plural = if ranges.len() > 1 || ranges.iter().any(|r| r.0 != r.1) { "lines" } else { "line" };
        let named: Vec<String> = ranges.iter().take(NAMED_PLACES)
            .map(|(a, b)| if a == b { a.to_string() } else { format!("{a}-{b}") }).collect();
        let more = ranges.len().saturating_sub(NAMED_PLACES);
        let more = if more > 0 { format!(" and {more} more places") } else { String::new() };
        format!("{plural} {}{more}", named.join(", "))
    }
}

/// The lines of one side of a change.
fn lines_of(change: &Value, side: &str) -> Option<Range<usize>> {
    let at = |key: &str| change[side]["position"][key].as_u64().and_then(|n| usize::try_from(n).ok());
    let (start, end) = (at("start_line")?, at("end_line")?);
    // A node that ends at the start of a line has nothing on it.
    Some(start..if at("end_col") == Some(0) && end > start { end } else { end + 1 })
}

/// Whether the change has a node on lines that the hunk covers.
fn points_at(change: &Value, hunk: &Hunk) -> bool {
    [("old_node", &hunk.old), ("new_node", &hunk.new)].into_iter().any(|(side, lines)| {
        lines_of(change, side).is_some_and(|at| at.start < lines.end && lines.start < at.end)
    })
}

/// A reported change of a name, which stands for every use of it.
struct Renamed<'a> {
    names: (&'a str, &'a str),
    /// Where it holds. A variable has its name in one construct of the file only.
    within: Option<Range<usize>>,
}

/// `None` when the old name is still in use there: then each place that has the new one is an edit.
fn renamed<'a>(change: &'a Value, new_tree: &Value, new: &Text) -> Option<Renamed<'a>> {
    let kind = change["refactoring_kind"].as_str().filter(|kind| kind.starts_with("RENAME"))?;
    let names = (change["old_node"]["label"].as_str()?, change["new_node"]["label"].as_str()?);
    let own = lines_of(change, "new_node")?;
    let position = |child: &Value| lines_of(&json!({"node": {"position": child["position"]}}), "node");
    let within = children(new_tree).filter_map(position).find(|lines| lines.start <= own.start && own.end <= lines.end);
    let within = (kind == "RENAME_VARIABLE").then(|| within.unwrap_or(own));
    let scope = new.words_in(within.as_ref().unwrap_or(&(0..new.lines.len())));
    let gone = scope.iter().all(|word| word.1 != names.0);
    gone.then_some(Renamed { names, within })
}

/// What the reported changes account for.
struct Reported<'a> {
    old: Vec<Range<usize>>,
    new: Vec<Range<usize>>,
    renames: Vec<Renamed<'a>>,
}

/// What the reported changes leave out of a hunk.
#[derive(Default)]
struct Lost {
    /// Words differ in another way than by a reported change of a name.
    differs: bool,
    /// Words differ by a reported change of a name.
    uses: bool,
    /// No change points at a line on which only a bracket, a comma or a semicolon differs.
    marks: bool,
    /// The lines on which any other word or operator differs and to which no change points.
    old: Option<Range<usize>>,
    new: Option<Range<usize>>,
}

fn lost_lines(a: &Text, b: &Text, hunk: &Hunk, reported: &Reported) -> Lost {
    let (old, new) = (a.words_in(&hunk.old), b.words_in(&hunk.new));
    let text = |words: &[(usize, &str)]| words.iter().map(|word| word.1.to_owned()).collect::<Vec<_>>();
    let mut lost = Lost::default();
    let lose = |text: &Text, words: &[(usize, &str)], covered: &[Range<usize>], out: &mut Option<Range<usize>>, marks: &mut bool| {
        for (offset, word) in words {
            let line = text.point(*offset).0;
            if covered.iter().any(|lines| lines.contains(&line)) { continue; }
            if matches!(*word, "(" | ")" | "[" | "]" | "{" | "}" | "," | ";") {
                *marks = true;
                continue;
            }
            *out = Some(out.take().map_or(line..line + 1, |lines| lines.start..line + 1));
        }
    };
    let (mut i, mut j) = (0, 0);
    for (x, y) in pairs(&text(old), &text(new)).into_iter().chain([(old.len(), new.len())]) {
        let (gone, added) = (&old[i..x], &new[j..y]);
        let is_use = |x: &(usize, &str), y: &(usize, &str)| reported.renames.iter().any(|rename| rename.names == (x.1, y.1)
            && rename.within.as_ref().is_none_or(|lines| lines.contains(&b.point(y.0).0)));
        if gone.len() != added.len() || !gone.iter().zip(added).all(|(x, y)| is_use(x, y)) {
            lost.differs = true;
            lose(a, gone, &reported.old, &mut lost.old, &mut lost.marks);
            lose(b, added, &reported.new, &mut lost.new, &mut lost.marks);
        } else if !gone.is_empty() {
            lost.uses = true;
        }
        (i, j) = (x + 1, y + 1);
    }
    lost
}

/// The root of a tree holds the whole file, so a change of it says nothing about a place.
fn is_whole_file(change: &Value, old_tree: &Value, new_tree: &Value) -> bool {
    change["old_node"].is_object() && change["new_node"].is_object()
        && (change["old_node"]["id"] == old_tree["id"] || change["new_node"]["id"] == new_tree["id"])
}

/// Turns the review of the readable rest into the review of the file.
pub(crate) fn finish(diff: &mut Value, old: &str, new: &str, sides: &(Side, Side), language: &str) {
    let (a, b) = (Text::new(old, &sides.0, language), Text::new(new, &sides.1, language));
    // The whole file was added or deleted, and that change covers every part of it.
    let whole = old.is_empty() || new.is_empty();
    let hunks = hunks(old, new);
    // A hunk in which only unread text differs says nothing about what was read.
    let readable: Vec<&Hunk> = hunks.iter().filter(|hunk| {
        let text = |text: &Text<'_>, lines: &Range<usize>| -> Vec<String> {
            text.unread(lines).into_iter().map(|(start, end)| text.source[start..end].to_owned()).collect()
        };
        text(&a, &hunk.old) == text(&b, &hunk.new) || a.readable(&hunk.old) != b.readable(&hunk.new)
    }).collect();

    let before = diff["changes"].as_array_mut().map(std::mem::take).unwrap_or_default();
    let mut kept: Vec<Option<usize>> = Vec::with_capacity(before.len());
    let mut changes: Vec<Value> = Vec::new();
    for change in before {
        let edited = whole || readable.iter().any(|hunk| points_at(&change, hunk));
        kept.push(edited.then_some(changes.len()));
        if edited { changes.push(change); }
    }
    let mut groups = diff["change_groups"].as_array_mut().map(std::mem::take).unwrap_or_default();
    groups.retain_mut(|group| {
        let Some(indices) = group["raw_change_indices"].as_array().filter(|all| !all.is_empty()) else { return true };
        let mapped: Vec<usize> = indices.iter().filter_map(Value::as_u64)
            .filter_map(|at| kept.get(at as usize).copied().flatten()).collect();
        group["raw_change_indices"] = json!(mapped);
        !mapped.is_empty()
    });

    let mut unexplained: Vec<&Hunk> = Vec::new();
    let told = changes.clone();
    let lines = |side: &str| told.iter().filter(|change| !is_whole_file(change, &sides.0.tree, &sides.1.tree))
        .filter_map(|change| lines_of(change, side)).collect();
    let accounted = Reported { old: lines("old_node"), new: lines("new_node"),
        renames: told.iter().filter_map(|change| renamed(change, &sides.1.tree, &b)).collect() };
    let reported = changes.len();
    for hunk in hunks.iter().filter(|_| !whole) {
        let explained = changes[..reported].iter()
            .any(|change| points_at(change, hunk) && !is_whole_file(change, &sides.0.tree, &sides.1.tree));
        let lost = lost_lines(&a, &b, hunk, &accounted);
        let (gone, added) = (a.unread(&hunk.old), b.unread(&hunk.new));
        let same = |x: &Span, y: &Span| old[x.0..x.1] == new[y.0..y.1];
        let head = gone.iter().zip(&added).take_while(|(x, y)| same(x, y)).count();
        let tail = gone[head..].iter().rev().zip(added[head..].iter().rev()).take_while(|(x, y)| same(x, y)).count();
        let (gone, added) = (&gone[head..gone.len() - tail], &added[head..added.len() - tail]);
        let mut report = |old_span: Option<Span>, new_span: Option<Span>, unread: bool| {
            let at = changes.len();
            let node = |text: &Text, span: Option<Span>, side: &str|
                span.map_or(Value::Null, |span| text.node(span, format!("unread.{side}.{at}")));
            let place = match (new_span, old_span) {
                (Some(span), _) => b.places(&[span]),
                (None, Some(span)) => format!("Old {}", a.places(&[span])),
                (None, None) => return,
            };
            let place = place[..1].to_uppercase() + &place[1..];
            let what = if unread { "could not be read, and the text there changed" }
                else { "changed, and only the text could be compared" };
            let kind = match (old_span, new_span) { (None, _) => "ADDITION", (_, None) => "DELETION", _ => "MODIFICATION" };
            changes.push(json!({"change_type":kind,"old_node":node(&a, old_span, "old"),"new_node":node(&b, new_span, "new"),
                "description":format!("{place} {what}"),"confidence":0.5}));
        };
        let span = |text: &Text, lines: &Range<usize>| {
            let span = trimmed(text.source, text.bytes(lines));
            (span.0 < span.1).then_some(span)
        };
        if !explained && lost.differs {
            // The words are not all in the unread pieces, so the whole place is reported once.
            report(span(&a, &hunk.old), span(&b, &hunk.new), !gone.is_empty() || !added.is_empty());
        } else {
            // Pieces that touch the same line are one place.
            let mut places: Vec<(Option<Span>, Option<Span>)> = Vec::new();
            let joins = |text: &Text, last: Option<Span>, next: Option<Span>|
                matches!((last, next), (Some(last), Some(next)) if text.point(next.0).0 <= text.point(last.1).0);
            let join = |last: Option<Span>, next: Option<Span>| match (last, next) {
                (Some(last), Some(next)) => Some((last.0, next.1)),
                (last, next) => last.or(next),
            };
            for at in 0..gone.len().max(added.len()) {
                let next = (gone.get(at).copied(), added.get(at).copied());
                match places.last_mut() {
                    Some(last) if joins(&a, last.0, next.0) || joins(&b, last.1, next.1) =>
                        *last = (join(last.0, next.0), join(last.1, next.1)),
                    _ => places.push(next),
                }
            }
            for (old_span, new_span) in places { report(old_span, new_span, true); }
            report(lost.old.and_then(|lines| span(&a, &lines)), lost.new.and_then(|lines| span(&b, &lines)), false);
            if lost.marks || !explained && !lost.uses && gone.is_empty() && added.is_empty() { unexplained.push(hunk); }
        }
    }
    for (at, change) in changes.iter().enumerate().skip(reported) {
        let ids = |side: &str| change[side]["id"].as_str().into_iter().collect::<Vec<_>>();
        groups.push(json!({"kind":"MEANINGFUL_CHANGE","raw_change_indices":[at],"confidence":0.5,
            "rule_id":"source.unread_part","old_labels":[],"new_labels":[],"old_node_ids":ids("old_node"),
            "new_node_ids":ids("new_node"),"metadata":{"semantic_equivalence":"unknown","index_space":"final_changes"}}));
    }

    diff["has_semantic_changes"] = json!(!changes.is_empty());
    diff["is_style_only"] = json!(false);
    let quiet = changes.is_empty();
    diff["changes"] = json!(changes);
    diff["change_groups"] = json!(groups);
    if let Some(metadata) = diff["metadata"].as_object_mut() {
        metadata.remove("equivalence_proof");
        metadata.remove("no_surviving_changes");
        metadata.insert("review_status".to_owned(), json!(PARTIALLY_REVIEWED));
    }
    let (in_old, in_new) = (a.places(&a.side.unread), b.places(&b.side.unread));
    let places = match (a.side.unread.is_empty(), b.side.unread.is_empty()) {
        (false, false) if in_old == in_new => format!("{in_new} of both versions"),
        (false, false) => format!("{in_new} of the new version and {in_old} of the old version"),
        (true, _) => format!("{in_new} of the new version"),
        (_, true) => format!("{in_old} of the old version"),
    };
    diff["parse_errors"] = json!([format!("Could not read {places}; the rest of the file was reviewed")]);
    if old == new {
        diff["completeness"] = json!(crate::completeness::COMPLETE);
        diff["incomplete"] = Value::Null;
        return;
    }
    let result = if quiet { "No change was found in the rest, but that does not prove that both versions mean the same." }
        else { "An edit in an unread part is listed as changed text, without its meaning." };
    let message = format!("This review is partial: the parser could not read {places}. {result}");
    let ranges: Vec<Value> = unexplained.iter().take(crate::completeness::MAX_RANGES).map(|hunk| {
        let (x, y) = (a.bytes(&hunk.old), b.bytes(&hunk.new));
        json!({"old_start_byte":x.0,"old_end_byte":x.1,"new_start_byte":y.0,"new_end_byte":y.1,
            "old_start_line":hunk.old.start,"old_end_line":hunk.old.end,"new_start_line":hunk.new.start,"new_end_line":hunk.new.end})
    }).collect();
    let parts = |text: &Text| text.side.unread.iter().map(|&span| text.position(span)).collect::<Vec<_>>();
    let unread = BTreeMap::from([("old", parts(&a)), ("new", parts(&b))]);
    diff["completeness"] = json!(crate::completeness::INCOMPLETE);
    diff["incomplete"] = crate::completeness::unread_parts_payload(language, (old, new), &message, json!(ranges),
        unexplained.len() > crate::completeness::MAX_RANGES, json!(unread));
}

/// The partial review of a file for which core itself is the parser, or the refusal of the file.
pub(crate) fn native_review(old: &str, new: &str, old_filename: &str, new_filename: &str, language: &str, config: &str)
    -> Result<Value, String> {
    let limit = crate::RustCoreConfig::from_json(config)?.max_cst_bytes;
    let tree = |source: &str| -> Result<String, String> {
        if source.is_empty() { return Ok(crate::empty_semantic_tree_json(language)); }
        crate::enrich_literal_labels_json_str(&crate::native_semantic_tree_json(source, limit)?, source)
    };
    let refuse = || crate::source_fallback::source_fallback_diff_impl(old, new, old_filename, new_filename, language, "parse_errors");
    // A root that is itself an error has no tree at all.
    let (Ok(old_tree), Ok(new_tree)) = (tree(old), tree(new)) else { return refuse() };
    let Some(finalized) = finalize(&old_tree, &new_tree, old, new, language, config)? else { return refuse() };
    let value = |text: &str| serde_json::from_str::<Value>(text).map_err(|e| e.to_string());
    let reviewed = crate::routed_review::complete(&json!({"finalized":value(&finalized)?,"language":language,
        "old_source":old,"new_source":new,"old_filename":old_filename,"new_filename":new_filename,
        "old_tree":value(&old_tree)?,"new_tree":value(&new_tree)?}))?;
    let mut diff = crate::semantic_diff_payload(old_filename, new_filename, Vec::new(), false, crate::COMPLETE, json!({
        "engine":crate::BATCH_ENGINE,"certification":crate::PYTHON_NATIVE_V4KB_CERTIFICATION,
        "trust_tier":"first_party_core_builder","python_parser_backend":"native",
        "wasm_boundary":"bypassed_first_party_native_python"}));
    diff["metadata"]["rust_core"]["engine"] = json!(crate::BATCH_ENGINE);
    diff["metadata"]["rust_core"]["used"] = json!(true);
    for (key, value) in reviewed.as_object().into_iter().flatten() {
        if key != "metadata" { diff[key] = value.clone(); }
    }
    for (key, value) in reviewed["metadata"].as_object().into_iter().flatten() {
        if key != "rust_core" { diff["metadata"][key] = value.clone(); }
    }
    Ok(diff)
}

#[cfg(test)]
#[path = "partial_review_tests.rs"]
mod partial_review_tests;
