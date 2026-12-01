//! The tags of a docstring and of a comment, as `PyCharm`'s `PyDocStringHighlightingAnnotator` colours them
//! (`PY.DOC_COMMENT_TAG`), without a regex:
//!
//! - **Field tags** of reStructuredText (`SphinxDocString.ALL_TAGS`: `:param`, `:type`, `:return`, …), found as
//!   `DocStringReferenceProvider.findNextTag` finds them: over the whole text of the string expression (its prefixes,
//!   quotes and parts), a tag that no letter or digit follows, the tag alone (`:param` of `:param x:`). Only when the
//!   docstrings of the file are reST (`rest_format`).
//! - **Sphinx markers** (`SphinxReferences.findTagRanges`): a role of the Python domain right before its backtick
//!   (`:class:`, `:py:meth:`), a directive of the Python domain at the start of a line (`.. py:class::`, without the
//!   indent), in the content of each part of the string, whatever the format; in a comment the roles alone.
//!
//! `PyCharm` reads no markup inside an injected fragment (a doctest, the body of a `.. code-block::`); there is no
//! injection here, so a marker there is coloured.

use python_syntax::ruff_python_ast::{self as ast, Expr, Stmt};

/// `SphinxDocString.ALL_TAGS`, in its order: of two tags at one place the first wins
const FIELD_TAGS: [&str; 17] = [
    ":param",
    ":parameter",
    ":arg",
    ":argument",
    ":keyword",
    ":key",
    ":type",
    ":raise",
    ":raises",
    ":var",
    ":cvar",
    ":ivar",
    ":return",
    ":returns",
    ":rtype",
    ":except",
    ":exception",
];

/// `SphinxReferences.ROLE_NAMES`: the cross-referencing roles of the Python domain
const ROLE_NAMES: [&str; 11] = ["mod", "func", "class", "meth", "attr", "data", "const", "exc", "obj", "type", "deco"];

/// `SphinxReferences.DIRECTIVE_NAMES`: the directives of the Python domain that describe an object
const DIRECTIVE_NAMES: [&str; 14] = [
    "module",
    "currentmodule",
    "function",
    "decorator",
    "decoratormethod",
    "class",
    "exception",
    "attribute",
    "data",
    "method",
    "staticmethod",
    "classmethod",
    "property",
    "type",
];

/// Whether the docstrings of the module are reStructuredText, the default format of `PyCharm`
/// (`PyDocumentationSettings.DEFAULT_DOC_STRING_FORMAT`): its first `__docformat__` target outside a function and a
/// class (`getDocFormatAttribute`), assigned a string whose first word names `NumPy` or `Google` in any case, makes
/// them those (`DocStringFormat.fromName`); `Plain`, a name of no format and no string leave the default
/// (`getFormatForFile`)
pub(super) fn rest_format(body: &[Stmt]) -> bool {
    let Some(value) = docformat(body) else { return true };
    let Expr::StringLiteral(string) = value else { return true };
    let text = string.value.to_str();
    // `StringUtil.split` leaves out the empty words
    let word = text.split(' ').find(|it| !it.is_empty()).unwrap_or_default();
    !(word.eq_ignore_ascii_case("numpy") || word.eq_ignore_ascii_case("google"))
}

