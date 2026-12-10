//! The highlighting of Python, by `PyCharm`'s rules: `PyHighlighter` for the tokens, its annotators for the names
//! (`community/python/testData/highlighting/` of intellij-community: `declarations.py`, `builtins.py`,
//! `builtinDecorator.py`, `expressionAsDecorator.py`, `selfHighlightingInInnerFunc.py`,
//! `nestedParamHighlightingInInnerFunc.py`, `localVariables.py`, `matchAndCaseKeywords.py`, `docStrings.py`)

use super::highlight::{
    DECLARATION, DECORATOR, ESCAPE, KEYWORD, LOCAL, PARAMETER, PREDEFINED, PREDEFINED_SYMBOL, SELF, SPECIAL_NAME,
    STRING, escape_length, is_builtin,
};
use crate::highlight::{COMMENT, Role, highlight};
use code_tokens::{Grammar, grammar_of};
use pretty_assertions::assert_eq;

fn style_at(text: &str, needle: &str, occurrence: usize) -> u32 {
    crate::test_support::style_at(Grammar::Python, text, needle, occurrence)
}

/// The styles at the first place of each needle
fn styles(text: &str, needles: &[&str]) -> Vec<u32> {
    needles.iter().map(|needle| style_at(text, needle, 0)).collect()
}

#[test]
fn a_python_file_and_a_stub_have_their_grammars() {
    assert_eq!(grammar_of("pkg/mod.py"), Some(Grammar::Python));
    assert_eq!(grammar_of("pkg/mod.pyi"), Some(Grammar::PythonStub));
    assert!(Grammar::Python.has_tokens() && Grammar::PythonStub.has_tokens(), "Python has its tokens beside its highlighting");
    let stub = "def f(x: int) -> str: ...\n";
    assert_eq!(crate::test_support::style_at(Grammar::PythonStub, stub, "f(", 0), DECLARATION);
}

/// `declarations.py`: a function's name a declaration, a class's plain, a method of the data model a special name, one
/// it does not know (`__made_up__`) a declaration
#[test]
fn a_def_and_a_class_are_declarations() {
    let text = "def foo():\n    pass\n\nclass Moo:\n    def __init__(self):\n        pass\n\n    def __made_up__(self):\n        return None\n";
    assert_eq!(
        styles(text, &["def", "foo", "class", "Moo", "__init__", "self", "__made_up__", "None"]),
        [KEYWORD, DECLARATION, KEYWORD, 0, SPECIAL_NAME, SELF, DECLARATION, KEYWORD]
    );
}

/// `expressionAsDecorator.py`, `spaceBetweenAtAndDecorator.py`: the `@` and a dotted name, the arguments of the call
/// code; after any other expression the `@` alone
#[test]
fn a_decorator_is_its_at_and_its_dotted_name() {
    let text = "@functools.wraps(fn, assigned=(\"x\",))\ndef f():\n    pass\n\n@ foo\ndef g():\n    pass\n\n@foo[1].bar\ndef h():\n    pass\n";
    assert_eq!(
        styles(
            text,
            &["@functools", "functools", ".wraps", "wraps", "fn,", "assigned", "\"x\"", "@ foo", " foo", "foo\n"]
        ),
        [
            DECORATOR,
            DECORATOR,
            DECORATOR,
            DECORATOR,
            0,
            Role::NamedArgument.style(),
            STRING,
            DECORATOR,
            DECORATOR,
            DECORATOR
        ]
    );
    assert_eq!((style_at(text, "@foo[", 0), style_at(text, "foo[", 0), style_at(text, "bar", 0)), (DECORATOR, 0, 0));
}

