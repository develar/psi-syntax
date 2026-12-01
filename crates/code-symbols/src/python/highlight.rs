//! The highlighting of a Python file or stub from ruff's tokens and tree, after `PyCharm`: what its lexer colours
//! (`PyHighlighter`) and what its annotators colour by the syntax and the scopes of the file, without resolving an
//! import (`PyHighlightingAnnotator`, `PyBuiltinHighlightingAnnotator`).
//!
//! - **Tokens** are the parse's: a keyword where the parser read one (a soft keyword, `match`, `case`, `type`, `lazy`,
//!   is a name where it names something), a number, a string with its escapes (none in a raw string; no `\u`, `\U` or
//!   `\N{…}` in bytes; an escape Python does not know stays string), an f-string's and a t-string's text with its
//!   escapes, `{{` and `}}` string; a comment.
//! - **Declarations**: a function's name (a method of the data model, `__init__`, a special name), a class's name
//!   plain; a decorator, its `@` and its dotted name, the arguments of its call code; a docstring, the first statement
//!   of a module, a class or a function that is a string, a doc comment.
//! - **Names by their scopes** (Python's: a function's, a lambda's and a comprehension's names bind in all of it, a
//!   class body binds nothing its methods see, a `global` or `nonlocal` name is the outer one): a parameter at its
//!   declaration and its uses, also in a nested function; the first parameter of a method that is no `staticmethod`
//!   (`self`, `cls`) a self value; a local of a function a local variable; a type parameter. A name the file does not
//!   bind where it is used (a module-level binding counts from its first place on at module level, everywhere inside a
//!   function) that is a built-in (`BUILTINS`: `len`, `ValueError`) a predefined symbol; a name of the data model
//!   (`PREDEFINED`) after a `.` or in a class body a special name, as `PyCharm` colours them apart. A keyword argument's name (`f(x=1)`) a named argument.
//! - **Interpolations**: the `{` and `}` of an f-string's or a t-string's field, its conversion (`!r`) and the `:` of
//!   its format spec in the colour of an escape, as `PyCharm`'s fragment colours fall back to it; the code inside is code.
//!
//! One walk of the tree marks the names by the start of their token (`Marks`), one pass over the tokens in the order of
//! the text paints them. The walk takes no stack for an expression (a chain of any length is a loop over the heap); a
//! statement nested deeper than `MAX_DEPTH` has no highlighting.

use crate::highlight::lines::{Builder, LineRuns};
use crate::highlight::{COMMENT, Role};
use code_tokens::Grammar;
use python_syntax::ruff_python_ast::token::{Token, TokenKind};
use python_syntax::ruff_python_ast::visitor::{self, Visitor};
use python_syntax::ruff_python_ast::{
    self as ast, Comprehension, ConversionFlag, ExceptHandler, Expr, ExprContext, InterpolatedStringElement,
    InterpolatedStringElements, Parameters, Pattern, Stmt, TypeParam, TypeParams,
};
use python_syntax::ruff_text_size::{Ranged, TextRange};
use std::collections::HashMap;

pub(super) const KEYWORD: u32 = Role::Keyword.style();
pub(super) const STRING: u32 = Role::String.style();
pub(super) const ESCAPE: u32 = Role::Escape.style();
const DOC: u32 = Role::DocComment.style();
pub(super) const DECLARATION: u32 = Role::FunctionDeclaration.style();
pub(super) const DECORATOR: u32 = Role::Annotation.style();
pub(super) const PARAMETER: u32 = Role::Parameter.style();
pub(super) const SELF: u32 = Role::SelfValue.style();
pub(super) const LOCAL: u32 = Role::LocalVariable.style();
const TYPE_PARAMETER: u32 = Role::TypeParameter.style();
const NAMED_ARGUMENT: u32 = Role::NamedArgument.style();
pub(super) const PREDEFINED_SYMBOL: u32 = Role::PredefinedSymbol.style();
pub(super) const SPECIAL_NAME: u32 = Role::SpecialName.style();

/// The statements a walk nests at most: a module whose blocks, functions and patterns go deeper has no highlighting.
/// Code nests a few levels (`CPython` stops at 100 indents); the bound keeps the walk's own recursion within
/// `psi_builder::stack::STACK`
const MAX_DEPTH: u32 = 200;

