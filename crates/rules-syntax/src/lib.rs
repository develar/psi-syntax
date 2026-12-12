//! accio's rules file, `.accio/rules.toml`, read as the format of JetBrains/accio#3058 ("Accepted model
//! (2026-12-12)") defines it (decision 2026-12-12-rules-syntax-in-psi-syntax of accio).
//!
//! A rule is one atom with `when` / `unless` conditions over a scope, and the verdict forbid (the default) or
//! `require`:
//!
//! ```toml
//! [scope.engine]
//! paths = ["engine/"]
//! lang = "rust"
//!
//! [[rule]]
//! id = "frame-alloc"
//! message = "allocate from the frame arena inside a render pass, not from the heap"
//! scope = { base = "engine", paths = ["!engine/tools/"] }
//! call = { name = "Vec.with_capacity" }
//! when = { in = "function", name = '^render_' }
//! unless = { in = "function", preceded_by = { call = { name = "arena.reset" } } }
//! ```
//!
//! [`read`] gives the scopes and the rules that read without an error, and every error, each about a rule (by its id,
//! else its number) or a scope, with the bytes it points at and what to write; [`parse`] gives the rules or the
//! errors. Every value keeps its span in the file, and every text says the language it is written in
//! ([`model::Text::lang`]): a regex, a path, a type, a glob, code of the rule's example language, prose. The keys,
//! where each is allowed, the shape of its value and its language are one table, [`keys::KEYS`]: the reader validates
//! by it, [`schema`] writes the JSON Schema from it, and a highlighter colours a value by it.
//!
//! The format includes the refinements of 2026-12-12 to the model: a scope's `not`, `code` as the code of its files a
//! rule reads ([`model::RulesFile::code_read`]: its own, else each `any` member's, else its bases', which must agree,
//! else production), the atom `any = [atom, ...]`, written names with `not` and an argument count for `call` and
//! `ref`, `arg = { name | at, literal | text }` (one of `name` and `at`) in place of `key`, the declaration kinds `field`
//! (a Kotlin property, a primary-constructor `val` too) and `typealias` with `nullability = "any"`, and a condition
//! that names its function or class (`{ in = "function", name = '...' }`; a file is named by a scope). How a path
//! matches (segments skipped or not, `**`) is the consumer's: the reader parses no path.
//!
//! The reader checks the shape alone: the keys, the types of the values, the fixed words, the exactly-one
//! constraints, the ids (unique, of `[A-Za-z0-9_-]`) and the scope names (unique, of `[a-z0-9-]`, each one a rule or
//! a scope names declared, no scope building on itself). It compiles no regex and parses no path or type pattern:
//! their dialects are accio-text's and accio-check's, and which atoms `accio check` runs is accio-check's to say.
//! The keys of the previous format are errors that say what to write: `tests = true` is `code = "all"` in the scope,
//! a path or a list as a rule's `scope` is `scope = { paths = [...] }`, `key = "literal"` is
//! `arg = { at = 1, literal = true }`. The names of the keys are written once, in [`keys::KEYS`]; the reader asks a
//! table by [`keys::Field`], and walks every key of each context in a `match` without a rest arm.

pub mod keys;
pub mod model;
mod read;
mod schema;

pub use read::{parse, read, Error, Reading, Subject};
pub use schema::schema;

#[cfg(test)]
mod tests;