/// `selfHighlightingInInnerFunc.py`, `builtinDecorator.py`: the first parameter of a method is the instance, in a
/// function nested in the method too; of a `staticmethod` it is a parameter; `cls` of a `classmethod` the class
#[test]
fn the_first_parameter_of_a_method_is_self() {
    let text = "class C:\n    def a(this, x):\n        def inner():\n            this.x = x\n        return this\n\n    @staticmethod\n    def b(y):\n        return y\n\n    @classmethod\n    def c(cls):\n        return cls\n\ndef top(z):\n    return z\n";
    assert_eq!(
        styles(
            text,
            &["this,", "x)", "this.x", "x\n", "return this", "y)", "return y", "cls)", "return cls", "z)", "return z"]
        ),
        [SELF, PARAMETER, SELF, PARAMETER, KEYWORD, PARAMETER, KEYWORD, SELF, KEYWORD, PARAMETER, KEYWORD]
    );
    assert_eq!(
        (style_at(text, "this\n", 0), style_at(text, "y\n", 0), style_at(text, "cls\n", 0), style_at(text, "z\n", 0)),
        (SELF, PARAMETER, SELF, PARAMETER)
    );
    assert_eq!(style_at(text, "staticmethod", 0), DECORATOR, "a built-in decorator is a decorator");
}

/// `kwargs.py`, `nestedParamHighlightingInInnerFunc.py`, `localVariables.py`: the stars of `*args` and `**kwargs` are
/// the parameter's; a parameter of an outer function is one in a nested one; a function's local is a local variable,
/// a module's variable plain
#[test]
fn parameters_and_locals_are_coloured_by_their_scopes() {
    let text = "top = 1\n\ndef outer(a, *args, **kwargs):\n    x = 10\n    def inner(c):\n        return a + c + x + top\n    for i in range(a):\n        print(i, args)\n    return [k for k in kwargs]\n";
    assert_eq!(
        styles(
            text,
            &["top =", "*args", "args,", "**kwargs", "kwargs)", "x = 10", "a + c", "c + x", "x + top", "top\n"]
        ),
        [0, PARAMETER, PARAMETER, PARAMETER, PARAMETER, LOCAL, PARAMETER, PARAMETER, LOCAL, 0]
    );
    assert_eq!(
        styles(text, &["i in", "range", "print", "i, args", "args)\n", "k for", "k in", "kwargs]"]),
        [LOCAL, PREDEFINED_SYMBOL, PREDEFINED_SYMBOL, LOCAL, PARAMETER, LOCAL, LOCAL, PARAMETER]
    );
}

/// `f(x=1)`: a keyword argument's name, not its `=` or its value
#[test]
fn a_keyword_argument_is_a_named_argument() {
    let text = "f(1, x=y, **rest)\n";
    assert_eq!(styles(text, &["x=", "=y", "y,", "rest"]), [Role::NamedArgument.style(), 0, 0, 0]);
}

/// `builtins.py`: a built-in before the module rebinds it is predefined, after it plain; a function sees the module's
/// binding wherever it stands; a name of the data model after a `.` and in a class body a special name, which `PyCharm`
/// colours apart from a built-in
#[test]
fn a_builtin_is_predefined_until_the_file_rebinds_it() {
    let text = "len(\"\")\nlen = []\nlen\n\ndef f():\n    return str(1)\n\nstr = None\n\nclass A(object):\n    __slots__ = ()\n\n    def g(self):\n        return self.__class__, ValueError\n";
    assert_eq!(
        [style_at(text, "len", 0), style_at(text, "len", 1), style_at(text, "len", 2)],
        [PREDEFINED_SYMBOL, 0, 0]
    );
    assert_eq!(
        styles(text, &["str(1)", "str =", "object", "__slots__", "__class__", "ValueError"]),
        [0, 0, PREDEFINED_SYMBOL, SPECIAL_NAME, SPECIAL_NAME, PREDEFINED_SYMBOL]
    );
    let local = "def h():\n    id = 3\n    return id\n";
    assert_eq!(style_at(local, "id\n", 0), LOCAL, "a local named as a built-in is the local");
}