/// The names of `builtins` that a file uses without importing them, as Python 3.14 has them (`dir(builtins)` without
/// the private ones), sorted for a binary search
pub(super) const BUILTINS: &[&str] = &[
    "ArithmeticError",
    "AssertionError",
    "AttributeError",
    "BaseException",
    "BaseExceptionGroup",
    "BlockingIOError",
    "BrokenPipeError",
    "BufferError",
    "BytesWarning",
    "ChildProcessError",
    "ConnectionAbortedError",
    "ConnectionError",
    "ConnectionRefusedError",
    "ConnectionResetError",
    "DeprecationWarning",
    "EOFError",
    "Ellipsis",
    "EncodingWarning",
    "EnvironmentError",
    "Exception",
    "ExceptionGroup",
    "FileExistsError",
    "FileNotFoundError",
    "FloatingPointError",
    "FutureWarning",
    "GeneratorExit",
    "IOError",
    "ImportError",
    "ImportWarning",
    "IndentationError",
    "IndexError",
    "InterruptedError",
    "IsADirectoryError",
    "KeyError",
    "KeyboardInterrupt",
    "LookupError",
    "MemoryError",
    "ModuleNotFoundError",
    "NameError",
    "NotADirectoryError",
    "NotImplemented",
    "NotImplementedError",
    "OSError",
    "OverflowError",
    "PendingDeprecationWarning",
    "PermissionError",
    "ProcessLookupError",
    "PythonFinalizationError",
    "RecursionError",
    "ReferenceError",
    "ResourceWarning",
    "RuntimeError",
    "RuntimeWarning",
    "StopAsyncIteration",
    "StopIteration",
    "SyntaxError",
    "SyntaxWarning",
    "SystemError",
    "SystemExit",
    "TabError",
    "TimeoutError",
    "TypeError",
    "UnboundLocalError",
    "UnicodeDecodeError",
    "UnicodeEncodeError",
    "UnicodeError",
    "UnicodeTranslateError",
    "UnicodeWarning",
    "UserWarning",
    "ValueError",
    "Warning",
    "WindowsError",
    "ZeroDivisionError",
    "__build_class__",
    "__debug__",
    "__import__",
    "abs",
    "aiter",
    "all",
    "anext",
    "any",
    "ascii",
    "bin",
    "bool",
    "breakpoint",
    "bytearray",
    "bytes",
    "callable",
    "chr",
    "classmethod",
    "compile",
    "complex",
    "copyright",
    "credits",
    "delattr",
    "dict",
    "dir",
    "divmod",
    "enumerate",
    "eval",
    "exec",
    "exit",
    "filter",
    "float",
    "format",
    "frozenset",
    "getattr",
    "globals",
    "hasattr",
    "hash",
    "help",
    "hex",
    "id",
    "input",
    "int",
    "isinstance",
    "issubclass",
    "iter",
    "len",
    "license",
    "list",
    "locals",
    "map",
    "max",
    "memoryview",
    "min",
    "next",
    "object",
    "oct",
    "open",
    "ord",
    "pow",
    "print",
    "property",
    "quit",
    "range",
    "repr",
    "reversed",
    "round",
    "set",
    "setattr",
    "slice",
    "sorted",
    "staticmethod",
    "str",
    "sum",
    "super",
    "tuple",
    "type",
    "vars",
    "zip",
];

/// The names of the data model and the special attributes `PyCharm` colours as predefined (`PyNames.getBuiltinMethods`,
/// `PyNames.UNDERSCORED_ATTRIBUTES`): a method's declaration, a name after a `.` or in a class body; sorted
pub(super) const PREDEFINED: &[&str] = &[
    "__abs__",
    "__add__",
    "__aenter__",
    "__aexit__",
    "__aiter__",
    "__all__",
    "__and__",
    "__anext__",
    "__annotations__",
    "__author__",
    "__await__",
    "__bases__",
    "__bool__",
    "__buffer__",
    "__bytes__",
    "__call__",
    "__ceil__",
    "__class__",
    "__class_getitem__",
    "__closure__",
    "__cmp__",
    "__code__",
    "__coerce__",
    "__complex__",
    "__contains__",
    "__copy__",
    "__deepcopy__",
    "__defaults__",
    "__del__",
    "__delattr__",
    "__delete__",
    "__delitem__",
    "__delslice__",
    "__dict__",
    "__dir__",
    "__div__",
    "__divmod__",
    "__doc__",
    "__docformat__",
    "__enter__",
    "__eq__",
    "__exit__",
    "__file__",
    "__float__",
    "__floor__",
    "__floordiv__",
    "__format__",
    "__fspath__",
    "__func__",
    "__ge__",
    "__get__",
    "__getattr__",
    "__getattribute__",
    "__getinitargs__",
    "__getitem__",
    "__getnewargs__",
    "__getnewargs_ex__",
    "__getslice__",
    "__getstate__",
    "__globals__",
    "__gt__",
    "__hash__",
    "__hex__",
    "__iadd__",
    "__iand__",
    "__idiv__",
    "__ifloordiv__",
    "__ilshift__",
    "__imatmul__",
    "__imod__",
    "__imul__",
    "__index__",
    "__init__",
    "__init_subclass__",
    "__instancecheck__",
    "__int__",
    "__invert__",
    "__ior__",
    "__ipow__",
    "__irshift__",
    "__isub__",
    "__iter__",
    "__itruediv__",
    "__ixor__",
    "__kwdefaults__",
    "__le__",
    "__len__",
    "__length_hint__",
    "__long__",
    "__lshift__",
    "__lt__",
    "__matmul__",
    "__members__",
    "__metaclass__",
    "__missing__",
    "__mod__",
    "__module__",
    "__mro__",
    "__mro_entries__",
    "__mul__",
    "__name__",
    "__ne__",
    "__neg__",
    "__new__",
    "__next__",
    "__nonzero__",
    "__oct__",
    "__or__",
    "__path__",
    "__pos__",
    "__pow__",
    "__prepare__",
    "__qualname__",
    "__radd__",
    "__rand__",
    "__rdiv__",
    "__rdivmod__",
    "__reduce__",
    "__reduce_ex__",
    "__release_buffer__",
    "__repr__",
    "__reversed__",
    "__rfloordiv__",
    "__rlshift__",
    "__rmatmul__",
    "__rmod__",
    "__rmul__",
    "__ror__",
    "__round__",
    "__rpow__",
    "__rrshift__",
    "__rshift__",
    "__rsub__",
    "__rtruediv__",
    "__rxor__",
    "__self__",
    "__set__",
    "__set_name__",
    "__setattr__",
    "__setitem__",
    "__setslice__",
    "__setstate__",
    "__sizeof__",
    "__slots__",
    "__str__",
    "__sub__",
    "__subclasscheck__",
    "__subclasshook__",
    "__truediv__",
    "__trunc__",
    "__unicode__",
    "__version__",
    "__xor__",
];

