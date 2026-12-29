//! The order of attributes, and extra spaces, in JSX, Vue, Svelte, Astro, CSS, SCSS, HTML,
//! Markdown and MDX: what cannot matter is equivalent, and what is next to it is reported.
use crate::*;
use serde_json::Value;

const JSX: &str = "a.jsx";
const TSX: &str = "a.tsx";
const VUE: &str = "a.vue";
const SVELTE: &str = "a.svelte";
const ASTRO: &str = "a.astro";
const HTML: &str = "a.html";
const MD: &str = "a.md";
const MDX: &str = "a.mdx";

fn diff(file: &str, old: &str, new: &str) -> Value {
    let (language, component) = match file.rsplit('.').next().unwrap() {
        "jsx" => ("javascript", "js_ts"),
        "tsx" => ("tsx", "js_ts"),
        "md" => ("markdown", "markdown"),
        other => (other, other),
    };
    let wasm = std::env::var("INTENTUMDIFF_TEST_WASM_DIR").expect("staged parser components");
    let parser = std::path::Path::new(&wasm).join(format!("{component}_parser.wasm"));
    assert!(parser.is_file(), "parser missing: {}", parser.display());
    native_wasm_single_diff(language, parser.to_str().unwrap(), old, new, file, file, "{}", None)
        .unwrap_or_else(|error| panic!("{file}: {error}"))
}

fn descriptions(diff: &Value) -> Vec<&str> {
    diff["changes"].as_array().unwrap().iter().map(|change| change["description"].as_str().unwrap()).collect()
}

fn equivalent(file: &str, old: &str, new: &str) {
    for (old, new) in [(old, new), (new, old)] {
        let diff = diff(file, old, new);
        assert_eq!(diff["completeness"], "equivalent", "{file}: {old:?} -> {new:?}: {:?}", descriptions(&diff));
        assert_eq!(diff["changes"], json!([]), "{file}: {old:?} -> {new:?}");
    }
}

fn reported(file: &str, old: &str, new: &str) {
    for (old, new) in [(old, new), (new, old)] {
        let diff = diff(file, old, new);
        assert_eq!(diff["completeness"], "complete", "{file}: {old:?} -> {new:?}");
        assert_eq!(diff["has_semantic_changes"], true, "{file}: {old:?} -> {new:?}");
    }
}

/// *tag* as the only markup of a file of this kind.
fn page(file: &str, tag: &str) -> String {
    match file {
        JSX | TSX => format!("const a = {tag};\n"),
        VUE => format!("<template>\n  {tag}\n</template>\n"),
        _ => format!("{tag}\n"),
    }
}