/// The built-ins are ruff's names of the newest Python: a name of 3.15 (`frozendict`) is one, `WindowsError` of one
/// platform too; the attributes of the module `builtins` name the file's own module (`if __name__ == …`), no built-in
#[test]
fn the_builtins_are_ruffs_but_the_attributes_of_a_module() {
    assert!(is_builtin("len") && is_builtin("frozendict") && is_builtin("WindowsError") && is_builtin("__import__"));
    assert!(!is_builtin("__name__") && !is_builtin("__doc__") && !is_builtin("__spec__") && !is_builtin("__file__"));
    let text = "if __name__ == \"__main__\":\n    print(frozendict())\n";
    assert_eq!(styles(text, &["__name__", "print", "frozendict"]), [0, PREDEFINED_SYMBOL, PREDEFINED_SYMBOL]);
}

/// `matchAndCaseKeywords.py`: `match` and `case` are keywords where they open a statement, names elsewhere; `type` of
/// a type alias too
#[test]
fn a_soft_keyword_is_a_keyword_only_where_the_parser_reads_one() {
    let text = "match = 1\nmatch match:\n    case [a, *rest]:\n        pass\n    case _:\n        case(1)\ntype X = int\ntype(x)\n";
    assert_eq!(
        styles(text, &["match =", "match match", "match:", "case [", "case _", "case(1)", "type X", "type(x)"]),
        [0, KEYWORD, 0, KEYWORD, KEYWORD, 0, KEYWORD, PREDEFINED_SYMBOL]
    );
    assert_eq!(style_at(text, "pass", 0), KEYWORD);
}

/// `f"{a!r:>10}"`: the braces, the conversion and the `:` of the format spec in the colour of an escape, the code
/// inside code, `{{` and `}}` string; the same of a t-string, and of a field inside a format spec; the spec of a value
/// a conversion makes a string parsed (`format_spec_*` below)
#[test]
fn the_fields_of_an_f_string_are_coloured_apart_from_its_text() {
    let text = "def f(a, w):\n    return f\"x{{y}} {a!r:>10} {a:{w}} {len(a)=}\", t\"{a}\"\n";
    assert_eq!(
        styles(
            text,
            &[
                "f\"", "x{{", "{{y", "y}}", "{a!", "a!", "!r", "r:", ":>", ">10", "} {a:", "a:{", ":{w", "{w}", "w}}",
                "}} {len", "len"
            ]
        ),
        [
            STRING,
            STRING,
            STRING,
            STRING,
            ESCAPE,
            PARAMETER,
            ESCAPE,
            ESCAPE,
            ESCAPE,
            ESCAPE,
            ESCAPE,
            PARAMETER,
            ESCAPE,
            ESCAPE,
            PARAMETER,
            ESCAPE,
            PREDEFINED_SYMBOL
        ]
    );
    assert_eq!(
        (style_at(text, "t\"", 0), style_at(text, "{a}", 0), style_at(text, "a}\"", 0)),
        (STRING, ESCAPE, PARAMETER)
    );
}

/// The escapes Python reads in a string; none in a raw string; no `\u` in bytes; one it does not know (`\d`) and the
/// `\` before it are the string's
#[test]
fn escapes_follow_the_prefix_of_the_string() {
    let text = "a = \"x\\ny\\u00e9\\N{BULLET}\\d\"\nb = b\"\\n\\u00e9\\x41\"\nc = r\"\\n\"\nd = f\"\\t{a}\"\n";
    assert_eq!(styles(text, &["\\ny", "\\u00e9\\N", "\\N{", "\\d", "y\\"]), [ESCAPE, ESCAPE, ESCAPE, STRING, STRING]);
    assert_eq!(styles(text, &["\\n\\u00e9\\x", "\\u00e9\\x", "\\x41"]), [ESCAPE, STRING, ESCAPE]);
    assert_eq!(style_at(text, "\\n\"\nd", 0), STRING, "a raw string has no escapes");
    assert_eq!(style_at(text, "\\t", 0), ESCAPE);
}

