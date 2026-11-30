//! The parse of a Python file by its grammar: ruff's parser, whose `python_syntax::parse` answers a tree for any text.
//! No walk here makes tokens of it yet (`Grammar::has_tokens`); `code-symbols` highlights a file by this parse.

use crate::Grammar;
use python_syntax::Dialect;

/// The dialect of a file the view reads by `grammar`: a stub of `.pyi`, ordinary Python of the rest
pub const fn dialect_of_grammar(grammar: Grammar) -> Dialect {
    if matches!(grammar, Grammar::PythonStub) { Dialect::Stub } else { Dialect::Python }
}

/// The parse of `text` as the dialect of `grammar`: a tree always, with the syntax errors beside it. The parse frees its
/// tree without recursing down a chain (`python_syntax::Parse`)
pub fn parse(grammar: Grammar, text: &str) -> python_syntax::Parse {
    python_syntax::parse(text, dialect_of_grammar(grammar))
}