/// The highlighting of `text` read by `grammar` (`.py` or `.pyi`, its size within `highlight::MAX_BYTES`); `None` for
/// a module whose statements nest deeper than `MAX_DEPTH` or whose code nests deeper than
/// `python_syntax::nesting::MAX_LEVELS`. Any text parses: a syntax error colours what its tokens are. The parse, the
/// walk and the drop of the tree run where the stack holds their recursion (`python_syntax::nesting::run`).
pub(crate) fn highlight(grammar: Grammar, text: &str) -> Option<LineRuns> {
    python_syntax::nesting::run(text, || highlight_here(grammar, text)).flatten()
}

/// `highlight` on the calling thread's stack
fn highlight_here(grammar: Grammar, text: &str) -> Option<LineRuns> {
    let parsed = code_tokens::python::parse(grammar, text);
    let mut marks = Marks::new(text);
    marks.module(&parsed.syntax().body);
    if marks.too_deep {
        return None;
    }
    let mut out = LineRuns::builder(text);
    paint(&mut out, text, parsed.tokens(), marks);
    Some(out.finish())
}

/// A name of `BUILTINS`
fn is_builtin(name: &str) -> bool {
    BUILTINS.binary_search(&name).is_ok()
}

/// A name of `PREDEFINED`
fn is_predefined(name: &str) -> bool {
    name.starts_with("__") && PREDEFINED.binary_search(&name).is_ok()
}

/// Paints the tokens in the order of the text: a marked one by its mark, else by its kind; a decorator's region whole
fn paint(out: &mut Builder<'_>, text: &str, tokens: &[Token], mut marks: Marks<'_>) {
    // stable: of two marks at one place the later one wins
    marks.styles.sort_by_key(|it| it.0);
    marks.regions.sort_unstable();
    let (mut mark, mut region) = (0, 0);
    let mut previous_region = None;
    for token in tokens {
        let kind = token.kind();
        if matches!(
            kind,
            TokenKind::Newline
                | TokenKind::NonLogicalNewline
                | TokenKind::Indent
                | TokenKind::Dedent
                | TokenKind::EndOfFile
        ) {
            continue;
        }
        let range = token.range();
        let (start, end) = (range.start().to_u32(), range.end().to_u32());
        while marks.regions.get(region).is_some_and(|it| it.1 <= start) {
            region += 1;
        }
        let in_region = marks.regions.get(region).filter(|it| it.0 <= start).map(|it| it.0);
        // the text between two tokens of one decorator is the decorator's (`@ foo`)
        let gap = if in_region.is_some() && in_region == previous_region { DECORATOR } else { 0 };
        previous_region = in_region;
        out.push(start as usize, gap);
        while marks.styles.get(mark).is_some_and(|it| it.0 < start) {
            mark += 1;
        }
        let mut marked = None;
        while let Some(&(_, style)) = marks.styles.get(mark).filter(|it| it.0 == start) {
            marked = Some(style);
            mark += 1;
        }
        let slice = text.get(start as usize..end as usize).unwrap_or_default();
        match kind {
            _ if in_region.is_some() && marked.is_none() => out.push(end as usize, DECORATOR),
            TokenKind::String | TokenKind::FStringMiddle | TokenKind::TStringMiddle => {
                let base = if marked == Some(DOC) { DOC } else { STRING };
                let escapes = token.string_flags().map_or(Escapes::Text, |flags| {
                    if flags.is_raw_string() {
                        Escapes::None
                    } else if flags.is_byte_string() {
                        Escapes::Bytes
                    } else {
                        Escapes::Text
                    }
                });
                paint_string(out, start as usize, slice, base, escapes);
            }
            _ if marked.is_some() => out.push(end as usize, marked.unwrap_or_default()),
            TokenKind::Comment => out.push(end as usize, COMMENT),
            TokenKind::Int | TokenKind::Float | TokenKind::Complex => {
                out.push(end as usize, Role::Number.style());
            }
            TokenKind::FStringStart | TokenKind::FStringEnd | TokenKind::TStringStart | TokenKind::TStringEnd => {
                out.push(end as usize, STRING);
            }
            kind if kind.is_keyword() => out.push(end as usize, KEYWORD),
            _ => out.push(end as usize, 0),
        }
    }
}

/// The escapes a string's text has
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Escapes {
    /// A raw string: none
    None,
    /// Bytes: no `\u`, `\U` or `\N{…}`
    Bytes,
    Text,
}