/// `docStrings.py`: the first statement string of a module, a class and a function is a doc comment, its escapes
/// escapes; a later string and an f-string are none
#[test]
fn a_docstring_is_a_doc_comment() {
    let text = "\"\"\"Module.\"\"\"\n\nclass Boo:\n    'Class\\n'\n\ndef foo():\n    \"Func\"\n    \"not\"\n\ndef bar():\n    f\"no\"\n";
    let doc = Role::DocComment.style();
    assert_eq!(
        styles(text, &["\"\"\"Module", "'Class", "\\n'", "\"Func", "\"not", "f\"no", "\"no"]),
        [doc, doc, ESCAPE, doc, STRING, STRING, STRING]
    );
}

#[test]
fn comments_numbers_and_strings_are_the_lexer_s() {
    let text = "#!/usr/bin/env python\nx = 0x1F + 1.5e3 + 2j  # note\ny = 'a' 'b'\n";
    assert_eq!(
        styles(text, &["#!", "0x1F", "1.5e3", "2j", "# note", "'a'", "'b'"]),
        [COMMENT, Role::Number.style(), Role::Number.style(), Role::Number.style(), COMMENT, STRING, STRING]
    );
}

/// A file that does not parse colours what its tokens are and the names of the tree ruff recovered
#[test]
fn a_file_with_a_syntax_error_is_highlighted() {
    let text = "def ok(a):\n    return a\n\ndef broken(:\n    x = 'text'\nclass\n";
    let runs = highlight(Grammar::Python, text).expect("a file that does not parse has a highlighting");
    assert_eq!(runs.line_count(), 7);
    assert_eq!(
        styles(text, &["ok", "return a", "a\n", "broken", "'text'", "class"]),
        [DECLARATION, KEYWORD, PARAMETER, DECLARATION, STRING, KEYWORD]
    );
}

/// A chain or an expression of any length takes no stack; a statement nested past the bound has no highlighting
#[test]
fn a_long_chain_is_highlighted_and_a_too_deep_nesting_is_not() {
    let chain = format!("x = a{}\ny = {}\n", ".f()".repeat(20_000), vec!["1"; 20_000].join(" + "));
    let runs = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || highlight(Grammar::Python, &chain).map(|it| it.line_count()))
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(runs, Some(3));
    let mut deep = String::new();
    for level in 0..300 {
        deep.push_str(&" ".repeat(level));
        deep.push_str("if x:\n");
    }
    deep.push_str(&" ".repeat(300));
    deep.push_str("pass\n");
    assert_eq!(highlight(Grammar::Python, &deep), None);
}

/// The highlighting of `text` on a thread with a build worker's 2 MiB of stack: a stack overflow aborts the test
fn highlight_on_a_worker(text: String) -> Option<usize> {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || highlight(Grammar::Python, &text).map(|it| it.line_count()))
        .unwrap()
        .join()
        .unwrap()
}

/// ruff's parser recurses once a level: a file nested past what a worker's stack holds parses on a thread of its own,
/// and a file nested past `python_syntax::nesting::MAX_LEVELS` has no highlighting, so neither overflows the stack
#[test]
fn a_deep_nesting_takes_no_stack_of_the_caller() {
    let mut f_string = String::from("0");
    for level in 0..2_000 {
        let quote = if level % 2 == 0 { '"' } else { '\'' };
        f_string = format!("f{quote}{{{f_string}}}{quote}");
    }
    for deep in [
        format!("x = {}0{}\n", "(".repeat(20_000), ")".repeat(20_000)),
        format!("x = {}0{}\n", "f(".repeat(20_000), ")".repeat(20_000)),
        format!("x = {}0\n", "not ".repeat(20_000)),
        format!("x = {}0\n", "-".repeat(20_000)),
        format!("x = a{}\n", " ** a".repeat(20_000)),
        format!("x = {}0\n", "a if b else ".repeat(10_000)),
        format!("x = {f_string}\n"),
    ] {
        let head = deep[..12].to_string();
        assert_eq!(highlight_on_a_worker(deep), Some(2), "{head}");
    }
    assert_eq!(highlight_on_a_worker(format!("x = {}0\n", "lambda: ".repeat(40_000))), None);
}