/// The value assigned to the first `__docformat__` target of `body` and its compound statements, not inside a
/// function or a class; `None` when there is none or it has no value
fn docformat(body: &[Stmt]) -> Option<&Expr> {
    let mut work: Vec<&[Stmt]> = vec![body];
    // statements in the order of the text: a stack of the bodies still to read, each read from its front
    while let Some(statements) = work.pop() {
        let Some((first, rest)) = statements.split_first() else { continue };
        work.push(rest);
        let (targets, value): (&[Expr], Option<&Expr>) = match first {
            Stmt::Assign(it) => (&it.targets, Some(&it.value)),
            Stmt::AnnAssign(it) => (std::slice::from_ref(&it.target), it.value.as_deref()),
            _ => (&[], None),
        };
        match targets.iter().map(|target| assigned(target, value, "__docformat__")).find(|it| *it != Assigned::Absent) {
            Some(Assigned::Value(value)) => return Some(value),
            Some(_) => return None,
            None => {}
        }
        let mut bodies: Vec<&[Stmt]> = Vec::new();
        match first {
            Stmt::If(it) => {
                bodies.push(&it.body);
                bodies.extend(it.elif_else_clauses.iter().map(|clause| clause.body.as_slice()));
            }
            Stmt::For(it) => bodies.extend([it.body.as_slice(), it.orelse.as_slice()]),
            Stmt::While(it) => bodies.extend([it.body.as_slice(), it.orelse.as_slice()]),
            Stmt::With(it) => bodies.push(&it.body),
            Stmt::Try(it) => {
                bodies.push(&it.body);
                bodies.extend(
                    it.handlers.iter().map(|ast::ExceptHandler::ExceptHandler(handler)| handler.body.as_slice()),
                );
                bodies.extend([it.orelse.as_slice(), it.finalbody.as_slice()]);
            }
            Stmt::Match(it) => bodies.extend(it.cases.iter().map(|case| case.body.as_slice())),
            _ => {}
        }
        // the first body is read first: pushed last
        work.extend(bodies.into_iter().rev());
    }
    None
}

/// What a target assigns to a name
#[derive(Debug, Clone, Copy, PartialEq)]
enum Assigned<'a> {
    /// The target has no such name
    Absent,
    /// The target has the name, with no value it is known to take (`a, b = pair`, `x: str`)
    Unknown,
    Value(&'a Expr),
}

/// The value a target assigns to `name`, unpacked as `findAssignedValue` maps a tuple or a list of targets to a tuple of
/// values of its length; with a star on either side the value stays unknown, where `mapTargetsToValues` would still map
/// the elements before and after it
fn assigned<'a>(target: &'a Expr, value: Option<&'a Expr>, name: &str) -> Assigned<'a> {
    let mut work = vec![(target, value)];
    while let Some((target, value)) = work.pop() {
        let elements = match target {
            Expr::Name(it) if it.id.as_str() == name => return value.map_or(Assigned::Unknown, Assigned::Value),
            Expr::Tuple(it) => &it.elts,
            Expr::List(it) => &it.elts,
            _ => continue,
        };
        // a tuple of values maps to the targets one by one, a list does not (`mapToValues` makes a subscription of it);
        // a starred target or value leaves the values unknown
        let values = match value {
            Some(Expr::Tuple(it)) => Some(&it.elts),
            _ => None,
        }
        .filter(|values| {
            values.len() == elements.len()
                && !elements.iter().any(Expr::is_starred_expr)
                && !values.iter().any(Expr::is_starred_expr)
        });
        // in reverse, so the first element is read first
        for (index, element) in elements.iter().enumerate().rev() {
            work.push((element, values.map(|values| &values[index])));
        }
    }
    Assigned::Absent
}

/// Whether `ch`, a character after a field tag, is a letter or a digit as Java's `Character.isLetterOrDigit` reads a
/// UTF-16 unit: a character beyond the basic plane is a surrogate there, no letter. A decimal digit outside ASCII
/// (`١`) is none here, and `Alphabetic` is a little wider than Java's letters: `char` has no test of the general
/// categories, and `is_numeric` takes a superscript `²`, which Java does not
fn is_letter_or_digit(ch: char) -> bool {
    u32::from(ch) <= 0xFFFF && (ch.is_alphabetic() || ch.is_ascii_digit())
}

/// The field tags of `text`, a string expression at byte `offset`, as `findNextTag` finds them one after another
pub(super) fn field_tags(text: &str, offset: u32, out: &mut Vec<(u32, u32)>) {
    at_colons(text, offset, out, |rest| {
        FIELD_TAGS
            .iter()
            .find(|tag| rest.starts_with(**tag) && !rest[tag.len()..].chars().next().is_some_and(is_letter_or_digit))
            .map(|tag| tag.len())
    });
}