/// Paints a string token (`text` at byte `start`, its prefix and quotes included) in `base`, its escapes in theirs
fn paint_string(out: &mut Builder<'_>, start: usize, text: &str, base: u32, escapes: Escapes) {
    let bytes = text.as_bytes();
    let mut index = 0;
    while escapes != Escapes::None && index < bytes.len() {
        if bytes[index] != b'\\' {
            index += 1;
            continue;
        }
        let length = escape_length(&bytes[index..], escapes == Escapes::Bytes);
        // an escape Python does not know is the string's: skip the backslash and the character it would escape
        let end = (index + length.unwrap_or(2)).min(bytes.len());
        let end = (end..=bytes.len()).find(|&it| text.is_char_boundary(it)).unwrap_or(bytes.len());
        if length.is_some() {
            out.push(start + index, base);
            out.push(start + end, ESCAPE);
        }
        index = end;
    }
    out.push(start + bytes.len(), base);
}

/// The longest name a `\N{…}` escape may hold: the longest Unicode character name has 88 bytes, and an alias is shorter.
const MAX_NAME: usize = 128;

/// The length of the escape at the start of `rest` (its `\\` first) as Python reads it, `None` for one it does not know
pub(super) fn escape_length(rest: &[u8], bytes: bool) -> Option<usize> {
    let hex = |count: usize| rest.len() >= 2 + count && rest[2..2 + count].iter().all(u8::is_ascii_hexdigit);
    match *rest.get(1)? {
        b'\n' | b'\\' | b'\'' | b'"' | b'a' | b'b' | b'f' | b'n' | b'r' | b't' | b'v' => Some(2),
        b'\r' => Some(if rest.get(2) == Some(&b'\n') { 3 } else { 2 }),
        b'0'..=b'7' => Some(1 + rest[1..].iter().take(3).take_while(|it| (b'0'..=b'7').contains(*it)).count()),
        b'x' if hex(2) => Some(4),
        b'u' if !bytes && hex(4) => Some(6),
        b'U' if !bytes && hex(8) => Some(10),
        b'N' if !bytes && rest.get(2) == Some(&b'{') => {
            // A name is short, so the scan stops within `MAX_NAME`: a string of unclosed `\N{` takes linear time.
            let window = &rest[..rest.len().min(3 + MAX_NAME + 1)];
            let close = window.iter().position(|it| matches!(it, b'}' | b'\n'))?;
            (rest[close] == b'}' && close > 3).then_some(close + 1)
        }
        _ => None,
    }
}

/// What a scope is to a name used inside it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Module,
    /// A class body: its names are seen in it alone, from their first binding on
    Class,
    /// A function, a lambda or a comprehension: its names are its own in all of it
    Function,
}

/// A name a scope binds: its style at its uses, and where it is first bound
#[derive(Debug, Clone, Copy)]
struct Binding {
    style: u32,
    at: u32,
}

#[derive(Debug)]
struct Scope<'t> {
    kind: Kind,
    names: HashMap<&'t str, Binding>,
}

