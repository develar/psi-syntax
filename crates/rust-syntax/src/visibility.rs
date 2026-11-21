//! Who sees a Rust item or `use` from outside its module: the one rule of Rust's visibility that every consumer of
//! psi-syntax reads, accio's index (its `use` records and item tables) and the summaries of `code-symbols` (the reach of
//! a declaration, which Branch Deck resolves a use by). A restricted visibility names the module it is restricted to as
//! an ancestor of its own, which Rust requires of `pub(in path)` (E0742): a count of modules up from its own
//! (`pub(super)`) or down from its crate root (`pub(in crate::a)`), resolved against the declaring module's path
//! (`scope`, `scope_len`), so a record holds no path and no other file's record (accio's decision
//! 2026-11-13-rust-restricted-visibility; one rule here since 2026-11-21).

use ra_ap_syntax::AstNode;
use ra_ap_syntax::ast;

/// Who may name a Rust declaration from outside its module, as a glob or a path through the module reads it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Visibility {
    /// `pub`, and every declaration of a language with no such rule.
    #[default]
    Public,
    /// `pub(crate)`, `pub(in crate)`: its crate's modules.
    Crate,
    /// No `pub`, `pub(self)`, `pub(in self)`: its module and the modules inside it.
    Private,
    /// `pub(super)`, `pub(in super::super)`: the module this many levels above its own, at least one (`Visibility::up`),
    /// and the modules inside it.
    Up(u8),
    /// `pub(in crate::a::b)`, a 2015 `pub(in a::b)`: the ancestor this many modules below its crate root, at least one
    /// (`Visibility::depth`), and the modules inside it.
    Depth(u8),
}

impl Visibility {
    /// Restricted to the module `n` levels above its own: `Private` for none.
    pub fn up(n: u8) -> Visibility {
        if n == 0 { Visibility::Private } else { Visibility::Up(n) }
    }

    /// Restricted to the ancestor `n` modules below its crate root: `Crate` for none.
    pub fn depth(n: u8) -> Visibility {
        if n == 0 { Visibility::Crate } else { Visibility::Depth(n) }
    }

    /// The visibility of an item or a `use` whose `pub` is `vis` (None: no `pub`).
    pub fn of(vis: Option<&ast::Visibility>) -> Visibility {
        match vis {
            Some(vis) => Visibility::of_text(&vis.syntax().text().to_string()),
            None => Visibility::Private,
        }
    }

    /// The visibility a `pub` written as `text` gives: `pub`, `pub(crate)`, `pub(self)`, `pub(super)`, `pub(in path)`,
    /// whitespace and all, as the tokens of a macro's body hold it; text that is no `pub` reads as private. A
    /// restricted one counts the ancestor its path names: `super` and `self` by the modules up from its own (a name
    /// after a `super` leads back down), `crate::a::b` and a 2015 `a::b` by the modules down from the crate root.
    pub fn of_text(text: &str) -> Visibility {
        let Some(rest) = text.trim().strip_prefix("pub") else { return Visibility::Private };
        let Some(inner) = rest.trim_start().strip_prefix('(').and_then(|it| it.trim_end().strip_suffix(')')) else {
            return Visibility::Public;
        };
        let inner = inner.trim();
        // `in` and the path are two tokens: `pub(in crate::a)`, never a module named `incrate`
        let path = inner.strip_prefix("in").filter(|rest| rest.starts_with(char::is_whitespace)).unwrap_or(inner);
        let path: String = path.chars().filter(|it| !it.is_whitespace()).collect();
        let segments: Vec<&str> = path.trim_start_matches("::").split("::").filter(|it| !it.is_empty()).collect();
        let count = |n: usize| u8::try_from(n).unwrap_or(u8::MAX);
        match segments.first().copied() {
            Some("crate") => Visibility::depth(count(segments.len() - 1)),
            Some("self" | "super") => {
                let supers = segments.iter().filter(|it| **it == "super").count();
                let names = segments.iter().filter(|it| **it != "super" && **it != "self").count();
                Visibility::up(count(supers.saturating_sub(names)))
            }
            Some(_) => Visibility::depth(count(segments.len())),
            None => Visibility::Public,
        }
    }

    /// How many segments of the declaring module's path below its crate root (`of_len` of them) the module that sees a
    /// declaration of this visibility has: 0 for the crate, `of_len` for its own module; None for everyone. `Up` past
    /// the crate root stops at it. A `Depth` below the module names no ancestor, so the path disagrees with the
    /// compiler's (a `#[path]` the reader does not follow): it reads as `Crate`, a superset, which drops no use.
    pub fn scope_len(self, of_len: usize) -> Option<usize> {
        match self {
            Visibility::Public => None,
            Visibility::Crate => Some(0),
            Visibility::Private => Some(of_len),
            Visibility::Up(n) => Some(of_len.saturating_sub(n as usize)),
            Visibility::Depth(n) if (n as usize) <= of_len => Some(n as usize),
            Visibility::Depth(_) => Some(0),
        }
    }

