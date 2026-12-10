//! The tokens of a Python file or stub from ruff's tokens and tree (`tokens`), the parse `code-symbols` highlights a
//! file by too (`parse`): the tokens are the parser's (a soft keyword read as a name is a `Identifier` token, an
//! f-string's text with its `{` and `}` apart), the comments among them, and the shape of a token the nodes of the tree
//! whose ranges open before it and close after it.
//!
//! - **The nodes** are every node the visitor enters (`SourceOrderVisitor::enter_node`), by their ranges: sorted by
//!   their start, the longer first, a node inside the one before it is its child. A statement's node ends at its last
//!   token, so the line break that ends it is in the shapes (the statement closes before the next token), as is the
//!   block a statement is in (`if x:⏎  a()⏎  b()` holds `b()` inside the `if`, `if x:⏎  a()⏎b()` after it).
//! - **The indentation is the syntax** (`crate::indentation_matters`): the lexer's `Newline` ends a logical line and
//!   is no token, the indent of the next logical line's first token is part of that token (`Builder::logical_line`),
//!   as in Starlark; the `NonLogicalNewline` inside brackets and after a comment alone on its line is formatting. The
//!   lexer's `Indent` and `Dedent` are no tokens either: the blocks they open and close are the nodes in the shapes,
//!   and the width of an indent is in the first token of each line, so one of another width or of tabs is another
//!   token already, and an `Indent` the parser did not expect is in its error.
//! - **The `\` that continues a line** is a token with its own kind, though the lexer skips it as whitespace: it is no
//!   blank (`crate::is_blank`), and a line joined without it is another text. The line break after it is formatting.
//! - **Names** are the `Identifier` tokens: a parameter, an attribute's name, a keyword argument's name, an alias of an
//!   import, a decorator's name, a function's and a class's name, and a soft keyword (`match`, `case`, `type`,
//!   `lazy`) where the parser read it as a name, which it then bumps as an `Identifier` into its tokens; a soft keyword
//!   read as a keyword keeps its kind and is a keyword. A string, a bytes literal and each part of an f-string or a
//!   t-string (`FStringStart`, `FStringMiddle`, `FStringEnd` and the `TString` kinds) are literals: the whitespace
//!   inside them is content. Numbers, operators and brackets are the rest.
//! - **The errors** ruff reported are a list beside the tree (`Parsed::errors`), each an event before the token its
//!   range starts at or before, by its message; a token without text (the `Unknown` the lexer leaves where a bracket
//!   never closed) is in the shapes only. ruff leaves a tree for any text, so a text that does not parse has tokens
//!   (another text than the one that does); only one nested deeper than `python_syntax::nesting` runs has none.

use crate::Grammar;
use crate::build::{Builder, Kinds, hash_bytes};
use crate::spans::{NodeSpan, Spans};
use crate::{TokenClass, Tokens};
use python_syntax::Dialect;
use python_syntax::ruff_python_ast::token::TokenKind;
use python_syntax::ruff_python_ast::visitor::source_order::{self, SourceOrderVisitor, TraversalSignal};
use python_syntax::ruff_python_ast::{AnyNodeRef, NodeKind};
use python_syntax::ruff_text_size::Ranged;

/// The dialect of a file the view reads by `grammar`: a stub of `.pyi`, ordinary Python of the rest
pub const fn dialect_of_grammar(grammar: Grammar) -> Dialect {
    if matches!(grammar, Grammar::PythonStub) { Dialect::Stub } else { Dialect::Python }
}

/// The parse of `text` as the dialect of `grammar`: a tree always, with the syntax errors beside it. The parse frees its
/// tree without recursing down a chain (`python_syntax::Parse`)
pub fn parse(grammar: Grammar, text: &str) -> python_syntax::Parse {
    python_syntax::parse(text, dialect_of_grammar(grammar))
}