/// A piece of the walk of an expression, which runs over the heap: an expression, the scope of a lambda or of a
/// comprehension to open, the scope to close
enum Work<'a> {
    Expr(&'a Expr),
    Lambda(&'a Parameters),
    Comprehension(&'a [Comprehension]),
    Pop,
}

/// The styles of the names of the tree by the start of their token, and the regions a decorator colours
struct Marks<'t> {
    text: &'t str,
    /// (the start of a token, its style)
    styles: Vec<(u32, u32)>,
    /// The decorators, `@` to the end of their dotted name
    regions: Vec<(u32, u32)>,
    scopes: Vec<Scope<'t>>,
    /// The statement being walked stands in a class body, so a `def` is a method
    in_class: bool,
    depth: u32,
    too_deep: bool,
    /// The walk of an expression, kept between them
    work: Vec<Work<'t>>,
}

impl<'t> Marks<'t> {
    fn new(text: &'t str) -> Self {
        Self {
            text,
            styles: Vec::with_capacity(text.len() / 32),
            regions: Vec::new(),
            scopes: Vec::new(),
            in_class: false,
            depth: 0,
            too_deep: false,
            work: Vec::new(),
        }
    }

    fn text_of(&self, range: TextRange) -> &'t str {
        let text: &'t str = self.text;
        text.get(range.start().to_usize()..range.end().to_usize()).unwrap_or_default()
    }

    fn mark(&mut self, range: TextRange, style: u32) {
        if style != 0 {
            self.styles.push((range.start().to_u32(), style));
        }
    }

    /// Marks the name at `range` by its scopes (`resolve`): a capture of a pattern, the name of an `except … as`
    fn mark_resolved(&mut self, range: TextRange) {
        let style = self.resolve(self.text_of(range), range.start().to_u32());
        self.mark(range, style);
    }

    /// Marks the byte at `at` when the text has `byte` there: a `{`, `}`, `!` or `:` of an interpolation
    fn mark_byte(&mut self, at: u32, byte: u8, style: u32) {
        if self.text.as_bytes().get(at as usize) == Some(&byte) {
            self.styles.push((at, style));
        }
    }

    /// The style of a name used at `at`, by the scopes around it: its binding's in the innermost scope that binds it,
    /// a built-in's where none does
    fn resolve(&self, name: &str, at: u32) -> u32 {
        let mut in_function = false;
        let innermost = self.scopes.len().saturating_sub(1);
        for (index, scope) in self.scopes.iter().enumerate().rev() {
            let binding = scope.names.get(name);
            match scope.kind {
                Kind::Function => {
                    if let Some(binding) = binding {
                        return binding.style;
                    }
                    in_function = true;
                }
                // a class body's names are seen in it, not in its methods
                Kind::Class if index == innermost => {
                    if binding.is_some_and(|it| it.at <= at) {
                        return 0;
                    }
                }
                Kind::Class => {}
                Kind::Module => {
                    if binding.is_some_and(|it| in_function || it.at <= at) {
                        return 0;
                    }
                }
            }
        }
        if is_builtin(name) { PREDEFINED_SYMBOL } else { 0 }
    }

    /// A scope over `body` with the names its statements bind, in `style`
    fn push(&mut self, kind: Kind, body: &'t [Stmt], style: u32) {
        let mut bindings = Bindings::new(self.text, style);
        bindings.visit_body(body);
        self.too_deep |= bindings.depth > MAX_DEPTH;
        for name in bindings.outer {
            bindings.names.remove(name);
        }
        self.scopes.push(Scope { kind, names: bindings.names });
    }

    /// Binds `name` in the innermost scope, a parameter and a target of a lambda or a comprehension
    fn bind(&mut self, name: &'t str, at: u32, style: u32) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.names.insert(name, Binding { style, at });
        }
    }

    fn module(&mut self, body: &'t [Stmt]) {
        self.push(Kind::Module, body, 0);
        self.docstring(body);
        self.visit_body(body);
        self.scopes.pop();
    }

    /// The first statement of a module, a class or a function, when it is a string: a docstring
    fn docstring(&mut self, body: &[Stmt]) {
        if let Some(Stmt::Expr(statement)) = body.first()
            && let Expr::StringLiteral(string) = statement.value.as_ref()
        {
            for part in &string.value {
                self.mark(part.range, DOC);
            }
        }
    }

    /// A decorator: its `@` and its dotted name (`@functools.wraps`) a decorator's, the arguments of its call code, any
    /// other expression after its `@` code
    fn decorator(&mut self, decorator: &'t ast::Decorator) {
        let start = decorator.range.start().to_u32();
        let (callee, arguments) = match &decorator.expression {
            Expr::Call(call) => (call.func.as_ref(), Some(&call.arguments)),
            expression => (expression, None),
        };
        if is_dotted(callee) {
            self.regions.push((start, callee.range().end().to_u32()));
            if let Some(arguments) = arguments {
                self.arguments(arguments);
            }
        } else {
            self.regions.push((start, start + 1));
            self.visit_expr(&decorator.expression);
        }
    }

    /// The arguments of a call or a class: a keyword's name a named argument, the values code
    fn arguments(&mut self, arguments: &'t ast::Arguments) {
        for argument in arguments.iter_source_order() {
            match argument {
                ast::ArgOrKeyword::Arg(value) => self.visit_expr(value),
                ast::ArgOrKeyword::Keyword(keyword) => {
                    if let Some(name) = &keyword.arg {
                        self.mark(name.range, NAMED_ARGUMENT);
                    }
                    self.visit_expr(&keyword.value);
                }
            }
        }
    }

    fn type_params(&mut self, type_params: Option<&'t TypeParams>) {
        if let Some(type_params) = type_params {
            self.visit_type_params(type_params);
        }
    }

    /// The defaults and the annotations of parameters: code of the scope around them
    fn parameter_values(&mut self, parameters: &'t Parameters) {
        for parameter in parameters.iter_source_order() {
            if let Some(annotation) = parameter.annotation() {
                self.visit_expr(annotation);
            }
            if let Some(default) = parameter.default() {
                self.visit_expr(default);
            }
        }
    }

    /// Binds the parameters in the innermost scope and marks them: the first one a self value when `method` (`self`,
    /// `cls`), a `*` or `**` before a name the parameter's
    fn bind_parameters(&mut self, parameters: &'t Parameters, method: bool) {
        for (index, parameter) in parameters.iter_source_order().enumerate() {
            let name = parameter.name();
            let style = if method && index == 0 && !parameter.is_variadic() { SELF } else { PARAMETER };
            let text = self.text_of(name.range);
            let start = name.range.start().to_u32();
            self.bind(text, start, style);
            self.mark(name.range, style);
            // `*args`, `**kwargs`: the stars right before the name are the parameter's
            if parameter.is_variadic() {
                let before = &self.text.as_bytes()[..start as usize];
                let stars = u32::from(before.ends_with(b"*")) + u32::from(before.ends_with(b"**"));
                if stars > 0 {
                    self.styles.push((start - stars, style));
                }
            }
        }
    }

    fn function(&mut self, function: &'t ast::StmtFunctionDef) {
        let method = std::mem::take(&mut self.in_class);
        for decorator in &function.decorator_list {
            self.decorator(decorator);
        }
        let name = self.text_of(function.name.range);
        let predefined = is_predefined(name) && (method || matches!(name, "__getattr__" | "__dir__"));
        self.mark(function.name.range, if predefined { SPECIAL_NAME } else { DECLARATION });
        self.type_params(function.type_params.as_deref());
        self.parameter_values(&function.parameters);
        if let Some(returns) = &function.returns {
            self.visit_expr(returns);
        }
        let is_static = function.decorator_list.iter().any(|it| is_named(&it.expression, "staticmethod"));
        self.push(Kind::Function, &function.body, LOCAL);
        if let Some(type_params) = &function.type_params {
            for type_param in &type_params.type_params {
                let name = type_param.name();
                let text = self.text_of(name.range);
                self.bind(text, name.range.start().to_u32(), TYPE_PARAMETER);
            }
        }
        self.bind_parameters(&function.parameters, method && !is_static);
        self.docstring(&function.body);
        self.visit_body(&function.body);
        self.scopes.pop();
        self.in_class = method;
    }

    fn class(&mut self, class: &'t ast::StmtClassDef) {
        let outer = self.in_class;
        self.in_class = false;
        for decorator in &class.decorator_list {
            self.decorator(decorator);
        }
        self.type_params(class.type_params.as_deref());
        if let Some(arguments) = &class.arguments {
            self.arguments(arguments);
        }
        self.push(Kind::Class, &class.body, 0);
        self.docstring(&class.body);
        self.in_class = true;
        self.visit_body(&class.body);
        self.scopes.pop();
        self.in_class = outer;
    }

    /// A name: by its scopes; a name of the data model in a class body a special name (`__slots__ = …`)
    fn name(&mut self, name: &ast::ExprName) {
        let text = self.text_of(name.range);
        let style = if self.scopes.last().is_some_and(|it| it.kind == Kind::Class) && is_predefined(text) {
            SPECIAL_NAME
        } else {
            self.resolve(text, name.range.start().to_u32())
        };
        self.mark(name.range, style);
    }

    /// The walk of an expression: every node on the heap, so a chain of any length takes no stack
    fn expression(&mut self, root: &'t Expr) {
        let mut work = std::mem::take(&mut self.work);
        work.push(Work::Expr(root));
        while let Some(item) = work.pop() {
            match item {
                Work::Expr(expr) => self.node(expr, &mut work),
                Work::Lambda(parameters) => {
                    self.scopes.push(Scope { kind: Kind::Function, names: HashMap::new() });
                    self.bind_parameters(parameters, false);
                }
                Work::Comprehension(generators) => {
                    self.scopes.push(Scope { kind: Kind::Function, names: HashMap::new() });
                    let mut targets = Bindings::new(self.text, LOCAL);
                    for generator in generators {
                        targets.target(&generator.target);
                    }
                    if let Some(scope) = self.scopes.last_mut() {
                        scope.names = targets.names;
                    }
                }
                Work::Pop => {
                    self.scopes.pop();
                }
            }
        }
        self.work = work;
    }

    /// One node of an expression: its marks, its children onto `work` to be walked after it, in the order of the text
    fn node(&mut self, expr: &'t Expr, work: &mut Vec<Work<'t>>) {
        let from = work.len();
        match expr {
            Expr::Name(name) => self.name(name),
            Expr::Attribute(attribute) => {
                if is_predefined(self.text_of(attribute.attr.range)) {
                    self.mark(attribute.attr.range, SPECIAL_NAME);
                }
                work.push(Work::Expr(&attribute.value));
            }
            Expr::Call(call) => {
                work.push(Work::Expr(&call.func));
                for argument in call.arguments.iter_source_order() {
                    match argument {
                        ast::ArgOrKeyword::Arg(value) => work.push(Work::Expr(value)),
                        ast::ArgOrKeyword::Keyword(keyword) => {
                            if let Some(name) = &keyword.arg {
                                self.mark(name.range, NAMED_ARGUMENT);
                            }
                            work.push(Work::Expr(&keyword.value));
                        }
                    }
                }
            }
            // `(n := len(a))`: binds `n` where the code around it does, not in a comprehension's scope
            Expr::Named(named) => {
                if let Expr::Name(target) = named.target.as_ref() {
                    let text = self.text_of(target.range);
                    let style = if self.scopes.iter().any(|it| it.kind == Kind::Function) { LOCAL } else { 0 };
                    let at = target.range.start().to_u32();
                    if let Some(scope) = self.scopes.iter_mut().rev().find(|it| it.kind != Kind::Class) {
                        scope.names.entry(text).or_insert(Binding { style, at });
                    }
                }
                work.push(Work::Expr(&named.target));
                work.push(Work::Expr(&named.value));
            }
            Expr::Lambda(lambda) => {
                // the defaults are code of the scope around the lambda, its body of its own
                if let Some(parameters) = &lambda.parameters {
                    for parameter in parameters.iter_source_order() {
                        if let Some(default) = parameter.default() {
                            work.push(Work::Expr(default));
                        }
                    }
                    work.push(Work::Lambda(parameters));
                } else {
                    work.push(Work::Comprehension(&[]));
                }
                work.push(Work::Expr(&lambda.body));
                work.push(Work::Pop);
            }
            Expr::ListComp(it) => comprehension(work, &[&it.elt], &it.generators),
            Expr::SetComp(it) => comprehension(work, &[&it.elt], &it.generators),
            Expr::Generator(it) => comprehension(work, &[&it.elt], &it.generators),
            Expr::DictComp(it) => match &it.key {
                Some(key) => comprehension(work, &[key, &it.value], &it.generators),
                None => comprehension(work, &[&it.value], &it.generators),
            },
            Expr::FString(string) => {
                for part in &string.value {
                    if let ast::FStringPartRef::FString(f_string) = part {
                        self.interpolations(&f_string.elements, work);
                    }
                }
            }
            Expr::TString(string) => {
                for t_string in &string.value {
                    self.interpolations(&t_string.elements, work);
                }
            }
            Expr::StringLiteral(_)
            | Expr::BytesLiteral(_)
            | Expr::NumberLiteral(_)
            | Expr::BooleanLiteral(_)
            | Expr::NoneLiteral(_)
            | Expr::EllipsisLiteral(_)
            | Expr::IpyEscapeCommand(_) => {}
            expr => visitor::walk_expr(&mut Children(work), expr),
        }
        work[from..].reverse();
    }

    /// The fields of an f-string or a t-string: the `{`, `}`, conversion and `:` of each in the colour of an escape
    /// (as far as the text has them: a field that does not close has no `}`), its expression onto `work`, the fields of
    /// its format spec too
    fn interpolations(&mut self, elements: &'t InterpolatedStringElements, work: &mut Vec<Work<'t>>) {
        let mut lists = vec![elements];
        while let Some(elements) = lists.pop() {
            for element in elements {
                let InterpolatedStringElement::Interpolation(field) = element else { continue };
                let (start, end) = (field.range.start().to_u32(), field.range.end().to_u32());
                self.mark_byte(start, b'{', ESCAPE);
                self.mark_byte(end.saturating_sub(1), b'}', ESCAPE);
                let spec = field.format_spec.as_deref();
                // the conversion stands right before the `:` of the format spec, or the `}`
                let before =
                    spec.map_or_else(|| end.saturating_sub(1), |spec| spec.range.start().to_u32().saturating_sub(1));
                if field.conversion != ConversionFlag::None && before >= 2 {
                    self.mark_byte(before - 2, b'!', ESCAPE);
                    if self.text.as_bytes().get(before as usize - 2) == Some(&b'!') {
                        self.styles.push((before - 1, ESCAPE));
                    }
                }
                if let Some(spec) = spec {
                    self.mark_byte(before, b':', ESCAPE);
                    lists.push(&spec.elements);
                }
                work.push(Work::Expr(&field.expression));
            }
        }
    }
}