/// A `\N{` scans for its `}` within the longest name: a `}` past that window is not found, so a string of unclosed
/// ones takes linear time (`linearity::a_string_of_unclosed_name_escapes_takes_linear_time` times it)
#[test]
fn an_unclosed_name_escape_scans_a_bounded_window() {
    assert_eq!(escape_length(b"\\N{BULLET}x", false), Some(10));
    let long = format!("\\N{{{}}}", "A".repeat(1_000));
    assert_eq!(escape_length(long.as_bytes(), false), None, "no name is 1 000 bytes long");
    assert!(highlight(Grammar::Python, &format!("x = \"{}\"\n", "\\N{".repeat(1_000))).is_some());
}

#[test]
fn the_name_tables_are_sorted() {
    assert!(PREDEFINED.is_sorted(), "PREDEFINED is searched by halves");
}

const DOC: u32 = Role::DocComment.style();
const DOC_TAG: u32 = Role::DocTag.style();
const NUMBER: u32 = Role::Number.style();

/// `PyDocStringHighlightingAnnotator`: the field tags of reST (`:param` alone, without its name or its closing `:`; a
/// tag a letter follows is none), the roles and the directives of Sphinx's Python domain; the role `:type:` over the
/// field tag `:type`; a line end in the source starts a directive's line, a `\n` escape does not
#[test]
fn a_docstring_has_its_tags() {
    let text = "def f(x):\n    \"\"\"Sum.\n\n    :param x: see :class:`Foo`, :py:meth:`Foo.bar` and :ref:`r`\n    :paramx: none\n    :rtype: int\n    :type:`T`\n    .. py:class:: Foo\n    \\n.. class:: Bar\n    \"\"\"\n";
    assert_eq!(
        styles(
            text,
            &[
                ":param x",
                "param x",
                " x:",
                "x: see",
                ": see",
                ":class:",
                "class:`",
                "`Foo`",
                ":py:meth:",
                "`Foo.bar",
                ":ref:",
                ":paramx",
                ":rtype",
                ": int",
                ":type:`",
                ":`T",
                "`T`",
                "    .. py",
                ".. py:class::",
                "::",
                ":: Foo",
                " Foo\n",
                ".. class::"
            ]
        ),
        [
            DOC_TAG, DOC_TAG, DOC, DOC, DOC, DOC_TAG, DOC_TAG, DOC, DOC_TAG, DOC, DOC, DOC, DOC_TAG, DOC, DOC_TAG,
            DOC_TAG, DOC, DOC, DOC_TAG, DOC_TAG, DOC_TAG, DOC, DOC
        ]
    );
    assert_eq!(style_at(text, "\\n", 0), ESCAPE);
}

/// A directive starts a line of a part's content: right after the quotes and the prefix too; a role of a comment is a
/// tag, a field tag there is not
#[test]
fn a_tag_stands_in_the_content_of_a_part_and_in_a_comment() {
    let text = "R\"\"\".. py:function:: f\"\"\"\n# see :func:`f`, :param x\n";
    assert_eq!(styles(text, &["R\"", ".. py:", "f\"\"\""]), [DOC, DOC_TAG, DOC]);
    assert_eq!(styles(text, &["# see", ":func:", "`f`", ":param"]), [COMMENT, DOC_TAG, COMMENT, COMMENT]);
}

/// `__docformat__` names the format of the docstrings: `NumPy` and `Google` in any case have no reST field tags,
/// `epytext` (no format `PyCharm` knows) and `Plain` leave reST; the roles of Sphinx are tags in every format
#[test]
fn the_docformat_of_a_module_names_the_format_of_its_docstrings() {
    let docstring = "\"\"\":param x: :class:`A`\"\"\"\n";
    for (docformat, field_tag) in [("Google en", DOC), ("numpy", DOC), ("epytext", DOC_TAG), ("plain", DOC_TAG)] {
        let text = format!("{docstring}if True:\n    __docformat__ = \"{docformat}\"\n");
        assert_eq!(styles(&text, &[":param", ":class:"]), [field_tag, DOC_TAG], "{docformat}");
    }
    let in_a_function = format!("{docstring}def f():\n    __docformat__ = \"google\"\n");
    assert_eq!(style_at(&in_a_function, ":param", 0), DOC_TAG, "a function's __docformat__ is no module's");
}

