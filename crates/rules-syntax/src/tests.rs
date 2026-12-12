use crate::keys::{Context, Lang, Shape, KEYS};
use crate::model::*;
use crate::{parse, read};

/// A rule of the body's keys around `id` and `message`.
fn rule(body: &str) -> String {
    format!("[[rule]]\nid = \"r\"\nmessage = \"m\"\n{body}\n")
}

fn ok(text: &str) -> RulesFile {
    match parse(text) {
        Ok(file) => file,
        Err(errors) => panic!("{text}\n{}", errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")),
    }
}

/// The errors of a file, as a user reads them.
fn errors(text: &str) -> Vec<String> {
    read(text).errors.iter().map(ToString::to_string).collect()
}

fn names(texts: &[Text]) -> String {
    texts.iter().map(|t| t.text.as_str()).collect::<Vec<_>>().join(", ")
}

/// An atom in one line.
fn show(atom: &AtomKind) -> String {
    match atom {
        AtomKind::Call(c) => {
            let mut s = match &c.target {
                Target::Paths(p) => format!("call paths [{}]", names(p)),
                Target::Names(n) => format!("call names [{}]", names(n)),
            };
            if !c.not.is_empty() {
                s += &format!(" not [{}]", names(&c.not));
            }
            if let Some(a) = &c.arg {
                s += &format!(" arg [{}]", names(&a.names));
                if let Some(at) = a.at {
                    s += &format!(" at {at}");
                }
                if a.literal {
                    s += " literal";
                }
                if let Some(t) = &a.text {
                    s += &format!(" text {}", t.text);
                }
            }
            s
        }
        AtomKind::Index(p) => format!("index [{}]", names(p)),
        AtomKind::Macro(p) => format!("macro [{}]", names(p)),
        AtomKind::Declaration(d) => {
            let kinds: Vec<&str> = d.kinds.iter().map(|k| k.value.word()).collect();
            let mut s = format!("declaration kinds [{}]", kinds.join(", "));
            for (key, value) in [("name", d.name.as_ref().map(|n| n.text.clone())), ("owner", d.owner.as_ref().map(|n| n.text.clone()))] {
                if let Some(v) = value {
                    s += &format!(" {key} {v}");
                }
            }
            for (key, value) in [("type", &d.types), ("extends", &d.extends), ("annotation", &d.annotations)] {
                if !value.is_empty() {
                    s += &format!(" {key} [{}]", names(value));
                }
            }
            if d.nested {
                s += " nested";
            }
            if let Some(n) = &d.nullability {
                s += &format!(" nullability {}", n.value.word());
            }
            if let Some(n) = &d.not {
                s += &format!(" not {} [{}]", n.name.as_ref().map_or("-", |n| n.text.as_str()), names(&n.types));
            }
            s
        }
        AtomKind::LiteralMatch { min_arms } => format!("literal_match {min_arms}"),
        AtomKind::LiteralTable => "literal_table".to_string(),
        AtomKind::Text(t) => format!("text {}{}", t.pattern.text, t.within.as_ref().map(|w| format!(" in {}", w.value.word())).unwrap_or_default()),
        AtomKind::Ref(r) => match &r.target {
            Target::Paths(p) => format!("ref paths [{}] not [{}]", names(p), names(&r.not)),
            Target::Names(n) => format!("ref names [{}] not [{}]", names(n), names(&r.not)),
        },
        AtomKind::Any(atoms) => format!("any [{}]", atoms.iter().map(|a| show(&a.kind)).collect::<Vec<_>>().join("; ")),
        AtomKind::Import(p) => format!("import [{}]", names(p)),
        AtomKind::Package(p) => format!("package [{}]", names(p)),
        AtomKind::PropertyKey { bundle } => format!("property_key{}", bundle.as_ref().map(|b| format!(" bundle {}", b.text)).unwrap_or_default()),
    }
}

/// Each atom, in each of its forms, reads to what it says.
#[test]
fn each_atom_reads_to_what_it_says() {
    let cases = [
        (r#"call = "a::b""#, "call paths [a::b]"),
        (r#"call = ["ledger::Book::{get,find}", "ledger::Shelf::get"]"#, "call paths [ledger::Book::{get,find}, ledger::Shelf::get]"),
        (r#"call = { path = "a::B::get", arg = { at = 1, literal = true } }"#, "call paths [a::B::get] arg [] at 1 literal"),
        (r#"call = { path = ["a::B::get(_)"] }"#, "call paths [a::B::get(_)]"),
        (r#"call = { name = [".flushAll()", "emit(_, _)"] }"#, "call names [.flushAll(), emit(_, _)]"),
        (r#"call = { name = "cache.evict" }"#, "call names [cache.evict]"),
        (r#"call = { name = ["Font.load", "loadFont"], arg = { name = ["family", "face"], literal = true } }"#, "call names [Font.load, loadFont] arg [family, face] literal"),
        (r#"call = { path = "a::B::get", arg = { name = "key", literal = true } }"#, "call paths [a::B::get] arg [key] literal"),
        (r#"call = { name = "put", arg = { name = "key" } }"#, "call names [put] arg [key]"),
        (r#"index = ["ledger::Book", "ledger::Shelf"]"#, "index [ledger::Book, ledger::Shelf]"),
        (r#"macro = "dbg!""#, "macro [dbg!]"),
        (r#"declaration = { kind = ["local"], name = '^tmp', type = ["Vec<u8>", "&[u8]"], nested = true }"#, "declaration kinds [local] name ^tmp type [Vec<u8>, &[u8]] nested"),
        (
            r#"declaration = { kind = "class", extends = "Shader", owner = '^Pipeline$', annotation = "Inline", not = { name = 'Debug$', type = "Unit" } }"#,
            "declaration kinds [class] owner ^Pipeline$ extends [Shader] annotation [Inline] not Debug$ [Unit]",
        ),
        (r#"declaration = { kind = ["interface", "object", "typealias", "local", "function"], type = "{Set,List}<String>?" }"#, "declaration kinds [interface, object, typealias, local, function] type [{Set,List}<String>?]"),
        (r#"declaration = { kind = "field", type = "{Set,List}<String>", nullability = "any" }"#, "declaration kinds [field] type [{Set,List}<String>] nullability any"),
        (r#"call = { name = "emit", not = ["log.emit", "trace.emit"] }"#, "call names [emit] not [log.emit, trace.emit]"),
        (r#"call = { name = [".unwrap", ".expect"] }"#, "call names [.unwrap, .expect]"),
        (r#"call = { name = "Sql.query", arg = { at = 1, text = '^SELECT \*' } }"#, r"call names [Sql.query] arg [] at 1 literal text ^SELECT \*"),
        (r#"ref = { name = ["tickV1", "frameHook"] }"#, "ref names [tickV1, frameHook] not []"),
        (r#"ref = { name = "spawnEnemy", not = "level.spawnEnemy" }"#, "ref names [spawnEnemy] not [level.spawnEnemy]"),
        (r#"ref = { path = "com.example.ui.**" }"#, "ref paths [com.example.ui.**] not []"),
        (r#"any = [{ import = "org.example.unsafe.**" }, { macro = "asm" }, { text = 'unsafe \{' }]"#, r"any [import [org.example.unsafe.**]; macro [asm]; text unsafe \{]"),
        (r#"declaration = { not = { type = "Boolean" } }"#, "declaration kinds [] not - [Boolean]"),
        ("literal_match = true", "literal_match 1"),
        ("literal_match = { min_arms = 2 }", "literal_match 2"),
        ("literal_table = true", "literal_table"),
        (r"text = '\bfoo\('", r"text \bfoo\("),
        (r#"text = { pattern = '"error: ', in = "text" }"#, r#"text "error:  in text"#),
        (r#"text = { pattern = "x", in = "comment" }"#, "text x in comment"),
        (r#"text = { pattern = "x", in = "any" }"#, "text x in any"),
        (r#"text = { pattern = "x", in = "code" }"#, "text x in code"),
        (r#"ref = { path = "com::example::gfx::*", not = "com::example::gfx::Color" }"#, "ref paths [com::example::gfx::*] not [com::example::gfx::Color]"),
        (r#"ref = "a::B""#, "ref paths [a::B] not []"),
        (r#"ref = ["a::B", "a::C"]"#, "ref paths [a::B, a::C] not []"),
        (r#"import = "com::x::*""#, "import [com::x::*]"),
        (r#"package = ["com::a", "com::a::*"]"#, "package [com::a, com::a::*]"),
        ("property_key = true", "property_key"),
        (r#"property_key = { bundle = "messages.AppBundle" }"#, "property_key bundle messages.AppBundle"),
    ];
    for (body, expected) in &cases {
        let file = ok(&rule(body));
        assert_eq!(show(&file.rules[0].atom.kind), *expected, "{body}");
    }
    // Every atom key of the table has a case, so none reaches the reader unread.
    for key in crate::keys::atoms(Context::Rule) {
        assert!(cases.iter().any(|(body, _)| body.starts_with(&format!("{key} ="))), "no case of the atom `{key}`");
    }
    // TOML 1.1: an inline table over several lines, a trailing comma.
    let file = ok(&rule("call = {\n  name = \"emit\",\n  not = \"log.emit\",\n}"));
    assert_eq!(show(&file.rules[0].atom.kind), "call names [emit] not [log.emit]");
}

/// A named scope with every key, a rule's scope by name, inline, and none.
#[test]
fn scopes_read_with_every_key() {
    let text = r#"
[scope.shop-kotlin]
paths = ["shop/", "!shop/generated/"]
lang = "kotlin"

[scope.everything]
base = ["shop-kotlin"]
lang = ["kotlin", "java"]
code = "all"
module = "shop.web.*"
imports = "com::example::payment"
declares = { extends = "HttpHandler" }
has = { call = { name = "router.get" } }
any = ["shop-kotlin", { paths = ["shop/admin/"] }]

[[rule]]
id = "by-name"
message = "m"
scope = "shop-kotlin"
macro = "x"

[[rule]]
id = "inline"
message = "m"
scope = { base = "shop-kotlin", paths = ["!shop/legacy/Cart.kt"], code = "tests" }
macro = "x"

[[rule]]
id = "everywhere"
message = "m"
macro = "x"

[[rule]]
id = "outside"
message = "m"
scope = { base = "everything", not = ["shop-kotlin"] }
macro = "x"
"#;
    let file = ok(text);
    assert_eq!(file.scopes.iter().map(|s| s.name.text.as_str()).collect::<Vec<_>>(), ["shop-kotlin", "everything"]);
    let kotlin = &file.scopes[0].scope;
    assert_eq!((names(&kotlin.paths), names(&kotlin.lang), kotlin.code.as_ref()), ("shop/, !shop/generated/".to_string(), "kotlin".to_string(), None));
    let all = &file.scopes[1].scope;
    assert_eq!(names(&all.base), "shop-kotlin");
    assert_eq!(names(&all.lang), "kotlin, java");
    assert_eq!(all.code.as_ref().map(|c| c.value), Some(Code::All));
    assert_eq!(all.module.as_ref().map(|m| (m.text.as_str(), m.lang)), Some(("shop.web.*", Lang::ModuleGlob)));
    assert_eq!(all.imports.as_ref().map(|m| (m.text.as_str(), m.lang)), Some(("com::example::payment", Lang::PathPattern)));
    assert_eq!(names(&all.declares.as_ref().unwrap().extends), "HttpHandler");
    assert_eq!(show(&all.has.as_ref().unwrap().kind), "call names [router.get]");
    assert!(matches!(&all.any[..], [ScopeRef::Name(n), ScopeRef::Inline(s)] if n.text == "shop-kotlin" && names(&s.paths) == "shop/admin/"));
    assert_eq!(all.names().iter().map(|n| n.text.as_str()).collect::<Vec<_>>(), ["shop-kotlin", "shop-kotlin"]);
    assert!(matches!(&file.rules[0].scope, Some(ScopeRef::Name(n)) if n.text == "shop-kotlin" && n.lang == Lang::ScopeName));
    let Some(ScopeRef::Inline(inline)) = &file.rules[1].scope else { panic!("an inline scope") };
    assert_eq!((names(&inline.base), inline.code.as_ref().map(|c| c.value)), ("shop-kotlin".to_string(), Some(Code::Tests)));
    assert_eq!(file.rules[2].scope, None);
    let Some(ScopeRef::Inline(outside)) = &file.rules[3].scope else { panic!("an inline scope") };
    assert_eq!((names(&outside.base), names(&outside.not)), ("everything".to_string(), "shop-kotlin".to_string()));
    // `code` composes: a scope of no base reads production unless it says; one with a base adds nothing of its own.
    assert_eq!(file.code_read(kotlin), CodeRead::Code(Code::Production));
    assert_eq!(file.code_read(all), CodeRead::Code(Code::All));
    // `outside` writes no `code` and has no `any`: its base `everything` reads all.
    assert_eq!(file.code_read(outside), CodeRead::Code(Code::All));
    // A `code` beside a base is what the scope reads; `any` reads each member's.
    let widened = ok("[scope.game]\npaths = [\"game/\"]\n[scope.game-tests]\nbase = \"game\"\ncode = \"all\"\n[scope.both]\nany = [\"game\", \"game-tests\"]\n");
    assert_eq!(widened.code_read(&widened.scopes[1].scope), CodeRead::Code(Code::All));
    assert_eq!(widened.code_read(&widened.scopes[2].scope), CodeRead::EachMember);
}

/// `when` and `unless`, one table or a list, each unit and relation; `require` and `examples` in each form.
#[test]
fn conditions_verdicts_and_examples_read() {
    let file = ok(&rule(
        r#"call = { name = "conn.begin" }
when = { in = "function", has = { text = '\bretry\b' } }
unless = [
  { in = "class", preceded_by = { call = { name = "conn.open" } } },
  { in = "file", followed_by = { ref = "a::B" } },
]
require = { min = 1, max = 3 }
examples = { lang = "kotlin", bad = ['''conn.begin()'''], ok = ["conn.commit()"] }"#,
    ));
    let r = &file.rules[0];
    let conditions = |c: &[Condition]| {
        c.iter()
            .map(|c| {
                let name = c.name.as_ref().map(|n| format!(" named {}", n.text)).unwrap_or_default();
                let related = c.related.as_ref().map(|r| format!(" {} {}", r.relation.value.key(), show(&r.atom.kind))).unwrap_or_default();
                format!("{}{name}{related}", c.unit.value.word())
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(conditions(&r.when), [r"function has text \bretry\b"]);
    assert_eq!(conditions(&r.unless), ["class preceded_by call names [conn.open]", "file followed_by ref paths [a::B] not []"]);
    assert_eq!(r.require.as_ref().map(|q| (q.min, q.max)), Some((1, Some(3))));
    let e = r.examples.as_ref().unwrap();
    assert_eq!((e.lang.text.as_str(), names(&e.bad), names(&e.ok)), ("kotlin", "conn.begin()".to_string(), "conn.commit()".to_string()));
    assert!(e.bad.iter().chain(&e.ok).all(|t| t.lang == Lang::Example));
    let require = |body: &str| ok(&rule(&format!("macro = \"x\"\n{body}"))).rules[0].require.as_ref().map(|q| (q.min, q.max));
    assert_eq!(require("require = true"), Some((1, None)));
    assert_eq!(require("require = { exactly = 1 }"), Some((1, Some(1))));
    assert_eq!(require("require = { max = 2 }"), Some((0, Some(2))));
    assert_eq!(require("require = { min = 2 }"), Some((2, None)));
    assert_eq!(require(""), None);
    // A condition may name its unit, alone or with a relation.
    let file = ok(&rule("macro = \"x\"\nwhen = [{ in = \"function\", name = '^render$' }, { in = \"class\", name = 'Controller$', has = { macro = \"y\" } }]"));
    assert_eq!(conditions(&file.rules[0].when), ["function named ^render$", "class named Controller$ has macro [y]"]);
    // `[[rule.when]]` is a list of conditions too.
    let file = ok("[[rule]]\nid = \"r\"\nmessage = \"m\"\nmacro = \"x\"\n[[rule.when]]\nin = \"file\"\nhas = { macro = \"y\" }\n");
    assert_eq!(file.rules[0].when.len(), 1);
}

/// Every error of the reader: what it names, and what it says to write.
#[test]
fn each_error_names_its_rule_and_says_what_to_write() {
    let atoms = "call, index, macro, declaration, literal_match, literal_table, text, ref, import, package, any, property_key";
    let members = "call, index, macro, declaration, literal_match, literal_table, text, ref, import, package, property_key";
    let scope_keys = "paths, base, lang, code, module, imports, declares, has, any and not";
    let cases: Vec<(String, String)> = vec![
        ("[[rule]\n".into(), "the rules file is no TOML: unclosed array table, expected `]`".into()),
        ("rules = 1\n".into(), "unknown key `rules`: the rules file holds `[scope.<name>]` and `[[rule]]` tables".into()),
        ("rule = 1\n".into(), "`rule` is an array of tables: write each rule under `[[rule]]`".into()),
        ("scope = 1\n".into(), "`scope` is a table of named scope tables".into()),
        (rule("macros = \"x\""), format!("rule `r`: unknown key `macros`; a rule holds id, message, scope, when, unless, require, examples and one atom of {atoms}")),
        ("[[rule]]\nmessage = \"m\"\nmacro = \"x\"\n".into(), "rule 1: no `id`".into()),
        ("[[rule]]\nid = \"a b\"\nmessage = \"m\"\nmacro = \"x\"\n".into(), "rule `a b`: the id is letters, digits, `-` and `_`".into()),
        ("[[rule]]\nid = \"a\"\nmacro = \"x\"\n".into(), "rule `a`: no `message`: say what to write instead".into()),
        ("[[rule]]\nid = \"a\"\nmessage = \"m\"\nmacro = \"x\"\n[[rule]]\nid = \"a\"\nmessage = \"m\"\nmacro = \"y\"\n".into(), "rule `a`: the id is used twice: rule 1 has it too".into()),
        (rule(""), format!("rule `r`: a rule holds exactly one atom of {atoms}; this one holds none")),
        (rule("macro = \"x\"\ncall = \"a::b\""), format!("rule `r`: a rule holds exactly one atom of {atoms}; this one holds call, macro")),
        (rule("macro = \"x\"\ntests = true"), "rule `r`: `tests` is gone: test code is what a scope reads; write `code = \"all\"` (or `code = \"tests\"`) in it, `scope = { base = \"...\", code = \"all\" }`".into()),
        (rule("macro = \"x\"\nscope = \"src/\""), "rule `r`: `scope`: `src/` is no scope name, which is lower-case letters, digits and `-`; write a path as `scope = { paths = [\"src/\"] }`".into()),
        (rule("macro = \"x\"\nscope = [\"src/\", \"!src/gen/\"]"), format!("rule `r`: `scope` is a scope name or a table of {scope_keys}; write a path as `scope = {{ paths = [\"src/\"] }}`")),
        (rule("macro = \"x\"\nscope = \"src\""), "rule `r`: no scope `src` is declared: declare `[scope.src]`, or write a path as `scope = { paths = [\"src\"] }`".into()),
        (rule("macro = \"x\"\nscope = { base = \"kotlin\" }"), "rule `r`: no scope `kotlin` is declared: declare `[scope.kotlin]`".into()),
        (rule("macro = \"x\"\nscope = { path = \"src/\" }"), format!("rule `r`: unknown key `path` of `scope`; it holds {scope_keys}")),
        ("[scope.a]\npaths = [\"src/\"]\nexcept = [\"src/gen/\"]\n".into(), "scope `a`: a scope has no `except`: write each excluded path in `paths` with a leading `!`".into()),
        ("[scope.a]\ntests = true\n".into(), "scope `a`: `tests` is gone: write `code = \"all\"` or `code = \"tests\"`".into()),
        ("[scope.a]\npath = \"src/\"\n".into(), format!("scope `a`: unknown key `path`; a scope holds {scope_keys}")),
        ("[scope.App]\npaths = \"src/\"\n".into(), "`scope.App`: a scope's name is lower-case letters, digits and `-`".into()),
        ("[scope.a]\ncode = \"test\"\n".into(), "scope `a`: `code` is one of production, tests and all".into()),
        ("[scope.a]\npaths = []\n".into(), "scope `a`: `paths` is an empty list: write one or more".into()),
        ("[scope.a]\npaths = 1.5\n".into(), "scope `a`: `paths` is a path or a list of paths".into()),
        ("[scope.a]\nbase = \"b\"\n".into(), "scope `a`: no scope `b` is declared: declare `[scope.b]`".into()),
        ("[scope.a]\nany = [\"b\", { base = \"c\" }]\n[scope.b]\n".into(), "scope `a`: no scope `c` is declared: declare `[scope.c]`".into()),
        ("[scope.a]\nany = [1]\n".into(), format!("scope `a`: `any` is a list of scope names or tables of {scope_keys}")),
        ("[scope.a]\nbase = \"b\"\n[scope.b]\nany = [\"a\"]\n".into(), "scope `a`: the scope builds on itself: a → b (`base`) → a (`any`)".into()),
        ("[scope.a]\nnot = \"b\"\n[scope.b]\nbase = \"a\"\n".into(), "scope `a`: the scope builds on itself: a → b (`not`) → a (`base`)".into()),
        (rule("macro = \"x\"\nwhen = { in = \"file\", name = 'main' }"), "rule `r`: `when` holds `name` with `in = \"file\"`: a file is named by a scope".into()),
        ("[scope.a]\nbase = \"a\"\n".into(), "scope `a`: the scope builds on itself: a → a (`base`)".into()),
        ("[scope.a]\nnot = \"b\"\n".into(), "scope `a`: no scope `b` is declared: declare `[scope.b]`".into()),
        ("[scope.a]\nhas = {}\n".into(), format!("scope `a`: `has` holds exactly one atom of {atoms}; this one holds none")),
        ("[scope.a]\ndeclares = { kind = \"class\" }\n".into(), "scope `a`: `declares` needs one of name, type, extends, owner, annotation, not".into()),
        (rule("macro = \"x\"\nwhen = { has = { macro = \"y\" } }"), "rule `r`: `when` needs `in`: write `in = \"function\"`, `\"class\"` or `\"file\"`".into()),
        (rule("macro = \"x\"\nwhen = { in = \"lambda\", has = { macro = \"y\" } }"), "rule `r`: `when.in` is one of function, class and file".into()),
        (rule("macro = \"x\"\nwhen = { in = \"file\" }"), "rule `r`: `when` needs one of name, has, preceded_by, followed_by; a condition names its unit, relates an atom to the hit, or both".into()),
        (rule("macro = \"x\"\nunless = { in = \"file\", has = { macro = \"y\" }, followed_by = { macro = \"z\" } }"), "rule `r`: `unless` holds `has` and `followed_by`: a condition holds one relation".into()),
        (rule("macro = \"x\"\nunless = { in = \"file\", preceded_by = { macro = \"y\" }, followed_by = { macro = \"z\" } }"), "rule `r`: `unless` holds `preceded_by` and `followed_by`: a condition holds one relation".into()),
        (rule("any = [{ macro = \"x\" }, { any = [{ macro = \"y\" }] }]"), format!("rule `r`: unknown key `any` of `any`; it holds one atom of {members}")),
        (rule("any = [{ macro = \"x\", text = \"y\" }]"), format!("rule `r`: `any` holds exactly one atom of {members}; this one holds macro, text")),
        (rule("any = []"), "rule `r`: `any` is an empty list: write one or more".into()),
        (rule("any = { macro = \"x\" }"), format!("rule `r`: `any` is a list of tables of one atom of {members}")),
        (rule("call = { path = \"a::b\", not = \"c::d\" }"), "rule `r`: `call` holds `not` and `path`: `not` leaves out written names: write the call with `name`".into()),
        (rule("call = { name = \"b\", arg = { name = \"x\", at = 1 } }"), "rule `r`: `call.arg` holds exactly one of name, at; this one holds name, at".into()),
        (rule("call = { name = \"b\", arg = { literal = true } }"), "rule `r`: `call.arg` holds exactly one of name, at; this one holds none".into()),
        (rule("call = { name = \"b\", arg = { at = 1, literal = true, text = \"x\" } }"), "rule `r`: `call.arg` holds `literal` and `text`: `text` implies `literal`".into()),
        (rule("call = { name = \"b\", arg = { at = 0 } }"), "rule `r`: `call.arg.at` is a number of 1 or more".into()),
        (rule("declaration = { kind = \"field\", type = \"A\", nullability = \"none\" }"), "rule `r`: `declaration.nullability` is one of any".into()),
        (rule("ref = { path = \"a::b\", name = \"b\" }"), "rule `r`: `ref` holds exactly one of path, name; this one holds path, name".into()),
        (rule("macro = \"x\"\nunless = { in = \"file\", has = { macro = \"y\", text = \"z\" } }"), format!("rule `r`: `unless.has` holds exactly one atom of {atoms}; this one holds macro, text")),
        (rule("macro = \"x\"\nunless = { in = \"file\", has = { macros = \"y\" } }"), format!("rule `r`: unknown key `macros` of `unless.has`; it holds one atom of {atoms}")),
        (rule("macro = \"x\"\nwhen = []"), "rule `r`: `when` is an empty list: write one or more".into()),
        (rule("macro = \"x\"\nrequire = false"), "rule `r`: `require` is `true` or a table of exactly, min and max".into()),
        (rule("macro = \"x\"\nrequire = {}"), "rule `r`: `require` needs one of exactly, min, max; or write `require = true` for at least one hit".into()),
        (rule("macro = \"x\"\nrequire = { exactly = 1, max = 2 }"), "rule `r`: `require` holds `exactly` and `max`: write either `exactly` or `min` and `max`".into()),
        (rule("macro = \"x\"\nrequire = { min = 3, max = 2 }"), "rule `r`: `require` asks for more hits than it allows: `min` is above `max`".into()),
        (rule("macro = \"x\"\nrequire = { min = -1 }"), "rule `r`: `require.min` is a number of 0 or more".into()),
        (rule("macro = \"x\"\nexamples = { bad = [\"x\"] }"), "rule `r`: `examples` needs `lang`: name the language of the samples".into()),
        (rule("macro = \"x\"\nexamples = { lang = \"kotlin\" }"), "rule `r`: `examples` needs one of bad, ok; write the samples the rule finds in `bad` and those it does not in `ok`".into()),
        (rule("call = { path = \"a::b\", name = \"b\" }"), "rule `r`: `call` holds exactly one of path, name; this one holds path, name".into()),
        (rule("call = { arg = { at = 1, literal = true } }"), "rule `r`: `call` holds exactly one of path, name; this one holds none".into()),
        (rule("call = { path = \"a::b\", key = \"literal\" }"), "rule `r`: `key = \"literal\"` is gone: write `arg = { at = 1, literal = true }`".into()),
        ("[scope.a]\ncode = \"all\"\n[scope.b]\n[scope.c]\nbase = [\"a\", \"b\"]\n".into(), "scope `c`: its bases read different code (`a` reads all, `b` reads production): write `code`".into()),
        ("[scope.a]\ncode = \"all\"\n[scope.b]\n[[rule]]\nid = \"r\"\nmessage = \"m\"\nmacro = \"x\"\nscope = { base = [\"a\", \"b\"] }\n".into(), "rule `r`: its bases read different code (`a` reads all, `b` reads production): write `code`".into()),
        (rule("call = { path = \"a::b\", keys = \"literal\" }"), "rule `r`: unknown key `keys` of `call`; it holds path, name, not and arg".into()),
        (rule("call = { name = \"b\", arg = {} }"), "rule `r`: `call.arg` holds exactly one of name, at; this one holds none".into()),
        (rule("call = { name = \"b\", arg = { at = 1, literal = false } }"), "rule `r`: `call.arg.literal` is `true`".into()),
        (rule("call = 1"), "rule `r`: `call` is a path or a list of paths or a table of path, name, not and arg".into()),
        (rule("declaration = { kind = \"field\" }"), "rule `r`: `declaration` needs one of name, type, extends, owner, annotation, not".into()),
        (rule("declaration = { kind = \"enum\", name = \"x\" }"), "rule `r`: `declaration.kind` is one of field, parameter, local, function, class, interface, object and typealias".into()),
        (rule("declaration = { name = \"x\", nested = 1 }"), "rule `r`: `declaration.nested` is true or false".into()),
        (rule("declaration = { not = {} }"), "rule `r`: `declaration.not` needs one of name, type".into()),
        (rule("declaration = \"x\""), "rule `r`: `declaration` is a table of kind, name, type, nested, nullability, extends, owner, annotation and not".into()),
        (rule("literal_match = false"), "rule `r`: `literal_match` is `true` or a table of min_arms".into()),
        (rule("literal_match = { min_arms = 0 }"), "rule `r`: `literal_match.min_arms` is a number of 1 or more".into()),
        (rule("literal_table = false"), "rule `r`: `literal_table` is `true`".into()),
        (rule("text = { in = \"code\" }"), "rule `r`: `text` needs `pattern`".into()),
        (rule("text = { pattern = \"x\", in = \"docs\" }"), "rule `r`: `text.in` is one of code, comment, text and any".into()),
        (rule("ref = { not = \"a::b\" }"), "rule `r`: `ref` holds exactly one of path, name; this one holds none".into()),
        (rule("property_key = { bundles = \"x\" }"), "rule `r`: unknown key `bundles` of `property_key`; it holds bundle".into()),
    ];
    for (text, expected) in cases {
        assert_eq!(errors(&text), std::slice::from_ref(&expected), "{text}");
    }
    // A rule without an id is named by its number; every error of the file is reported, not the first alone.
    assert_eq!(
        errors("[[rule]]\nid = \"ok\"\nmessage = \"m\"\nmacro = \"x\"\n[[rule]]\nmessage = \"m\"\n"),
        ["rule 2: no `id`", "rule 2: a rule holds exactly one atom of call, index, macro, declaration, literal_match, literal_table, text, ref, import, package, any, property_key; this one holds none"]
    );
    // A rule in error is left out; the others read.
    let reading = read("[[rule]]\nid = \"ok\"\nmessage = \"m\"\nmacro = \"x\"\n[[rule]]\nid = \"bad\"\nmessage = \"m\"\n");
    assert_eq!(reading.file.rules.iter().map(|r| r.id.text.as_str()).collect::<Vec<_>>(), ["ok"]);
}

/// An error points at the bytes it is about: an unknown key at the key, a value at the value, a missing key at its
/// table, a name at the name.
#[test]
fn each_error_points_at_its_bytes() {
    let at = |text: &str| -> Vec<String> { read(text).errors.iter().map(|e| text[e.span.clone()].to_string()).collect() };
    assert_eq!(at(&rule("macros = \"x\"")), ["macros"]);
    assert_eq!(at(&rule("macro = \"x\"\nscope = \"src/\"")), ["\"src/\""]);
    assert_eq!(at(&rule("call = { name = \"b\", arg = { at = \"one\" } }")), ["\"one\""]);
    assert_eq!(at(&rule("macro = \"x\"\nwhen = { has = { macro = \"y\" } }")), ["{ has = { macro = \"y\" } }"]);
    assert_eq!(at("[scope.a]\nbase = [\"b\"]\n"), ["\"b\""]);
    assert_eq!(at("[[rule]]\nid = \"a\"\nmessage = \"m\"\nmacro = \"x\"\n[[rule]]\nid = \"a\"\nmessage = \"m\"\nmacro = \"y\"\n"), ["\"a\""]);
    assert_eq!(at("[[rule]]\nmessage = \"m\"\nmacro = \"x\"\n"), ["[[rule]]"]);
    let e = &read("[[rule]\n").errors[0];
    assert!(e.span.start <= 7, "{:?}", e.span);
}

/// Every text keeps the span of its literal, its body is its text, and its language is its key's.
#[test]
fn each_text_keeps_its_span_and_its_language() {
    let text = r#"
[scope.levels]
paths = ["game/levels/"]
lang = "kotlin"
imports = "com::example::tiles"

[[rule]]
id = "tiles-from-atlas"
message = "take a tile from the atlas, so one texture holds every tile"
scope = { base = "levels", module = "game.*" }
call = { name = "Texture.load", arg = { at = 1, text = '\.png$' } }
unless = { in = "function", followed_by = { call = { name = "atlas.pack" } } }
examples = { lang = "kotlin", bad = ['''
Texture.load("grass.png")
'''], ok = ["""atlas.tile(3)"""] }

[[rule]]
id = "typed"
message = "m"
declaration = { kind = "field", name = '^speed$', owner = '^Physics$', type = "Float", extends = "A", annotation = "B", not = { name = "c", type = "D" } }
"#;
    let file = ok(text);
    let texts = file.texts();
    for t in &texts {
        assert_eq!(&text[t.body(text)], t.text, "{t:?}");
    }
    let langs: Vec<(&str, Lang)> = texts.iter().map(|t| (t.text.as_str(), t.lang)).collect();
    assert_eq!(
        langs,
        [
            ("levels", Lang::ScopeName),
            ("game/levels/", Lang::ScopeGlob),
            ("kotlin", Lang::Language),
            ("com::example::tiles", Lang::PathPattern),
            ("tiles-from-atlas", Lang::Id),
            ("take a tile from the atlas, so one texture holds every tile", Lang::Plain),
            ("levels", Lang::ScopeName),
            ("game.*", Lang::ModuleGlob),
            ("Texture.load", Lang::WrittenName),
            ("\\.png$", Lang::Regex),
            ("atlas.pack", Lang::WrittenName),
            ("kotlin", Lang::Language),
            ("Texture.load(\"grass.png\")\n", Lang::Example),
            ("atlas.tile(3)", Lang::Example),
            ("typed", Lang::Id),
            ("m", Lang::Plain),
            ("^speed$", Lang::Regex),
            ("Float", Lang::TypePattern),
            ("A", Lang::TypePattern),
            ("^Physics$", Lang::Regex),
            ("B", Lang::TypePattern),
            ("c", Lang::Regex),
            ("D", Lang::TypePattern),
        ]
    );
    let r = &file.rules[0];
    assert_eq!(&text[r.atom.key_span.clone()], "call");
    assert_eq!(&text[r.span.clone()], "[[rule]]");
    assert_eq!(&text[r.unless[0].related.as_ref().unwrap().relation.span.clone()], "followed_by");
    assert_eq!(&text[r.unless[0].unit.span.clone()], "\"function\"");
    assert_eq!(&text[file.scopes[0].name.span.clone()], "levels");
}

/// The table of keys owns every key once per context, and a shape that names a language names one a highlighter
/// has.
#[test]
fn the_table_holds_each_key_once() {
    // Every field of the typed key enums has exactly one entry, so `Field::def` never misses.
    for field in crate::keys::Field::all() {
        assert_eq!(KEYS.iter().filter(|k| k.field == field).count(), 1, "{field:?}");
    }
    assert_eq!(crate::keys::Field::all().len(), KEYS.len());
    for (i, k) in KEYS.iter().enumerate() {
        assert!(!KEYS[..i].iter().any(|o| o.context == k.context && o.key == k.key), "{:?} `{}` twice", k.context, k.key);
        assert!(!k.doc.is_empty(), "`{}` says nothing", k.key);
        assert!(!matches!(k.context, Context::AtomTable | Context::AnyMember), "an atom table holds the atom keys alone");
    }
    // A rule may not hold a key that is both its own and an atom's.
    for k in Context::Rule.keys() {
        assert_eq!(Context::Rule.keys().filter(|o| o.key == k.key).count(), 1, "`{}`", k.key);
    }
    assert!(matches!(Context::Rule.key("scope").map(|k| k.shape), Some(Shape::Or(_))));
    // Every context of a key is a table the schema defines, reached from the file's top level.
    let reached = crate::schema::contexts();
    for k in KEYS.iter().filter(|k| k.context != Context::Atom) {
        assert!(reached.contains(&k.context), "{:?} is reached by no shape", k.context);
    }
}

/// Every form of the model reads, written as a small web shop's rules; a scope written as a path and an `except`
/// are the errors the model gives them.
#[test]
fn every_form_of_the_model_reads() {
    let model = ok(r#"
[scope.shop]
paths = ["shop/"]
lang = "kotlin"

[scope.handlers]
declares = { extends = "HttpHandler" }

[scope.migrations]
module = "shop.db.*"

[scope.checkout]
lang = "kotlin"
any = [{ paths = ["shop/checkout/"] }, { has = { call = { name = "Payment.charge" } } }]

[scope.payment-users]
imports = "com.example.payment.**"

[[rule]]
id = "lock-released"
message = "release the lock in the function that takes it"
scope = "shop"
call = { name = "mutex.lock" }
unless = { in = "function", followed_by = { call = { name = "mutex.unlock" } } }

[[rule]]
id = "price-rounded"
message = "round to cents before a discount is applied"
scope = "checkout"
call = { name = "Money.of" }
unless = { in = "function", preceded_by = { call = { name = "roundCents" } } }

[[rule]]
id = "secrets-unlogged"
message = "log no line in a file that reads a password"
scope = "payment-users"
call = { name = "log.info" }
when = { in = "file", has = { ref = { name = "password" } } }

[[rule]]
id = "migration-version"
message = "each migration has its `up` step"
scope = "migrations"
require = { min = 1 }
declaration = { kind = "function", owner = 'Migration$', name = '^up$' }

[[rule]]
id = "no-raw-sql"
message = "query through the repository layer"
scope = { base = "shop", not = "migrations" }
ref = "java.sql.**"

[[rule]]
id = "one-server"
message = "start the HTTP server in main alone"
scope = "shop"
call = { name = "startServer" }
require = { exactly = 1 }
examples = { lang = "kotlin", bad = ['''startServer(8080)'''], ok = ['''route("/cart")'''] }

[[rule]]
id = "labels-in-bundle"
message = "add the label to the bundle"
scope = "handlers"
property_key = true

[[rule]]
id = "loose-map-alias"
message = "give a shape of data a class of its own, not a type alias of a loose map"
scope = "shop"
declaration = { kind = "typealias", type = "Map<String, Any>", nullability = "any" }
"#);
    assert_eq!(model.rules.len(), 8);
    assert_eq!(model.rules[1].unless.len() + model.rules[2].when.len(), 2);
    // A rule's scope written as a path, and a scope with `except`: each an error that says the new form.
    assert_eq!(
        errors(&rule("scope = \"shop/legacy/Cart.kt\"\ncall = { name = \"mutex.lock\" }")),
        ["rule `r`: `scope`: `shop/legacy/Cart.kt` is no scope name, which is lower-case letters, digits and `-`; write a path as `scope = { paths = [\"src/\"] }`"]
    );
    assert_eq!(
        errors("[scope.lib-sources]\npaths = [\"libs/*/src/\"]\nexcept = [\"libs/*-fixtures/\"]\n"),
        ["scope `lib-sources`: a scope has no `except`: write each excluded path in `paths` with a leading `!`"]
    );
}

/// The disagreement of `code` stands once, at the scope whose own bases disagree; a scope above it reads it as no code.
#[test]
fn a_code_disagreement_stands_at_its_own_scope() {
    let text = "[scope.a]\ncode = \"all\"\n[scope.b]\n[scope.c]\nbase = [\"a\", \"b\"]\n[scope.d]\nbase = \"c\"\n";
    assert_eq!(errors(text), ["scope `c`: its bases read different code (`a` reads all, `b` reads production): write `code`"]);
}

/// The name checks are linear in the scopes and their references: a chain and a lattice of diamonds of thousands of
/// scopes (the lattice has 2^1000 paths) read in steps that a small multiple of that count bounds.
#[test]
fn the_name_checks_are_linear_in_the_file() {
    let bounded = |text: &str| {
        let (reading, steps) = crate::read::read_counting(text);
        assert!(reading.errors.is_empty(), "{:?}", &reading.errors[..reading.errors.len().min(3)]);
        let scopes = reading.file.scopes.len();
        let references: usize = reading.file.scopes.iter().map(|s| s.scope.names().len()).sum();
        assert!(steps <= 4 * (scopes + references), "{steps} steps for {scopes} scopes and {references} references");
        reading
    };
    let n = 3000;
    let mut chain: String = (0..n).map(|i| format!("[scope.c{i}]\nbase = \"c{}\"\n", i + 1)).collect();
    chain += &format!("[scope.c{n}]\ncode = \"all\"\n");
    let reading = bounded(&chain);
    assert_eq!(reading.file.code_read(&reading.file.scopes[0].scope), CodeRead::Code(Code::All));
    let levels = 1000;
    let mut lattice = String::new();
    for i in 0..levels {
        lattice += &format!("[scope.s{i}]\nbase = [\"a{i}\", \"b{i}\"]\n[scope.a{i}]\nbase = \"s{n}\"\n[scope.b{i}]\nbase = [\"s{n}\", \"s{n}\"]\n", n = i + 1);
    }
    lattice += &format!("[scope.s{levels}]\ncode = \"all\"\n");
    let reading = bounded(&lattice);
    assert_eq!(reading.file.code_read(&reading.file.scopes[0].scope), CodeRead::Code(Code::All));
}

/// A `ref`'s `not` takes the language of its sibling, as the table says (`KeyDef::lang_beside`).
#[test]
fn a_refs_not_reads_as_its_sibling() {
    let langs = |body: &str| ok(&rule(body)).texts().iter().skip(2).map(|t| t.lang).collect::<Vec<_>>();
    assert_eq!(langs(r#"ref = { name = "spawnEnemy", not = "level.spawnEnemy" }"#), [Lang::WrittenName, Lang::WrittenName]);
    assert_eq!(langs(r#"ref = { path = "com::example::gfx::*", not = "com::example::gfx::Color" }"#), [Lang::PathPattern, Lang::PathPattern]);
}

/// No input sets the depth of a recursion: a chain of 200 000 scopes reads on a 1 MB stack, the `code` read of its
/// head walks the chain by an explicit stack, and the steps stay within the linear bound.
#[test]
fn a_long_chain_of_scopes_reads_on_a_small_stack() {
    let n = 200_000;
    let mut text: String = (0..n).map(|i| format!("[scope.c{i}]\nbase = \"c{}\"\n", i + 1)).collect();
    text += &format!("[scope.c{n}]\ncode = \"all\"\n");
    let read = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || {
            let (reading, steps) = crate::read::read_counting(&text);
            assert!(reading.errors.is_empty(), "{:?}", &reading.errors[..reading.errors.len().min(3)]);
            let scopes = reading.file.scopes.len();
            assert!(steps <= 4 * (scopes + n), "{steps} steps for {scopes} scopes");
            reading.file.code_read(&reading.file.scopes[0].scope)
        })
        .unwrap()
        .join()
        .expect("the reader runs on a 1 MB stack");
    assert_eq!(read, CodeRead::Code(Code::All));
}

/// The reader's other walks (a scope's inline `any` tables, an atom's tables, a list's values) follow the TOML
/// nesting, which toml_edit bounds: `const LIMIT: u32 = 80` of its `src/parser/mod.rs` (0.25.21), applied unless its
/// `unbounded` feature is on. A file nested deeper is no TOML; this test fails if the bound goes.
#[test]
fn the_toml_nesting_is_bounded() {
    let nested = |depth: usize| errors(&format!("[scope.b]\n[scope.a]\nany = {}[\"b\"]{}\n", "[{ any = ".repeat(depth), " }]".repeat(depth)));
    assert!(nested(10).is_empty(), "{:?}", nested(10));
    let deep = nested(200);
    assert!(deep.len() == 1 && deep[0].starts_with("the rules file is no TOML") && deep[0].contains("max recursion depth"), "{deep:?}");
}