/// A comprehension onto `work`: its first iterable in the scope around it, its targets, conditions, other iterables
/// and elements in its own
fn comprehension<'t>(work: &mut Vec<Work<'t>>, elements: &[&'t Expr], generators: &'t [Comprehension]) {
    let Some(first) = generators.first() else { return };
    work.push(Work::Expr(&first.iter));
    work.push(Work::Comprehension(generators));
    for (index, generator) in generators.iter().enumerate() {
        if index > 0 {
            work.push(Work::Expr(&generator.iter));
        }
        work.push(Work::Expr(&generator.target));
        for condition in &generator.ifs {
            work.push(Work::Expr(condition));
        }
    }
    for element in elements {
        work.push(Work::Expr(element));
    }
    work.push(Work::Pop);
}

/// A name or a dotted name (`a.b.c`): what a decorator colours whole
fn is_dotted(expr: &Expr) -> bool {
    let mut expr = expr;
    loop {
        match expr {
            Expr::Name(_) => return true,
            Expr::Attribute(attribute) => expr = &attribute.value,
            _ => return false,
        }
    }
}

/// A decorator's expression that names `name`: `name` or `a.name`
fn is_named(expr: &Expr, name: &str) -> bool {
    match expr {
        Expr::Name(it) => it.id.as_str() == name,
        Expr::Attribute(it) => it.attr.as_str() == name,
        _ => false,
    }
}