/// `isVariableDocString`: a string after an assignment of a module or a class has the tags of a docstring, of a
/// function only after an attribute of the instance or when it holds `type:`; a string assigned to `__doc__` is a
/// docstring
#[test]
fn a_string_after_an_assignment_has_the_tags_of_a_docstring() {
    let text = "x = 1\n\":param a:\"\n\nclass C:\n    y = 2\n    \":param b:\"\n\n    def m(self):\n        self.z = 3\n        \":param c:\"\n        w = 4\n        \":param d:\"\n        v = 5\n        \":param e: type: int\"\n\n__doc__ = \":param f:\"\n";
    assert_eq!(
        styles(text, &[":param a", ":param b", ":param c", ":param d", ":param e", ":param f", "\":param f"]),
        [DOC_TAG, DOC_TAG, DOC_TAG, STRING, DOC_TAG, DOC_TAG, DOC]
    );
    assert_eq!(styles(text, &["\":param a", " a:"]), [STRING, STRING], "the string stays a string");
}

/// `PyFStringFormatSpecAnnotator`: a width's and a precision's digits a number, an alignment, a sign, the flags and a
/// type at the end an escape, a fill plain, when the value is a string or a number: here by a conversion, a literal or
/// a call of a built-in that answers one (`PyFStringFormatSpecHighlightingTest`)
#[test]
fn a_format_spec_is_coloured_when_its_value_is_a_string_or_a_number() {
    let text = "def f(a):\n    return f\"{a!r:>10} {a:>10} {len(a):05,d} {1.5:+.2f} {-1:x}\", t\"{'s':*^8s}\"\n";
    assert_eq!(
        styles(text, &[">10}", "10}", ">10} {len", "05,d", "5,d", ",d", "d} {1", "+.2f", ".2f", "2f", "f} {-1", "x}"]),
        [ESCAPE, NUMBER, STRING, ESCAPE, NUMBER, ESCAPE, ESCAPE, ESCAPE, ESCAPE, NUMBER, ESCAPE, ESCAPE]
    );
    assert_eq!(styles(text, &["*^8s", "^8s", "8s", "s}\""]), [STRING, ESCAPE, NUMBER, ESCAPE], "a t-string's field");
}

/// No type, no spec: a name, bytes (which take no spec), a rebound built-in; each field reads the literal text of its
/// own spec, a field nested in a spec too; a multi-byte fill and text before it
#[test]
fn a_format_spec_of_no_known_type_stays_a_string() {
    let text = "def f(n, len):\n    return f\"{n:5} {b'':>10} {b''!r:>9} {len(n):6} {n:{1:03d}} {1:>{n:04d}.2f} \u{1F600}{'a':\u{e9}>7}\"\n";
    assert_eq!(
        styles(text, &["5}", ">10", ">9", "6}", "03d", "3d", "04d", ">{n", ".2f", "2f", "\u{e9}>", ">7", "7}"]),
        [STRING, STRING, ESCAPE, STRING, ESCAPE, NUMBER, STRING, ESCAPE, ESCAPE, NUMBER, STRING, ESCAPE, NUMBER]
    );
}

/// The review's cases: a width's digits after an escape stay the width's; `f.__doc__` and an annotated `__doc__` are
/// docstrings, a second target named `__doc__` is not; `self` of an outer method is no instance of a nested function,
/// an unpacked attribute of the method's own is; `id`, `input`, `any` answer an int, a str, a bool
#[test]
fn the_edges_of_spans_docstrings_and_known_values() {
    let spec = "x = f\"{1:\\x3012d} {id(x):08x} {input():>4} {any(x):^3}\"\n";
    assert_eq!(
        styles(spec, &["\\x30", "12d", "2d", "d}", "08x", ">4", "^3"]),
        [ESCAPE, NUMBER, NUMBER, ESCAPE, ESCAPE, ESCAPE, ESCAPE]
    );
    let doc =
        "def f(): pass\nf.__doc__ = \":param a:\"\n__doc__: str = \":param b:\"\nother = __doc__ = \":param c:\"\n";
    assert_eq!(styles(doc, &["\":param a", "\":param b", "\":param c", ":param c"]), [DOC, DOC, STRING, STRING]);
    assert_eq!(style_at("(f.__doc__) = \":param d:\"\n", "\":param", 0), STRING, "a target in parentheses");
    let method = "class C:\n    def m(self, pair):\n        def inner():\n            self.x = 1\n            \":param x:\"\n        self.a, self.b = pair\n        \":param a:\"\n";
    assert_eq!(styles(method, &[":param x", ":param a"]), [STRING, DOC_TAG]);
}

