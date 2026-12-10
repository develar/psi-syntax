//! The tokens of a Java file from the leaves of its PSI (`tokens`): `>>`, `>>>` and their assignments joined where the
//! parser read a shift, a string, a text block and the pieces of a string template whole, a doc comment whole as one
//! comment.

use crate::psi::{LeafKind, class_of, jvm_tokens};
use crate::{TokenClass, Tokens};
use java_syntax::{FileKind, Parser, TokenKind, Tree};
use std::cell::RefCell;

thread_local! {
  /// The thread's parser: psi-syntax keeps every buffer of a parse in it and reuses them from one file to the next
  static PARSER: RefCell<Parser> = RefCell::new(Parser::new());
}

/// The tree of a Java file from its bytes, every body expanded: the one Java parse of the crate and of `code-symbols`,
/// by one parser per thread
pub fn parse(source: &[u8]) -> Tree {
    let text = java_syntax::document_text(source);
    PARSER.with_borrow_mut(|parser| parser.parse(&*text, FileKind::default()))
}

/// The tokens of a Java text; `None` when it nests deeper than the parser reads
pub(crate) fn tokens(text: &str) -> Option<Tokens> {
    let tree = parse(text.as_bytes());
    jvm_tokens(&tree, text, TokenKind::is_comment, class)
}

const fn class(token: TokenKind) -> TokenClass {
    class_of(LeafKind {
        name: matches!(token, TokenKind::IDENTIFIER),
        literal: token.literal().is_some(),
        keyword: token.is_keyword(),
    })
}