/// The markers `length_at` finds at the colons of `text` (at byte `offset`), from left to right without overlap:
/// `length_at` takes the text from a colon on and answers the length of the marker there, if one starts there
fn at_colons(text: &str, offset: u32, out: &mut Vec<(u32, u32)>, length_at: impl Fn(&str) -> Option<usize>) {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b':'
            && let Some(length) = length_at(&text[index..])
        {
            out.push((at(offset, index), at(offset, index + length)));
            index += length;
        } else {
            index += 1;
        }
    }
}

/// The Sphinx markers of `content`, the text between the quotes of one part of a docstring at byte `offset`: the roles
/// and the directives
pub(super) fn sphinx_tags(content: &str, offset: u32, out: &mut Vec<(u32, u32)>) {
    roles(content, offset, out);
    let bytes = content.as_bytes();
    let mut line = 0;
    loop {
        let indent = bytes[line..].iter().take_while(|it| matches!(it, b' ' | b'\t')).count();
        if let Some(length) = directive_at(&content[line + indent..]) {
            out.push((at(offset, line + indent), at(offset, line + indent + length)));
        }
        match next_line(content, line) {
            Some(next) => line = next,
            None => return,
        }
    }
}

/// The Sphinx roles of a comment, the text of the comment at byte `offset`
pub(super) fn comment_roles(text: &str, offset: u32, out: &mut Vec<(u32, u32)>) {
    roles(text, offset, out);
}

/// Each `:(py:)?ROLE:` that a backtick follows, from left to right without overlap
fn roles(text: &str, offset: u32, out: &mut Vec<(u32, u32)>) {
    at_colons(text, offset, out, role_at);
}

/// The length of the role marker at the start of `rest` (its first `:` there), the backtick after it excluded
fn role_at(rest: &str) -> Option<usize> {
    let after_colon = &rest[1..];
    [after_colon.strip_prefix("py:"), Some(after_colon)].into_iter().flatten().find_map(|name_start| {
        ROLE_NAMES.iter().find_map(|name| {
            let tail = name_start.strip_prefix(name)?.strip_prefix(':')?;
            tail.starts_with('`').then(|| rest.len() - tail.len())
        })
    })
}

/// The length of the directive marker at the start of `rest`: `..`, spaces or tabs, `py:` or not, a name, `::`
fn directive_at(rest: &str) -> Option<usize> {
    let after_dots = rest.strip_prefix("..")?;
    let gap = after_dots.bytes().take_while(|it| matches!(it, b' ' | b'\t')).count();
    if gap == 0 {
        return None;
    }
    let name_start = &after_dots[gap..];
    [name_start.strip_prefix("py:"), Some(name_start)].into_iter().flatten().find_map(|name_start| {
        DIRECTIVE_NAMES.iter().find_map(|name| {
            let tail = name_start.strip_prefix(name)?.strip_prefix("::")?;
            Some(rest.len() - tail.len())
        })
    })
}

/// The start of the line after the one that `content` has at byte `from`, by the line ends of a Java regex in
/// multiline mode (`\n`, `\r\n`, `\r`, U+0085, U+2028, U+2029); `None` on the last line or after a final line end
fn next_line(content: &str, from: usize) -> Option<usize> {
    let (at, end) = content[from..]
        .char_indices()
        .find(|(_, it)| matches!(it, '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}'))?;
    let at = from + at;
    let next = if content[at..].starts_with("\r\n") { at + 2 } else { at + end.len_utf8() };
    (next < content.len()).then_some(next)
}

/// The byte `index` of a text at byte `offset` of the file: a file within `highlight::MAX_BYTES` has `u32` offsets
pub(super) fn at(offset: u32, index: usize) -> u32 {
    offset.saturating_add(u32::try_from(index).unwrap_or(u32::MAX))
}