/// Collects the children of an expression onto the walk's work (`visitor::walk_expr` with a visitor that does not
/// descend)
struct Children<'w, 't>(&'w mut Vec<Work<'t>>);

impl<'t> Visitor<'t> for Children<'_, 't> {
    fn visit_expr(&mut self, expr: &'t Expr) {
        self.0.push(Work::Expr(expr));
    }
}

impl<'t> Visitor<'t> for Marks<'t> {
    fn visit_stmt(&mut self, stmt: &'t Stmt) {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.too_deep = true;
        } else {
            match stmt {
                Stmt::FunctionDef(function) => self.function(function),
                Stmt::ClassDef(class) => self.class(class),
                stmt => visitor::walk_stmt(self, stmt),
            }
        }
        self.depth -= 1;
    }

    fn visit_expr(&mut self, expr: &'t Expr) {
        self.expression(expr);
    }

    fn visit_pattern(&mut self, pattern: &'t Pattern) {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.too_deep = true;
        } else {
            let name = match pattern {
                Pattern::MatchAs(it) => it.name.as_ref(),
                Pattern::MatchStar(it) => it.name.as_ref(),
                Pattern::MatchMapping(it) => it.rest.as_ref(),
                _ => None,
            };
            if let Some(name) = name {
                self.mark_resolved(name.range);
            }
            visitor::walk_pattern(self, pattern);
        }
        self.depth -= 1;
    }

    fn visit_except_handler(&mut self, handler: &'t ExceptHandler) {
        let ExceptHandler::ExceptHandler(it) = handler;
        if let Some(name) = &it.name {
            self.mark_resolved(name.range);
        }
        visitor::walk_except_handler(self, handler);
    }

    fn visit_type_param(&mut self, type_param: &'t TypeParam) {
        self.mark(type_param.name().range, TYPE_PARAMETER);
        visitor::walk_type_param(self, type_param);
    }

    fn visit_keyword(&mut self, keyword: &'t ast::Keyword) {
        if let Some(name) = &keyword.arg {
            self.mark(name.range, NAMED_ARGUMENT);
        }
        self.visit_expr(&keyword.value);
    }
}