    /// The module whose descendants see a declaration of this visibility in module `of` (a module identity,
    /// `krate::a::b`, whose first segment is its crate), a prefix of `of`; None for everyone (`scope_len`).
    pub fn scope(self, of: &str) -> Option<&str> {
        let ends: Vec<usize> = of.match_indices("::").map(|(i, _)| i).chain([of.len()]).collect();
        self.scope_len(ends.len() - 1).map(|len| &of[..ends[len]])
    }

    /// Does a declaration of this visibility in module `of` reach module `from`: `from` is its `scope` or inside it.
    pub fn reaches(self, of: &str, from: &str) -> bool {
        self.scope(of).is_none_or(|s| from == s || from.strip_prefix(s).is_some_and(|rest| rest.starts_with("::")))
    }

    /// `reaches` of two modules of one crate as their segments below its root (`[]` the crate itself): `from` starts
    /// with the segments of `of` that its `scope_len` keeps.
    pub fn reaches_path<S: AsRef<str>, T: AsRef<str>>(self, of: &[S], from: &[T]) -> bool {
        self.scope_len(of.len())
            .is_none_or(|len| from.len() >= len && of[..len].iter().zip(from).all(|(a, b)| a.as_ref() == b.as_ref()))
    }
}

#[cfg(test)]
mod tests {
    use super::Visibility;
    use crate::parse;
    use ra_ap_syntax::AstNode;
    use ra_ap_syntax::ast::{self, HasVisibility};

    /// A restricted visibility reaches the ancestor it names and the modules inside it: `pub(super)` its parent,
    /// `pub(in crate::a)` the crate's `a`, `pub(crate)` the crate (a test target's `w[tests]` too), a private one its
    /// own module; `Up` past the root stops there, a `Depth` below the module reads as the crate.
    #[test]
    fn a_restricted_visibility_reaches_the_ancestor_it_names() {
        let sees =
            |vis: Visibility, of: &str, from: &[&str]| from.iter().map(|f| vis.reaches(of, f)).collect::<Vec<_>>();
        assert_eq!(
            sees(Visibility::up(1), "w::a::b", &["w::a", "w::a::c", "w::a::b::t", "w::ab", "w::d", "w"]),
            [true, true, true, false, false, false]
        );
        assert_eq!(sees(Visibility::up(2), "w::a::b", &["w", "x"]), [true, false]);
        assert_eq!(sees(Visibility::up(5), "w::a", &["w::z", "x"]), [true, false]);
        assert_eq!(
            sees(Visibility::depth(1), "w::a::b::c", &["w::a::x", "w::a", "w::b", "w"]),
            [true, true, false, false]
        );
        assert_eq!(sees(Visibility::depth(3), "w::a", &["w::z"]), [true]);
        assert_eq!(sees(Visibility::Crate, "w[tests]::it", &["w[tests]", "w[tests]::x", "w::x"]), [true, true, false]);
        assert_eq!(sees(Visibility::Private, "w::a", &["w::a", "w::a::t", "w"]), [true, true, false]);
        assert_eq!(
            (Visibility::up(0), Visibility::depth(0), Visibility::Public.scope("w::a")),
            (Visibility::Private, Visibility::Crate, None)
        );
        assert_eq!(
            (Visibility::up(1).scope("w::a::b"), Visibility::depth(2).scope("w::a::b::c")),
            (Some("w::a"), Some("w::a::b"))
        );
    }

    /// The segments below a crate root reach as the identities do: the crate is `[]`, a private item of `a::b` reaches
    /// `a::b` and below, `pub(super)` of `a::b` all of `a`, `pub(in crate::a)` of `a::b::c` all of `a`, and a `Depth`
    /// below the module the whole crate.
    #[test]
    fn module_segments_reach_as_the_identities_do() {
        let sees = |vis: Visibility, of: &[&str], from: &[&[&str]]| {
            from.iter().map(|f| vis.reaches_path(of, f)).collect::<Vec<_>>()
        };
        assert_eq!(
            sees(Visibility::Private, &["a", "b"], &[&["a", "b"], &["a", "b", "t"], &["a"], &["a", "c"]]),
            [true, true, false, false]
        );
        assert_eq!(
            sees(Visibility::up(1), &["a", "b"], &[&["a"], &["a", "c"], &["d"], &[]]),
            [true, true, false, false]
        );
        assert_eq!(sees(Visibility::depth(1), &["a", "b", "c"], &[&["a", "x"], &["b"]]), [true, false]);
        assert_eq!(sees(Visibility::depth(3), &["a"], &[&["z"]]), [true]);
        assert_eq!(sees(Visibility::Crate, &["a"], &[&[], &["z", "y"]]), [true, true]);
        assert_eq!(sees(Visibility::Public, &["a"], &[&[]]), [true]);
    }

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
                (Visibility::of(item.visibility().as_ref()), Visibility::of_text(text)),
                (expected, expected),
                "{text}"
            );
        }
        let file = parse(b"fn f() {}\n");
        let item = file.descendants().find_map(ast::Fn::cast).expect("a fn");
        assert_eq!(
            (Visibility::of(item.visibility().as_ref()), Visibility::of_text("")),
            (Visibility::Private, Visibility::Private)
        );
    }
}
