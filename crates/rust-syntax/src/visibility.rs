//! Who sees a Rust item or `use` from outside its module: the one rule of Rust's visibility that every consumer of
//! psi-syntax reads, accio's index (its `use` records and item tables) and the summaries of `code-symbols` (the reach of
//! a declaration, which Branch Deck resolves a use by). A restricted visibility names the module it is restricted to as
//! an ancestor of its own, which Rust requires of `pub(in path)` (E0742): a count of modules up from its own
//! (`pub(super)`) or down from its crate root (`pub(in crate::a)`), resolved against the declaring module's path
//! (`scope`, `scope_len`), so a record holds no path and no other file's record (accio's decision
//! 2026-11-13-rust-restricted-visibility; one rule since 2026-11-21). The rule itself is `rust-visibility`, a crate with
//! no parser, re-exported here; this module reads it from a tree (`of`).

use ra_ap_syntax::AstNode;
use ra_ap_syntax::ast;

pub use rust_visibility::Visibility;

/// The visibility of an item or a `use` whose `pub` is `vis` (None: no `pub`).
pub fn of(vis: Option<&ast::Visibility>) -> Visibility {
    match vis {
        Some(vis) => Visibility::of_text(&vis.syntax().text().to_string()),
        None => Visibility::Private,
    }
}

#[cfg(test)]
mod tests {
    use super::{Visibility, of};
    use crate::parse;
    use ra_ap_syntax::AstNode;
    use ra_ap_syntax::ast::{self, HasVisibility};

    /// A `pub` reads the same from the tree and from the text a macro's tokens hold: every form, whitespace inside it
    /// too, and an item without one is private.
    #[test]
    fn a_pub_reads_the_same_from_its_tree_and_its_text() {
        let cases = [
            ("pub", Visibility::Public),
            ("pub(crate)", Visibility::Crate),
            ("pub(in crate)", Visibility::Crate),
            ("pub(self)", Visibility::Private),
            ("pub(in self)", Visibility::Private),
            ("pub(super)", Visibility::Up(1)),
            ("pub(in super::super)", Visibility::Up(2)),
            ("pub(in crate::a::b)", Visibility::Depth(2)),
            ("pub(in a::b)", Visibility::Depth(2)),
            ("pub ( in crate :: a )", Visibility::Depth(1)),
        ];
        for (text, expected) in cases {
            let file = parse(format!("{text} fn f() {{}}\n").as_bytes());
            let item = file.descendants().find_map(ast::Fn::cast).expect("a fn");
            assert_eq!(
                (of(item.visibility().as_ref()), Visibility::of_text(text)),
                (expected, expected),
                "{text}"
            );
        }
        let file = parse(b"fn f() {}\n");
        let item = file.descendants().find_map(ast::Fn::cast).expect("a fn");
        assert_eq!(
            (of(item.visibility().as_ref()), Visibility::of_text("")),
            (Visibility::Private, Visibility::Private)
        );
    }
}