/// The names the statements of one scope bind, before the walk reaches them (Python's rule: a name a function binds
/// anywhere is its own in all of it): targets, imports, the names of a `def` and a `class`, caught exceptions, the
/// captures of a pattern; not inside a nested function, class, lambda or comprehension. A `:=` binds where the walk
/// meets it
struct Bindings<'t> {
    text: &'t str,
    names: HashMap<&'t str, Binding>,
    /// The names a `global` or `nonlocal` makes the outer scope's
    outer: Vec<&'t str>,
    style: u32,
    depth: u32,
}

impl<'t> Bindings<'t> {
    fn new(text: &'t str, style: u32) -> Self {
        Self { text, names: HashMap::new(), outer: Vec::new(), style, depth: 0 }
    }

    /// Binds the name at `range` in the style of the scope's variables
    fn bind(&mut self, range: TextRange) {
        self.bind_as(range, self.style);
    }

    /// Binds a name no use colours, which still hides a built-in: of a `def`, a `class`, an import
    fn bind_plain(&mut self, range: TextRange) {
        self.bind_as(range, 0);
    }

    fn bind_as(&mut self, range: TextRange, style: u32) {
        let name = range_text(self.text, range);
        if !name.is_empty() {
            self.names.entry(name).or_insert_with(|| Binding { style, at: range.start().to_u32() });
        }
    }

    /// The names a target binds: `a`, `a, (b, *c)`, `[a, b]`; an attribute or a subscript binds none
    fn target(&mut self, target: &'t Expr) {
        let mut targets = vec![target];
        while let Some(target) = targets.pop() {
            match target {
                Expr::Name(name) if name.ctx != ExprContext::Load => self.bind(name.range),
                Expr::Tuple(tuple) => targets.extend(tuple.elts.iter()),
                Expr::List(list) => targets.extend(list.elts.iter()),
                Expr::Starred(starred) => targets.push(&starred.value),
                _ => {}
            }
        }
    }
}

impl<'t> Visitor<'t> for Bindings<'t> {
    fn visit_stmt(&mut self, stmt: &'t Stmt) {
        self.depth += 1;
        if self.depth <= MAX_DEPTH {
            match stmt {
                Stmt::FunctionDef(function) => self.bind_plain(function.name.range),
                Stmt::ClassDef(class) => self.bind_plain(class.name.range),
                Stmt::Global(ast::StmtGlobal { names, .. }) | Stmt::Nonlocal(ast::StmtNonlocal { names, .. }) => {
                    let text = self.text;
                    self.outer.extend(names.iter().map(|name| range_text(text, name.range)));
                }
                stmt => visitor::walk_stmt(self, stmt),
            }
            self.depth -= 1;
        }
    }

    /// Only a target binds; the walk enters no other expression
    fn visit_expr(&mut self, expr: &'t Expr) {
        self.target(expr);
    }

    /// An import binds a plain name, a module or what it holds, also in a function
    fn visit_alias(&mut self, alias: &'t ast::Alias) {
        match &alias.asname {
            Some(name) => self.bind_plain(name.range),
            // `import a.b` binds `a`
            None if alias.name.as_str() != "*" => {
                let start = alias.name.range.start();
                let length = alias.name.as_str().find('.').unwrap_or(alias.name.as_str().len());
                let length = u32::try_from(length).unwrap_or(0);
                self.bind_plain(TextRange::at(start, length.into()));
            }
            None => {}
        }
    }

    fn visit_except_handler(&mut self, handler: &'t ExceptHandler) {
        let ExceptHandler::ExceptHandler(it) = handler;
        if let Some(name) = &it.name {
            self.bind(name.range);
        }
        visitor::walk_body(self, &it.body);
    }

    fn visit_pattern(&mut self, pattern: &'t Pattern) {
        self.depth += 1;
        if self.depth <= MAX_DEPTH {
            match pattern {
                Pattern::MatchAs(it) => {
                    if let Some(name) = &it.name {
                        self.bind(name.range);
                    }
                }
                Pattern::MatchStar(it) => {
                    if let Some(name) = &it.name {
                        self.bind(name.range);
                    }
                }
                Pattern::MatchMapping(it) => {
                    if let Some(name) = &it.rest {
                        self.bind(name.range);
                    }
                }
                _ => {}
            }
            visitor::walk_pattern(self, pattern);
            self.depth -= 1;
        }
    }

    fn visit_type_params(&mut self, _: &'t TypeParams) {}
}

/// The text of `range`, empty where it is not one of `text`
fn range_text(text: &str, range: TextRange) -> &str {
    text.get(range.start().to_usize()..range.end().to_usize()).unwrap_or_default()
}