/// `__docformat__`: its first non-empty word; a target unpacked from a tuple of values of its length
#[test]
fn the_docformat_is_read_from_its_first_word_and_an_unpacked_target() {
    let docstring = "\"\"\":param x:\"\"\"\n";
    for assignment in ["__docformat__ = \" Google en\"", "__docformat__, language = \"numpy\", \"en\""] {
        assert_eq!(style_at(&format!("{docstring}{assignment}\n"), ":param", 0), DOC, "{assignment}");
    }
    assert_eq!(style_at(&format!("{docstring}__docformat__, lang = pair\n"), ":param", 0), DOC_TAG);
    for unknown in ["__docformat__, lang = [\"Google\", \"en\"]", "a, __docformat__, b = *(), \"Google\", *x"] {
        assert_eq!(style_at(&format!("{docstring}{unknown}\n"), ":param", 0), DOC_TAG, "{unknown}");
    }
    assert_eq!(style_at("\"\"\":param\u{b2} :param\u{e9}\"\"\"\n", ":param", 0), DOC_TAG, "a superscript is no digit");
    assert_eq!(style_at("\"\"\":param\u{b2} :param\u{e9}\"\"\"\n", ":param", 1), DOC, "a letter is one");
}

/// The tests that time the highlighting: a loaded host's clock fails them, so they are the heavy set's
/// (`test(/::linearity::/)` of `.config/nextest.toml`), which CI runs where a push changes `psi-syntax/crates/`.
mod linearity {
    use super::*;

    /// A string of unclosed `\N{` takes linear time: each scans a bounded window
    /// (`an_unclosed_name_escape_scans_a_bounded_window`)
    #[test]
    fn a_string_of_unclosed_name_escapes_takes_linear_time() {
        let unclosed = |count: usize| format!("x = \"{}\"\n", "\\N{".repeat(count));
        let cost = |count: usize| {
            let text = unclosed(count);
            (0..3)
                .map(|_| {
                    let started = std::time::Instant::now();
                    assert!(highlight(Grammar::Python, &text).is_some());
                    started.elapsed()
                })
                .min()
                .unwrap()
        };
        assert_linear(cost, "escapes");
    }

    /// Many tags in a string with no escape take linear time: the escapes of a token are scanned once
    #[test]
    fn many_tags_in_a_string_take_linear_time() {
        let cost = |count: usize| {
            let text = format!("\"\"\"{}\"\"\"\n", ":param x ".repeat(count));
            let started = std::time::Instant::now();
            highlight(Grammar::Python, &text).unwrap();
            started.elapsed()
        };
        assert_linear(cost, "tags");
    }

    /// Asserts that `cost` of 100 000 pieces is within three times its cost of 50 000 (times `PSI_SYNTAX_TIME_SCALE`
    /// on a slow host)
    fn assert_linear(cost: impl Fn(usize) -> std::time::Duration, pieces: &str) {
        let slack: u32 = std::env::var("PSI_SYNTAX_TIME_SCALE").ok().and_then(|it| it.parse().ok()).unwrap_or(1);
        let (single, double) = (cost(50_000), cost(100_000));
        assert!(
            double < single * (3 * slack) + std::time::Duration::from_millis(20 * u64::from(slack)),
            "{single:?} for 50 000 {pieces}, {double:?} for 100 000"
        );
    }
}
