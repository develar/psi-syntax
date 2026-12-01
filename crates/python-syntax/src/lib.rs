//! Python read by ruff's parser, the parse each consumer of psi-syntax shares: accio's extraction reads one typed
//! AST of one parse of one text and walks it its own way (decision 2026-11-08-rust-and-js-parse-entries of accio).
//! What is the language's is ruff's AST; this crate holds what is not: the text the parser reads (`parse_text`), the
//! parse that always answers a tree (`parse`), the syntax errors as a reader prints them (`errors`), and the stack a
//! parse of a deep file runs on (`nesting`).
//!
//! The `ruff_*` crates are re-exported, so a consumer names the AST's types through this crate and builds with its
//! pins.

pub mod nesting;

pub use ruff_python_ast;
pub use ruff_python_parser;
pub use ruff_python_stdlib;
pub use ruff_text_size;

use std::borrow::Cow;

use ruff_python_ast::visitor::transformer::{self, Transformer};
use ruff_python_ast::{Expr, ExprNoneLiteral, ModModule, PySourceType};
use ruff_python_parser::{Parsed, parse_unchecked_source};

/// `src` as the text ruff reads: itself when it is UTF-8, else a copy whose invalid bytes are spaces, one for one, so
/// every range of the tree is an offset into `src` as well (tree-sitter parsed such a file by its bytes; a Latin-1
/// comment or string must not cost the file its declarations). This is `js_syntax::parse_text`'s rule, for the same
/// reason (`psi_builder::document::utf8_text`).
pub fn parse_text(src: &[u8]) -> Cow<'_, str> {
    psi_builder::document::utf8_text(src)
}

/// Whether the file is a stub (`.pyi`), which ruff parses with its own rules, or ordinary Python.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dialect {
    Python,
    Stub,
}

impl Dialect {
    /// The dialect of a file by its extension, without its dot; None for a file ruff does not read.
    pub fn of_extension(extension: &str) -> Option<Self> {
        match extension {
            "py" => Some(Self::Python),
            "pyi" => Some(Self::Stub),
            _ => None,
        }
    }

    fn source_type(self) -> PySourceType {
        match self {
            Self::Python => PySourceType::Python,
            Self::Stub => PySourceType::Stub,
        }
    }
}

/// The parse of `text` as `dialect`: a tree always, with the errors beside it, as tree-sitter answered a tree for
/// every file (`parse_unchecked_source` recovers; `parse_module` would drop the whole tree on the first error, and a
/// file that does not parse still holds the declarations above the error).
pub fn parse(text: &str, dialect: Dialect) -> Parse {
    Parse(Some(parse_unchecked_source(text, dialect.source_type())))
}

/// A parse (`Parsed`, which it derefs to) that frees its tree without recursing down a chain: ruff builds `a0 + a1 + …`
/// and `x.f().g()…` by a loop, as deep as they are long, and the tree's own drop recursed once a link, which overflowed a
/// worker's stack on a generated expression of 40 000 terms.
pub struct Parse(Option<Parsed<ModModule>>);

impl std::ops::Deref for Parse {
    type Target = Parsed<ModModule>;

    fn deref(&self) -> &Parsed<ModModule> {
        self.0.as_ref().expect("a parse holds its tree until it is dropped")
    }
}

impl Drop for Parse {
    fn drop(&mut self) {
        if let Some(parsed) = self.0.take() {
            let mut module = parsed.into_syntax();
            for stmt in &mut module.body {
                Unchain.visit_stmt(stmt);
            }
        }
    }
}

/// Cuts every left-deep chain of a tree into links of their own, each dropped apart (`Parse`'s drop).
struct Unchain;

impl Unchain {
    /// The link below `expr` on its chain, moved out of it: a binary operation's left operand, a member's, a call's or a
    /// subscript's receiver.
    fn take_left(expr: &mut Expr) -> Option<Expr> {
        let left = match expr {
            Expr::BinOp(binary) => &mut binary.left,
            Expr::Attribute(attribute) => &mut attribute.value,
            Expr::Call(call) => &mut call.func,
            Expr::Subscript(subscript) => &mut subscript.value,
            _ => return None,
        };
        Some(std::mem::replace(left.as_mut(), Expr::NoneLiteral(ExprNoneLiteral::default())))
    }
}

impl Transformer for Unchain {
    fn visit_expr(&self, expr: &mut Expr) {
        let mut links = Vec::new();
        let mut next = Self::take_left(expr);
        while let Some(mut link) = next {
            next = Self::take_left(&mut link);
            links.push(link);
        }
        transformer::walk_expr(self, expr);
        for mut link in links {
            transformer::walk_expr(self, &mut link);
        }
    }
}

/// The syntax errors of a parse, each as its message and its byte offset, in the order the parser found them.
pub fn errors(parsed: &Parsed<ModModule>) -> Vec<(usize, String)> {
    parsed.errors().iter().map(|e| (usize::from(e.location.start()), e.error.to_string())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_does_not_parse_still_has_the_declarations_above_its_error() {
        let parsed = parse("def a():\n    pass\n\ndef b(:\n", Dialect::Python);
        assert!(!errors(&parsed).is_empty(), "the broken `def b(:` is an error");
        let names: Vec<_> =
            parsed.syntax().body.iter().filter_map(|s| s.as_function_def_stmt()).map(|f| f.name.to_string()).collect();
        assert_eq!(names, ["a", "b"], "both functions are in the tree");
    }

    #[test]
    fn a_file_that_is_no_utf8_keeps_every_offset() {
        let src = b"x = 1  # \xff\ny = 2\n";
        let text = parse_text(src);
        assert_eq!(text.len(), src.len(), "a bad byte became one space");
        let parsed = parse(&text, Dialect::Python);
        assert_eq!(parsed.syntax().body.len(), 2);
    }

    /// A generated chain of 40 000 terms is as deep as it is long; its tree is freed without a frame a link.
    #[test]
    fn a_long_chain_is_freed_without_overflowing_the_stack() {
        let chain: Vec<String> = (0..40_000).map(|i| format!("a{}", i % 7)).collect();
        let src = format!("x = {}\ny = a{}\n", chain.join(" + "), ".f()".repeat(40_000));
        let parsed = parse(&src, Dialect::Python);
        assert!(errors(&parsed).is_empty());
        drop(parsed);
    }

    #[test]
    fn a_stub_is_its_own_dialect() {
        assert_eq!(Dialect::of_extension("pyi"), Some(Dialect::Stub));
        assert_eq!(Dialect::of_extension("py"), Some(Dialect::Python));
        assert_eq!(Dialect::of_extension("rs"), None);
    }
}