/// The tokens of `text` read as the dialect of `grammar`; `None` for a file nested deeper than the parser runs
/// (`python_syntax::nesting::MAX_LEVELS`). The parse, the walk and the drop of the tree run where the stack holds their
/// recursion
pub(crate) fn tokens(grammar: Grammar, text: &str) -> Option<Tokens> {
    python_syntax::nesting::run(text, || tokens_here(grammar, text)).flatten()
}

fn tokens_here(grammar: Grammar, text: &str) -> Option<Tokens> {
    let parsed = parse(grammar, text);
    let mut nodes = Nodes::default();
    source_order::walk_node(&mut nodes, AnyNodeRef::from(parsed.syntax()));

    let mut out = Builder::new(text);
    // the first line is a logical line
    out.logical_line();
    let mut token_kinds = Kinds::default();
    let continuation = hash_bytes(b"LineContinuation");
    // where each error stands, by the start of its range, and its message
    let errors: Vec<(usize, u64)> = parsed
        .errors()
        .iter()
        .map(|error| (usize::from(error.location.start()), hash_bytes(error.error.to_string().as_bytes())))
        .collect();
    let mut tree = Spans::new(&mut nodes.spans, errors);
    // the byte after the last token: a `\` between it and the next one continues the line
    let mut covered = 0usize;
    for token in parsed.tokens() {
        let kind = token.kind();
        let (start, end) = (usize::from(token.start()), usize::from(token.end()));
        match kind {
            TokenKind::EndOfFile | TokenKind::NonLogicalNewline | TokenKind::Indent | TokenKind::Dedent => continue,
            TokenKind::Newline => {
                out.logical_line();
                continue;
            }
            _ => {}
        }
        continuations(&mut out, text, covered..start, continuation);
        covered = end;
        if kind == TokenKind::Comment {
            out.comment(start..end);
            continue;
        }
        tree.before(&mut out, start, end);
        let hash = token_kinds.of(kind as usize, || format!("{kind:?}"));
        if start == end {
            // a token without text: the `Unknown` the lexer leaves at the end of a text it could not finish
            out.empty(hash);
        } else {
            out.code(class(kind), hash, start..end);
        }
    }
    continuations(&mut out, text, covered..text.len(), continuation);
    tree.finish(&mut out);
    out.finish()
}

/// Each `\` between two tokens, in `gap` of `text`, as a token of the kind `kind`: the lexer skips it with the line
/// break after it
fn continuations(out: &mut Builder<'_>, text: &str, gap: std::ops::Range<usize>, kind: u64) {
    let Some(between) = text.as_bytes().get(gap.clone()) else { return };
    for (index, _) in between.iter().enumerate().filter(|(_, byte)| **byte == b'\\') {
        let at = gap.start + index;
        out.code(TokenClass::Other, kind, at..at + 1);
    }
}

impl crate::spans::NodeKind for NodeKind {
    fn number(self) -> usize {
        self as usize
    }
}

/// The nodes of a module in the order of the visit
#[derive(Default)]
struct Nodes {
    spans: Vec<NodeSpan<NodeKind>>,
}

impl<'a> SourceOrderVisitor<'a> for Nodes {
    fn enter_node(&mut self, node: AnyNodeRef<'a>) -> TraversalSignal {
        let range = node.range();
        self.spans.push(NodeSpan { start: usize::from(range.start()), end: usize::from(range.end()), kind: node.kind() });
        TraversalSignal::Traverse
    }
}

fn class(kind: TokenKind) -> TokenClass {
    match kind {
        TokenKind::Identifier => TokenClass::Name,
        TokenKind::String
        | TokenKind::FStringStart
        | TokenKind::FStringMiddle
        | TokenKind::FStringEnd
        | TokenKind::TStringStart
        | TokenKind::TStringMiddle
        | TokenKind::TStringEnd => TokenClass::Literal,
        kind if kind.is_keyword() => TokenClass::Keyword,
        _ => TokenClass::Other,
    }
}