fn corpus(name: &str) -> String {
    let path = format!("{}/../../tests/fixtures/corpus/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

#[test]
fn an_order_of_attributes_that_cannot_matter_is_equivalent() {
    for file in [JSX, TSX] {
        for (old, new) in [
            (r#"<a id="x" className="y">t</a>"#, r#"<a className="y" id="x">t</a>"#),
            (r#"<A id="x" b={c} />"#, r#"<A b={c} id="x" />"#),
            // On one side of a spread.
            (r#"<a a="1" b="2" {...p}>t</a>"#, r#"<a b="2" a="1" {...p}>t</a>"#),
            // One value that is computed, among values that it cannot change.
            (r#"<a id="x" onClick={() => f(1)} b={g()}>t</a>"#, r#"<a onClick={() => f(1)} b={g()} id="x">t</a>"#),
            // And the layout of the tag.
            ("<a\n  id=\"x\"\n  b=\"y\"\n>t</a>", r#"<a b="y" id="x">t</a>"#),
        ] {
            equivalent(file, &page(file, old), &page(file, new));
        }
    }
    for file in [VUE, SVELTE, ASTRO, HTML] {
        equivalent(file, &page(file, r#"<a id="x" class="y">t</a>"#), &page(file, r#"<a class="y" id="x">t</a>"#));
    }
    for (file, old, new) in [
        (VUE, r#"<a id="x" :b="c" @click="f">t</a>"#, r#"<a @click="f" id="x" :b="c">t</a>"#),
        (VUE, r#"<li v-for="i in a" :key="i.id" class="b">t</li>"#, r#"<li class="b" :key="i.id" v-for="i in a">t</li>"#),
        (VUE, r#"<a v-foo @click="g">t</a>"#, r#"<a @click="g" v-foo>t</a>"#),
        (VUE, r#"<W étiquette="x" id="y" />"#, r#"<W id="y" étiquette="x" />"#),
        // The props of a component are compared by their exact names. An element of a page has one `tabindex`.
        (TSX, r#"<W fooBar="a" foobar="b" />"#, r#"<W foobar="b" fooBar="a" />"#),
        (SVELTE, r#"<a {id} b={c}>t</a>"#, r#"<a b={c} {id}>t</a>"#),
        (SVELTE, r#"<div on:click={f} on:keydown={g}>t</div>"#, r#"<div on:keydown={g} on:click={f}>t</div>"#),
        (ASTRO, r#"<A id="x" b={c} />"#, r#"<A b={c} id="x" />"#),
        (MDX, r#"<A id="x" b="y" />"#, r#"<A b="y" id="x" />"#),
    ] {
        equivalent(file, &page(file, old), &page(file, new));
    }
}

#[test]
fn an_order_of_attributes_that_can_matter_is_reported() {
    for (file, old, new) in [
        // A spread sets attributes that are not named here.
        (JSX, r#"<a {...p} id="x">t</a>"#, r#"<a id="x" {...p}>t</a>"#),
        (TSX, r#"<a {...p} {...q}>t</a>"#, r#"<a {...q} {...p}>t</a>"#),
        (SVELTE, r#"<a {...p} id="x">t</a>"#, r#"<a id="x" {...p}>t</a>"#),
        (ASTRO, r#"<a {...p} id="x">t</a>"#, r#"<a id="x" {...p}>t</a>"#),
        (MDX, r#"<A {...p} id="x" />"#, r#"<A id="x" {...p} />"#),
        (VUE, r#"<a v-bind="o" id="x">t</a>"#, r#"<a id="x" v-bind="o">t</a>"#),
        (VUE, r#"<a v-on="o" @click="f">t</a>"#, r#"<a @click="f" v-on="o">t</a>"#),
        (VUE, r#"<a :[k]="1" id="x">t</a>"#, r#"<a id="x" :[k]="1">t</a>"#),
        (SVELTE, "<a {@attach f} onclick={g}>t</a>", "<a onclick={g} {@attach f}>t</a>"),
        // One name twice, also when it is written in two ways.
        (JSX, r#"<a id="x" id="y">t</a>"#, r#"<a id="y" id="x">t</a>"#),
        (VUE, r#"<a id="x" id="y">t</a>"#, r#"<a id="y" id="x">t</a>"#),
        (SVELTE, r#"<a id="x" id="y">t</a>"#, r#"<a id="y" id="x">t</a>"#),
        (ASTRO, r#"<a id="x" id="y">t</a>"#, r#"<a id="y" id="x">t</a>"#),
        (JSX, r#"<a tabIndex="1" tabindex="2">t</a>"#, r#"<a tabindex="2" tabIndex="1">t</a>"#),
        (VUE, r#"<a id="x" :id="c">t</a>"#, r#"<a :id="c" id="x">t</a>"#),
        (VUE, r#"<a @click.stop="f" @click="g">t</a>"#, r#"<a @click="g" @click.stop="f">t</a>"#),
        (SVELTE, "<a on:click={f} on:click={g}>t</a>", "<a on:click={g} on:click={f}>t</a>"),
        // Directives run in the order in which they are written.
        (SVELTE, "<input bind:value={v} on:input={f}>", "<input on:input={f} bind:value={v}>"),
        (SVELTE, "<a use:x use:y>t</a>", "<a use:y use:x>t</a>"),
        (VUE, "<a v-foo v-bar>t</a>", "<a v-bar v-foo>t</a>"),
        (VUE, r#"<input v-model="a" @input="f">"#, r#"<input @input="f" v-model="a">"#),
        // The value of a control is cut to its limits.
        (SVELTE, "<input value={v} max={m}>", "<input max={m} value={v}>"),
        // Values are computed from left to right.
        (TSX, "<a b={f()} c={g()}>t</a>", "<a c={g()} b={f()}>t</a>"),
        (TSX, "<a b={x} c={g()}>t</a>", "<a c={g()} b={x}>t</a>"),
        (TSX, "<a b={x} c={x = 2}>t</a>", "<a c={x = 2} b={x}>t</a>"),
        (ASTRO, "<a b={f()} c={g()}>t</a>", "<a c={g()} b={f()}>t</a>"),
    ] {
        for (old, new) in [(old, new), (new, old)] {
            let diff = diff(file, &page(file, old), &page(file, new));
            let found = descriptions(&diff);
            assert_eq!(diff["completeness"], "complete", "{file}: {old} -> {new}");
            let told = found.iter().filter(|text| text.starts_with("Reorder attributes ") && text.ends_with("; their order can change the result"));
            assert_eq!(told.count(), 1, "{file}: {old} -> {new}: {found:?}");
        }
    }
}

#[test]
fn an_edit_beside_a_reorder_is_reported() {
    for (file, old, new, expected) in [
        (VUE, r#"<a id="x" class="y">t</a>"#, r#"<a class="y" id="z">t</a>"#, "Update attribute('id=x') -> attribute('id=z')"),
        (TSX, r#"<b><a id="x" b="y">t</a><i>1</i></b>"#, r#"<b><a b="y" id="x">t</a><i>2</i></b>"#, "Update jsx_text('1') -> jsx_text('2')"),
        (TSX, r#"<a id="x  y" b="1">t</a>"#, r#"<a b="1" id="x y">t</a>"#, "Update string_fragment('x  y') -> string_fragment('x y')"),
    ] {
        let diff = diff(file, &page(file, old), &page(file, new));
        assert_eq!(descriptions(&diff), [expected], "{file}: {old} -> {new}");
    }
    // An order that does not matter does not hide a space that does.
    for file in [VUE, SVELTE, ASTRO] {
        reported(file, &page(file, r#"<a id="x" title="a b">t</a>"#), &page(file, r#"<a title="a  b" id="x">t</a>"#));
    }
    // Two attributes that trade their values did not trade their places.
    for file in [JSX, VUE, SVELTE, ASTRO, HTML] {
        reported(file, &page(file, r#"<a id="x" b="y">t</a>"#), &page(file, r#"<a b="x" id="y">t</a>"#));
    }
}

/// Every space between two words of the playground examples, written twice.
#[test]
fn an_extra_space_in_an_example_is_equivalent_unless_it_is_in_a_text() {
    for (name, file, texts) in [
        ("astro/playground.astro", ASTRO, &["\"My "][..]),
        ("svelte/playground.svelte", SVELTE, &[]),
        ("vue/playground.vue", VUE, &["'Hello, "]),
        ("css/playground.css", "a.css", &[]),
        ("scss/playground.scss", "a.scss", &[]),
        ("html/playground.html", HTML, &["width=device-width, "]),
        ("markdown/playground.md", MD, &["maturin ", "maturin build "]),
        ("mdx/playground.mdx", MDX, &["npm ", "npm install "]),
    ] {
        let source = corpus(name);
        let words = |at: usize| !source[..at].ends_with(char::is_whitespace) && !source[at + 1..].starts_with(char::is_whitespace);
        let mut counted = 0;
        for at in source.match_indices(' ').map(|(at, _)| at).filter(|at| words(*at)) {
            let new = format!("{} {}", &source[..at], &source[at..]);
            let diff = diff(file, &source, &new);
            let in_text = texts.iter().any(|text| source[..at + 1].ends_with(text));
            let expected = if in_text { "complete" } else { "equivalent" };
            let line = source[..at].lines().last().unwrap_or("");
            assert_eq!(diff["completeness"], expected, "{name}, after {line:?}: {:?}", descriptions(&diff));
            counted += 1;
        }
        assert!(counted > 10, "{name}: {counted}");
    }
}

#[test]
fn an_extra_space_does_not_hide_or_blur_an_edit_beside_it() {
    for (name, file, edits, expected) in [
        ("css/playground.css", "a.css", [("8px 16px", "8px  16px"), ("14px", "15px")],
            "Update property_value('14px') -> property_value('15px') in declaration('font-size')"),
        ("scss/playground.scss", "a.scss", [("8px 16px", "8px  16px"), ("6px", "7px")],
            "Update property_value('6px') -> property_value('7px') in declaration('border-radius')"),
        ("html/playground.html", HTML, [("DOCTYPE html", "DOCTYPE  html"), ("My Page", "Your Page")],
            "Update text('My Page') -> text('Your Page')"),
        ("markdown/playground.md", MD, [("Intro paragraph", "Intro  paragraph"), ("42 pins", "43 pins")],
            "Update paragraph('Build the wheels and verify the 42 pins.') -> paragraph('Build the wheels and verify the 43 pins.')"),
    ] {
        let old = corpus(name);
        let new = edits.iter().fold(old.clone(), |text, (from, to)| {
            assert!(text.contains(from), "{name}: {from}");
            text.replacen(from, to, 1)
        });
        assert_eq!(descriptions(&diff(file, &old, &new)), [expected], "{name}");
    }
}

#[test]
fn a_space_that_counts_in_a_script_is_reported() {
    for quote in ["'", "\"", "`"] {
        for (file, script) in [
            (SVELTE, "<script>\n  let a = f(Qx yQ);\n</script>\n"),
            (VUE, "<script>\nconst a = f(Qx yQ)\n</script>\n"),
            (ASTRO, "---\nconst a = f(Qx yQ);\n---\n<p/>\n"),
        ] {
            let old = script.replace('Q', quote);
            reported(file, &old, &old.replace("x y", "x  y"));
        }
    }
    for (file, old, new) in [
        (SVELTE, "<script>\n  let a = `\n  x y\n`;\n</script>\n", "<script>\n  let a = `\n  x  y\n`;\n</script>\n"),
        (VUE, "<script>\nconst a = b.replace(/x y/, 1)\n</script>\n", "<script>\nconst a = b.replace(/x  y/, 1)\n</script>\n"),
        (VUE, "<script>\nfoo(/['\"]x y/)\n</script>\n", "<script>\nfoo(/['\"]x  y/)\n</script>\n"),
        // No space at all is not a shorter one.
        (SVELTE, "<script>\n  let a = 1;\n</script>\n", "<script>\n  leta = 1;\n</script>\n"),
        (ASTRO, "---\nconst a = new Date();\n---\n", "---\nconst a = newDate();\n---\n"),
    ] {
        reported(file, old, new);
    }
}

#[test]
fn spaces_in_a_style_value() {
    for file in ["a.css", "a.scss"] {
        let rule = |body: &str| format!("a {{ {body} }}\n");
        for (old, new) in [
            ("margin: 1px 2px", "margin: 1px\n    2px"),
            ("width: calc(1px + 2px)", "width: calc(1px  +  2px)"),
            ("transition: color 0.2s ease", "transition: color  0.2s  ease"),
        ] {
            equivalent(file, &rule(old), &rule(new));
        }
        for (old, new) in [
            ("content: \"a b\"", "content: \"a  b\""),
            ("font: 1px 'a b', c", "font: 1px 'a  b', c"),
            // A script can read the text of a custom property.
            ("--x: a b", "--x: a  b"),
            ("margin: 1px 2px", "margin: 1px2px"),
            ("width: calc(1px + 2px)", "width: calc(1px +2px)"),
            // The first space ends the escape, and the second one is a separator.
            ("width: \\31 px", "width: \\31  px"),
        ] {
            reported(file, &rule(old), &rule(new));
        }
    }
    reported("a.scss", "a { content: \"x #{$a} y\" }\n", "a { content: \"x  #{$a} y\" }\n");
}

#[test]
fn spaces_in_markup() {
    equivalent(ASTRO, "<!DOCTYPE html>\n<p>a</p>\n", "<!DOCTYPE  html>\n<p>a</p>\n");
    reported(HTML, "<!DOCTYPE html PUBLIC \"a b\" \"c\">\n", "<!DOCTYPE html PUBLIC \"a  b\" \"c\">\n");
    for file in [VUE, SVELTE, ASTRO, HTML] {
        equivalent(file, &page(file, "<p>a b</p>"), &page(file, "<p>a  b</p>"));
        reported(file, &page(file, "<pre>a b</pre>"), &page(file, "<pre>a  b</pre>"));
        reported(file, &page(file, "<a title=\"a b\">t</a>"), &page(file, "<a title=\"a  b\">t</a>"));
    }
}

#[test]
fn spaces_in_markdown() {
    for file in [MD, MDX] {
        for (old, new) in [
            ("a b\n", "a  b\n"),
            ("# a b\n", "# a  b\n"),
            ("- a b\n", "- a  b\n"),
            ("> a b\n", "> a  b\n"),
            ("a *b c* d\n", "a *b  c* d\n"),
            // Two spaces and three make the same line break, and at the end of a text none.
            ("a  \nb\n", "a   \nb\n"),
            ("a\n", "a  \n"),
        ] {
            equivalent(file, old, new);
        }
        for (old, new) in [
            ("a\nb\n", "a  \nb\n"),
            ("x `a b` c\n", "x `a  b` c\n"),
            ("```\na b\n```\n", "```\na  b\n```\n"),
            ("[a](b \"c d\")\n", "[a](b \"c  d\")\n"),
            ("a <b title=\"c d\">e</b>\n", "a <b title=\"c  d\">e</b>\n"),
            ("a b\n", "ab\n"),
            ("a * b\n", "a *b\n"),
        ] {
            reported(file, old, new);
        }
    }
    let table = |rule: &str, cell: &str| format!("| a | b |\n|{rule}|---|\n| {cell} | d |\n");
    equivalent(MD, &table("---", "c"), &table("---", "c   "));
    equivalent(MD, &table("---", "c"), &table("-----", "c"));
    reported(MD, &table("---", "c"), &table(":-:", "c"));
    reported(MD, &table("---", "`c d`"), &table("---", "`c  d`"));
    reported(MD, "a\n\n    b c\n", "a\n\n    b  c\n");
    reported(MD, "<pre>\na b\n</pre>\n", "<pre>\na  b\n</pre>\n");
    reported(MD, "<pre>\n\na b\n\n</pre>\n", "<pre>\n\na  b\n\n</pre>\n");
    reported(MD, "> a `x y\n> z` b\n", "> a `x  y\n> z` b\n");
    reported(MDX, "a {\"x y\"} b\n", "a {\"x  y\"} b\n");
    reported(MDX, "<pre>\n  a b\n</pre>\n", "<pre>\n  a  b\n</pre>\n");
}
