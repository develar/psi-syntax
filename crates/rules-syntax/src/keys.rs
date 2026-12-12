//! The one table of the format's keys ([`KEYS`]): where each key is allowed (its [`Context`]), the shape of its value
//! ([`Shape`]) and the language its text is written in ([`Lang`]), with the constraints between the keys of a table
//! ([`CONSTRAINTS`]) and the keys that were removed with what to write instead ([`REMOVED`]). The reader validates by
//! it, the JSON Schema is generated from it ([`crate::schema`]) and a highlighter colours a value by its [`Lang`]; no
//! other list of keys exists.

use crate::model::{Code, DeclarationKind, Nullability, Unit, Within};

/// A kind of table of the format, the place a key is allowed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Context {
    /// The file's top level.
    File,
    /// A scope: `[scope.<name>]`, an inline `scope = { ... }` of a rule, a table of `any`.
    Scope,
    /// A `[[rule]]`; it holds the keys of [`Context::Atom`] too.
    Rule,
    /// The atom keys, held by a rule and by an atom table; never a table of its own.
    Atom,
    /// A table that holds one atom alone: a condition's relation, a scope's `has`.
    AtomTable,
    /// A table of the list of an `any` atom: one atom, never `any` itself.
    AnyMember,
    /// One table of `when` or `unless`.
    Condition,
    /// `require = { ... }`.
    Require,
    /// `examples = { ... }`.
    Examples,
    /// `call = { ... }`.
    Call,
    /// `arg = { ... }` of a `call`.
    CallArg,
    /// `declaration = { ... }`, a scope's `declares`.
    Declaration,
    /// `not = { ... }` of a `declaration`.
    DeclarationNot,
    /// `literal_match = { ... }`.
    LiteralMatch,
    /// `text = { ... }`.
    Text,
    /// `ref = { ... }`.
    Ref,
    /// `property_key = { ... }`.
    PropertyKey,
}

impl Context {
    /// Does a table of this context hold the atom keys?
    pub fn holds_atoms(self) -> bool {
        matches!(self, Context::Rule | Context::AtomTable | Context::AnyMember)
    }

    /// The definitions of the keys a table of this context holds, the atom keys last.
    pub fn keys(self) -> impl Iterator<Item = &'static KeyDef> {
        let atom = move |k: &&KeyDef| self.holds_atoms() && k.context == Context::Atom && !(self == Context::AnyMember && k.field == Field::Atom(AtomKey::Any));
        KEYS.iter().filter(move |k| k.context == self).chain(KEYS.iter().filter(atom))
    }

    /// The definition of the key named `key` in a table of this context.
    pub fn key(self, key: &str) -> Option<&'static KeyDef> {
        self.keys().find(|k| k.key == key)
    }

    /// The name of the context in the JSON Schema's definitions.
    pub fn schema_name(self) -> &'static str {
        match self {
            Context::File => "file",
            Context::Scope => "scope",
            Context::Rule => "rule",
            Context::Atom => "atom",
            Context::AtomTable => "atomTable",
            Context::AnyMember => "anyMember",
            Context::Condition => "condition",
            Context::Require => "require",
            Context::Examples => "examples",
            Context::Call => "call",
            Context::CallArg => "callArg",
            Context::Declaration => "declaration",
            Context::DeclarationNot => "declarationNot",
            Context::LiteralMatch => "literalMatch",
            Context::Text => "text",
            Context::Ref => "ref",
            Context::PropertyKey => "propertyKey",
        }
    }
}

/// The language a text value is written in, which a highlighter colours it as. The reader checks the text of
/// [`Lang::Id`] and [`Lang::ScopeName`] alone ([`Lang::allows`]); a regex's dialect is accio-text's, a path's and a
/// type's are accio-check's, a glob's is `--scope`'s, and the reader compiles none of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lang {
    /// Prose: a message, a bundle name.
    Plain,
    /// A rule's id: letters, digits, `-` and `_`.
    Id,
    /// The name of a scope: lower-case letters, digits and `-`.
    ScopeName,
    /// A regex of accio-text's dialect (`text`, a declaration's `name`).
    Regex,
    /// The path of a declaration, its segments between `::` or `.` (`ledger::Book::{get,find}`, `std::fs::*`,
    /// `java.util.List.add`, `com.example.**`, `doClick(_)`).
    PathPattern,
    /// A type as the code writes it (`Option<Vec<_>>`, `{Set,List}<Int>?`).
    TypePattern,
    /// `--scope`'s syntax: a directory, a glob or a file, `!` to exclude.
    ScopeGlob,
    /// A glob over a module's name (`app.*.api`).
    ModuleGlob,
    /// A macro's name, `*` for any run of characters.
    MacroName,
    /// A name as the code writes it, compared segment by segment from the end (`emit`, `log.emit`, `.emit`
    /// for a qualified one alone), or a parameter's name.
    WrittenName,
    /// A language's name (`kotlin`, `java`, `rust`).
    Language,
    /// A word of a fixed set; the set is the key's [`Shape::Word`].
    Word,
    /// Code in the language of the rule's `examples.lang`.
    Example,
}

impl Lang {
    /// The value in a sentence, singular and plural: "a regex", "regexes".
    pub fn noun(self) -> (&'static str, &'static str) {
        match self {
            Lang::Plain => ("a text", "texts"),
            Lang::Id => ("an id", "ids"),
            Lang::ScopeName => ("a scope name", "scope names"),
            Lang::Regex => ("a regex", "regexes"),
            Lang::PathPattern => ("a path", "paths"),
            Lang::TypePattern => ("a type", "types"),
            Lang::ScopeGlob => ("a path", "paths"),
            Lang::ModuleGlob => ("a module glob", "module globs"),
            Lang::MacroName => ("a name", "names"),
            Lang::WrittenName => ("a name", "names"),
            Lang::Language => ("a language", "languages"),
            Lang::Word => ("a word", "words"),
            Lang::Example => ("a code sample", "code samples"),
        }
    }

    /// The characters a text of the language is made of, where the reader checks them; None for a language it
    /// leaves to its consumer.
    pub fn charset(self) -> Option<Charset> {
        match self {
            Lang::Id => Some(Charset { words: "letters, digits, `-` and `_`", class: "A-Za-z0-9_-", allows: |c| c.is_ascii_alphanumeric() || c == '-' || c == '_' }),
            Lang::ScopeName => Some(Charset { words: "lower-case letters, digits and `-`", class: "a-z0-9-", allows: |c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' }),
            _ => None,
        }
    }

    /// Is `text` a text of the language, as far as the reader checks it?
    pub fn allows(self, text: &str) -> bool {
        self.charset().is_none_or(|set| !text.is_empty() && text.chars().all(set.allows))
    }
}

/// The characters of a text: in words, as a regex class, and the test of one.
#[derive(Debug, Clone, Copy)]
pub struct Charset {
    pub words: &'static str,
    pub class: &'static str,
    pub allows: fn(char) -> bool,
}

/// A fixed set of words; the typed enum of each owns its words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WordSet {
    Code,
    Unit,
    DeclarationKind,
    Within,
    Nullability,
}

impl WordSet {
    pub fn words(self) -> Vec<&'static str> {
        match self {
            WordSet::Code => Code::WORDS.iter().map(|w| w.0).collect(),
            WordSet::Unit => Unit::WORDS.iter().map(|w| w.0).collect(),
            WordSet::DeclarationKind => DeclarationKind::WORDS.iter().map(|w| w.0).collect(),
            WordSet::Within => Within::WORDS.iter().map(|w| w.0).collect(),
            WordSet::Nullability => Nullability::WORDS.iter().map(|w| w.0).collect(),
        }
    }
}

/// The shape of a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// A string.
    Str(Lang),
    /// A string or a list of one or more.
    Strs(Lang),
    /// A word of the set.
    Word(WordSet),
    /// A word of the set or a list of one or more.
    Words(WordSet),
    /// `true` alone.
    True,
    /// `true` or `false`.
    Bool,
    /// An integer of at least this.
    Count(u64),
    /// A table of the context, inline or not.
    Table(Context),
    /// A table of the context or a list of one or more.
    Tables(Context),
    /// A list of one or more values of the shape.
    List(&'static Shape),
    /// The first of the shapes the value's TOML type fits.
    Or(&'static [Shape]),
    /// A table whose keys are names of [`Lang::ScopeName`] and whose values are tables of the context.
    Named(Context),
    /// An array of tables of the context, `[[key]]`.
    ArrayOfTables(Context),
}

macro_rules! key_enum {
    ($(#[$doc:meta])* $name:ident => $field:ident { $($variant:ident),* $(,)? }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $($variant),* }

        impl $name {
            /// Every key of the context.
            pub const ALL: &'static [$name] = &[$($name::$variant),*];

            /// The key's name in the file, from [`KEYS`].
            pub fn key(self) -> &'static str {
                Field::$field(self).key()
            }
        }

        impl From<$name> for Field {
            fn from(key: $name) -> Field {
                Field::$field(key)
            }
        }
    };
}

key_enum!(
    /// A key of the file's top level.
    FileKey => File { Scope, Rule }
);
key_enum!(
    /// A key of a scope.
    ScopeKey => Scope { Paths, Base, Lang, Code, Module, Imports, Declares, Has, Any, Not }
);
key_enum!(
    /// A key of a rule beside its atom.
    RuleKey => Rule { Id, Message, Scope, When, Unless, Require, Examples }
);
key_enum!(
    /// An atom key.
    AtomKey => Atom { Call, Index, Macro, Declaration, LiteralMatch, LiteralTable, Text, Ref, Import, Package, Any, PropertyKey }
);
key_enum!(
    /// A key of a condition.
    ConditionKey => Condition { In, Name, Has, PrecededBy, FollowedBy }
);
key_enum!(
    /// A key of `require`.
    RequireKey => Require { Exactly, Min, Max }
);
key_enum!(
    /// A key of `examples`.
    ExamplesKey => Examples { Lang, Bad, Ok }
);
key_enum!(
    /// A key of `call`.
    CallKey => Call { Path, Name, Not, Arg }
);
key_enum!(
    /// A key of a call's `arg`.
    ArgKey => CallArg { Name, At, Literal, Text }
);
key_enum!(
    /// A key of `declaration`.
    DeclarationKey => Declaration { Kind, Name, Type, Nested, Nullability, Extends, Owner, Annotation, Not }
);
key_enum!(
    /// A key of a declaration's `not`.
    DeclarationNotKey => DeclarationNot { Name, Type }
);
key_enum!(
    /// A key of `literal_match`.
    LiteralMatchKey => LiteralMatch { MinArms }
);
key_enum!(
    /// A key of `text`.
    TextKey => Text { Pattern, In }
);
key_enum!(
    /// A key of `ref`.
    RefKey => Ref { Path, Name, Not }
);
key_enum!(
    /// A key of `property_key`.
    PropertyKeyKey => PropertyKey { Bundle }
);

/// A key of the format by the context it belongs to: what the reader asks a table for. Its name, shape and language
/// are its entry of [`KEYS`]; the reader names no key by its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    File(FileKey),
    Scope(ScopeKey),
    Rule(RuleKey),
    Atom(AtomKey),
    Condition(ConditionKey),
    Require(RequireKey),
    Examples(ExamplesKey),
    Call(CallKey),
    CallArg(ArgKey),
    Declaration(DeclarationKey),
    DeclarationNot(DeclarationNotKey),
    LiteralMatch(LiteralMatchKey),
    Text(TextKey),
    Ref(RefKey),
    PropertyKey(PropertyKeyKey),
}

impl Field {
    /// The context the key is allowed in.
    pub const fn context(self) -> Context {
        match self {
            Field::File(_) => Context::File,
            Field::Scope(_) => Context::Scope,
            Field::Rule(_) => Context::Rule,
            Field::Atom(_) => Context::Atom,
            Field::Condition(_) => Context::Condition,
            Field::Require(_) => Context::Require,
            Field::Examples(_) => Context::Examples,
            Field::Call(_) => Context::Call,
            Field::CallArg(_) => Context::CallArg,
            Field::Declaration(_) => Context::Declaration,
            Field::DeclarationNot(_) => Context::DeclarationNot,
            Field::LiteralMatch(_) => Context::LiteralMatch,
            Field::Text(_) => Context::Text,
            Field::Ref(_) => Context::Ref,
            Field::PropertyKey(_) => Context::PropertyKey,
        }
    }

    /// The key's entry of [`KEYS`]; every field has one (`tests::the_table_holds_each_key_once`).
    pub fn def(self) -> &'static KeyDef {
        KEYS.iter().find(|k| k.field == self).expect("every field has its entry in KEYS")
    }

    /// The key's name in the file.
    pub fn key(self) -> &'static str {
        self.def().key
    }

    /// Every field.
    pub fn all() -> Vec<Field> {
        let mut out: Vec<Field> = Vec::new();
        out.extend(FileKey::ALL.iter().map(|&k| Field::from(k)));
        out.extend(ScopeKey::ALL.iter().map(|&k| Field::from(k)));
        out.extend(RuleKey::ALL.iter().map(|&k| Field::from(k)));
        out.extend(AtomKey::ALL.iter().map(|&k| Field::from(k)));
        out.extend(ConditionKey::ALL.iter().map(|&k| Field::from(k)));
        out.extend(RequireKey::ALL.iter().map(|&k| Field::from(k)));
        out.extend(ExamplesKey::ALL.iter().map(|&k| Field::from(k)));
        out.extend(CallKey::ALL.iter().map(|&k| Field::from(k)));
        out.extend(ArgKey::ALL.iter().map(|&k| Field::from(k)));
        out.extend(DeclarationKey::ALL.iter().map(|&k| Field::from(k)));
        out.extend(DeclarationNotKey::ALL.iter().map(|&k| Field::from(k)));
        out.extend(LiteralMatchKey::ALL.iter().map(|&k| Field::from(k)));
        out.extend(TextKey::ALL.iter().map(|&k| Field::from(k)));
        out.extend(RefKey::ALL.iter().map(|&k| Field::from(k)));
        out.extend(PropertyKeyKey::ALL.iter().map(|&k| Field::from(k)));
        out
    }
}

/// One key: which field it is (and so its context), its name in the file, its value's shape, and what it says.
#[derive(Debug)]
pub struct KeyDef {
    pub field: Field,
    pub context: Context,
    pub key: &'static str,
    pub shape: Shape,
    pub doc: &'static str,
    /// Said after the shape when a value does not fit it.
    pub hint: Option<&'static str>,
    /// The language the key's texts are written in instead of the shape's, where the table holds this sibling key.
    pub lang_beside: Option<(Field, Lang)>,
}

const fn key(field: Field, key: &'static str, shape: Shape, doc: &'static str) -> KeyDef {
    KeyDef { field, context: field.context(), key, shape, doc, hint: None, lang_beside: None }
}

const fn hinted(field: Field, key: &'static str, shape: Shape, doc: &'static str, hint: &'static str) -> KeyDef {
    KeyDef { field, context: field.context(), key, shape, doc, hint: Some(hint), lang_beside: None }
}

const fn beside(field: Field, key: &'static str, shape: Shape, doc: &'static str, sibling: Field, lang: Lang) -> KeyDef {
    KeyDef { field, context: field.context(), key, shape, doc, hint: None, lang_beside: Some((sibling, lang)) }
}

use Context as C;
use Field as F;
use Lang as L;
use Shape as S;

const SCOPE_REF: Shape = S::Or(&[S::Str(L::ScopeName), S::Table(C::Scope)]);

/// Every key of the format.
pub static KEYS: &[KeyDef] = &[
    key(F::File(FileKey::Scope), "scope", S::Named(C::Scope), "The named scopes, `[scope.<name>]`: predicates over files, every key of which holds."),
    key(F::File(FileKey::Rule), "rule", S::ArrayOfTables(C::Rule), "The rules, one `[[rule]]` each."),
    key(F::Scope(ScopeKey::Paths), "paths", S::Strs(L::ScopeGlob), "`--scope` syntax: directories, globs, files, `!` to exclude."),
    key(F::Scope(ScopeKey::Base), "base", S::Strs(L::ScopeName), "A scope name or a list of names: the file is in each."),
    key(F::Scope(ScopeKey::Lang), "lang", S::Strs(L::Language), "A language as accio names it, or a list: the file is written in one (`kotlin` takes `.kts` too)."),
    key(F::Scope(ScopeKey::Code), "code", S::Word(WordSet::Code), "Which code of the scope's files a rule reads: production, tests or all; else what its members or its bases read, else production."),
    key(F::Scope(ScopeKey::Module), "module", S::Str(L::ModuleGlob), "A glob over the name of the module that holds the file (JPS, Bazel, Cargo, ...)."),
    key(F::Scope(ScopeKey::Imports), "imports", S::Str(L::PathPattern), "The file imports a declaration or a package the written path matches, no segment skipped."),
    key(F::Scope(ScopeKey::Declares), "declares", S::Table(C::Declaration), "The file declares a declaration the matcher takes."),
    key(F::Scope(ScopeKey::Has), "has", S::Table(C::AtomTable), "The file holds a hit of the atom."),
    key(F::Scope(ScopeKey::Any), "any", S::List(&SCOPE_REF), "Scope names or inline scope tables: the file is in one of them."),
    key(F::Scope(ScopeKey::Not), "not", S::Strs(L::ScopeName), "A scope name or a list of names: the file is in none of them."),
    hinted(F::Rule(RuleKey::Id), "id", S::Str(L::Id), "The rule's id, unique in the file: letters, digits, `-` and `_`.", "the id is letters, digits, `-` and `_`"),
    key(F::Rule(RuleKey::Message), "message", S::Str(L::Plain), "What to write instead."),
    hinted(F::Rule(RuleKey::Scope), "scope", SCOPE_REF, "The files the rule reads: a scope name or an inline scope table; every file when absent.", "write a path as `scope = { paths = [\"src/\"] }`"),
    key(F::Rule(RuleKey::When), "when", S::Tables(C::Condition), "Conditions that each hold for a hit to count."),
    key(F::Rule(RuleKey::Unless), "unless", S::Tables(C::Condition), "Conditions one of which keeps a hit out."),
    key(F::Rule(RuleKey::Require), "require", S::Or(&[S::True, S::Table(C::Require)]), "The rule requires hits in its scope instead of forbidding them: `true` for at least one, or a count."),
    key(F::Rule(RuleKey::Examples), "examples", S::Table(C::Examples), "Code samples the rule must find (`bad`) and must not find (`ok`)."),
    key(F::Atom(AtomKey::Call), "call", S::Or(&[S::Strs(L::PathPattern), S::Table(C::Call)]), "A call or a member read by the paths of the declarations it resolves to; or a call by its written name (`x(`, `a.x(`)."),
    key(F::Atom(AtomKey::Index), "index", S::Strs(L::PathPattern), "An index by a text literal whose receiver's type is one of the paths."),
    key(F::Atom(AtomKey::Macro), "macro", S::Strs(L::MacroName), "A macro call of one of the names."),
    key(F::Atom(AtomKey::Declaration), "declaration", S::Table(C::Declaration), "A declaration of a kind, a name, a type, a supertype, an owner or an annotation."),
    key(F::Atom(AtomKey::LiteralMatch), "literal_match", S::Or(&[S::True, S::Table(C::LiteralMatch)]), "A `match` with arms of text literals."),
    key(F::Atom(AtomKey::LiteralTable), "literal_table", S::True, "A `match` that maps each variant to a text literal, or each text literal to a variant."),
    key(F::Atom(AtomKey::Text), "text", S::Or(&[S::Str(L::Regex), S::Table(C::Text)]), "A regex over the code, the comments or the text literals of a file."),
    key(F::Atom(AtomKey::Ref), "ref", S::Or(&[S::Strs(L::PathPattern), S::Table(C::Ref)]), "Every use of a declaration in code, calls and member reads too, never an import line."),
    key(F::Atom(AtomKey::Import), "import", S::Strs(L::PathPattern), "An import whose written path the pattern matches, no segment skipped; a star import imports its package."),
    key(F::Atom(AtomKey::Package), "package", S::Strs(L::PathPattern), "A package declaration whose written path the pattern matches, no segment skipped."),
    key(F::Atom(AtomKey::Any), "any", S::List(&S::Table(C::AnyMember)), "Atoms, one per table: the hits of each; no `any` inside."),
    key(F::Atom(AtomKey::PropertyKey), "property_key", S::Or(&[S::True, S::Table(C::PropertyKey)]), "A text literal passed as a key of a `.properties` bundle that the bundle does not hold."),
    key(F::Condition(ConditionKey::In), "in", S::Word(WordSet::Unit), "The unit: the innermost enclosing function, class or the file."),
    key(F::Condition(ConditionKey::Name), "name", S::Str(L::Regex), "A regex the name of the unit holds a match of; a function or a class alone, a file is named by a scope."),
    key(F::Condition(ConditionKey::Has), "has", S::Table(C::AtomTable), "The unit holds a hit of the atom."),
    key(F::Condition(ConditionKey::PrecededBy), "preceded_by", S::Table(C::AtomTable), "A hit of the atom starts before the rule's hit in the unit."),
    key(F::Condition(ConditionKey::FollowedBy), "followed_by", S::Table(C::AtomTable), "A hit of the atom starts after the rule's hit in the unit."),
    key(F::Require(RequireKey::Exactly), "exactly", S::Count(0), "The number of hits."),
    key(F::Require(RequireKey::Min), "min", S::Count(0), "The fewest hits."),
    key(F::Require(RequireKey::Max), "max", S::Count(0), "The most hits."),
    key(F::Examples(ExamplesKey::Lang), "lang", S::Str(L::Language), "The language of the samples."),
    key(F::Examples(ExamplesKey::Bad), "bad", S::Strs(L::Example), "Samples the rule finds."),
    key(F::Examples(ExamplesKey::Ok), "ok", S::Strs(L::Example), "Samples the rule does not find."),
    key(F::Call(CallKey::Path), "path", S::Strs(L::PathPattern), "The paths of the declarations the call resolves to."),
    key(F::Call(CallKey::Name), "name", S::Strs(L::WrittenName), "The name the call writes, a syntax hit: a declaration is no call."),
    key(F::Call(CallKey::Not), "not", S::Strs(L::WrittenName), "Written names whose calls are no hit."),
    key(F::Call(CallKey::Arg), "arg", S::Table(C::CallArg), "The argument the call must pass."),
    key(F::CallArg(ArgKey::Name), "name", S::Strs(L::WrittenName), "The parameter the argument binds."),
    key(F::CallArg(ArgKey::At), "at", S::Count(1), "The argument's position past the receiver, from 1."),
    key(F::CallArg(ArgKey::Literal), "literal", S::True, "The argument is a text literal alone."),
    key(F::CallArg(ArgKey::Text), "text", S::Str(L::Regex), "A regex over the content of the text literal the argument is; implies `literal`."),
    key(F::Declaration(DeclarationKey::Kind), "kind", S::Words(WordSet::DeclarationKind), "The kinds of declaration; every kind when absent."),
    key(F::Declaration(DeclarationKey::Name), "name", S::Str(L::Regex), "A regex the name holds a match of."),
    key(F::Declaration(DeclarationKey::Type), "type", S::Strs(L::TypePattern), "The type, one of the patterns."),
    key(F::Declaration(DeclarationKey::Nested), "nested", S::Bool, "The type matches inside the declared type too."),
    key(F::Declaration(DeclarationKey::Nullability), "nullability", S::Word(WordSet::Nullability), "`any`: a type is read without its `?` marks, at any depth."),
    key(F::Declaration(DeclarationKey::Extends), "extends", S::Strs(L::TypePattern), "A supertype, one of the patterns."),
    key(F::Declaration(DeclarationKey::Owner), "owner", S::Str(L::Regex), "A regex the name of the enclosing type holds a match of."),
    key(F::Declaration(DeclarationKey::Annotation), "annotation", S::Strs(L::TypePattern), "An annotation, one of the patterns."),
    key(F::Declaration(DeclarationKey::Not), "not", S::Table(C::DeclarationNot), "A name or a type that keeps a declaration out."),
    key(F::DeclarationNot(DeclarationNotKey::Name), "name", S::Str(L::Regex), "A regex whose match in the name keeps the declaration out."),
    key(F::DeclarationNot(DeclarationNotKey::Type), "type", S::Strs(L::TypePattern), "Types that keep the declaration out."),
    key(F::LiteralMatch(LiteralMatchKey::MinArms), "min_arms", S::Count(1), "The fewest arms of text literals."),
    key(F::Text(TextKey::Pattern), "pattern", S::Str(L::Regex), "The regex."),
    key(F::Text(TextKey::In), "in", S::Word(WordSet::Within), "Where a match counts, by the byte it starts at: code (the default), comment, text or any."),
    key(F::Ref(RefKey::Path), "path", S::Strs(L::PathPattern), "The paths of the declarations: every use of one in code, calls and member reads too."),
    key(F::Ref(RefKey::Name), "name", S::Strs(L::WrittenName), "The syntax form: each identifier written in code with the qualifier before it, outside comments, text literals and import lines, never the name a declaration declares."),
    beside(F::Ref(RefKey::Not), "not", S::Strs(L::PathPattern), "Uses that are no hit: paths beside `path`, written names beside `name`.", F::Ref(RefKey::Name), L::WrittenName),
    key(F::PropertyKey(PropertyKeyKey::Bundle), "bundle", S::Str(L::Plain), "The bundle, where no `@PropertyKey` annotation of the parameter names it."),
];

/// A constraint between the keys of one table.
#[derive(Debug, Clone, Copy)]
pub enum Constraint {
    /// The key is present; the hint says what to write.
    Required(Field, &'static str),
    /// Exactly one key of the atom keys is present.
    OneAtom,
    /// Exactly one of the keys is present.
    ExactlyOne(&'static [Field]),
    /// At least one of the keys is present.
    AtLeastOne(&'static [Field], &'static str),
    /// The key and any of the others are not present together.
    Excludes(Field, &'static [Field], &'static str),
    /// The key does not stand beside a word key that holds this word (the word read from its enum).
    ExcludedByWord(Field, Field, fn() -> &'static str, &'static str),
}

/// The constraints of each context.
pub static CONSTRAINTS: &[(Context, Constraint)] = &[
    (C::Rule, Constraint::Required(F::Rule(RuleKey::Id), "")),
    (C::Rule, Constraint::Required(F::Rule(RuleKey::Message), "say what to write instead")),
    (C::Rule, Constraint::OneAtom),
    (C::AtomTable, Constraint::OneAtom),
    (C::AnyMember, Constraint::OneAtom),
    (C::Condition, Constraint::Required(F::Condition(ConditionKey::In), "write `in = \"function\"`, `\"class\"` or `\"file\"`")),
    (
        C::Condition,
        Constraint::AtLeastOne(
            &[F::Condition(ConditionKey::Name), F::Condition(ConditionKey::Has), F::Condition(ConditionKey::PrecededBy), F::Condition(ConditionKey::FollowedBy)],
            "a condition names its unit, relates an atom to the hit, or both",
        ),
    ),
    (C::Condition, Constraint::Excludes(F::Condition(ConditionKey::Has), &[F::Condition(ConditionKey::PrecededBy), F::Condition(ConditionKey::FollowedBy)], "a condition holds one relation")),
    (C::Condition, Constraint::Excludes(F::Condition(ConditionKey::PrecededBy), &[F::Condition(ConditionKey::FollowedBy)], "a condition holds one relation")),
    (C::Condition, Constraint::ExcludedByWord(F::Condition(ConditionKey::Name), F::Condition(ConditionKey::In), || Unit::File.word(), "a file is named by a scope")),
    (C::Require, Constraint::AtLeastOne(&[F::Require(RequireKey::Exactly), F::Require(RequireKey::Min), F::Require(RequireKey::Max)], "or write `require = true` for at least one hit")),
    (C::Require, Constraint::Excludes(F::Require(RequireKey::Exactly), &[F::Require(RequireKey::Min), F::Require(RequireKey::Max)], "write either `exactly` or `min` and `max`")),
    (C::Examples, Constraint::Required(F::Examples(ExamplesKey::Lang), "name the language of the samples")),
    (C::Examples, Constraint::AtLeastOne(&[F::Examples(ExamplesKey::Bad), F::Examples(ExamplesKey::Ok)], "write the samples the rule finds in `bad` and those it does not in `ok`")),
    (C::Call, Constraint::ExactlyOne(&[F::Call(CallKey::Path), F::Call(CallKey::Name)])),
    (C::Call, Constraint::Excludes(F::Call(CallKey::Not), &[F::Call(CallKey::Path)], "`not` leaves out written names: write the call with `name`")),
    (C::CallArg, Constraint::ExactlyOne(&[F::CallArg(ArgKey::Name), F::CallArg(ArgKey::At)])),
    (C::CallArg, Constraint::Excludes(F::CallArg(ArgKey::Literal), &[F::CallArg(ArgKey::Text)], "`text` implies `literal`")),
    (
        C::Declaration,
        Constraint::AtLeastOne(
            &[
                F::Declaration(DeclarationKey::Name),
                F::Declaration(DeclarationKey::Type),
                F::Declaration(DeclarationKey::Extends),
                F::Declaration(DeclarationKey::Owner),
                F::Declaration(DeclarationKey::Annotation),
                F::Declaration(DeclarationKey::Not),
            ],
            "",
        ),
    ),
    (C::DeclarationNot, Constraint::AtLeastOne(&[F::DeclarationNot(DeclarationNotKey::Name), F::DeclarationNot(DeclarationNotKey::Type)], "")),
    (C::LiteralMatch, Constraint::Required(F::LiteralMatch(LiteralMatchKey::MinArms), "")),
    (C::Text, Constraint::Required(F::Text(TextKey::Pattern), "")),
    (C::Ref, Constraint::ExactlyOne(&[F::Ref(RefKey::Path), F::Ref(RefKey::Name)])),
];

/// Keys of the previous format: an error that says what to write instead.
pub static REMOVED: &[(Context, &str, &str)] = &[
    (C::Rule, "tests", "`tests` is gone: test code is what a scope reads; write `code = \"all\"` (or `code = \"tests\"`) in it, `scope = { base = \"...\", code = \"all\" }`"),
    (C::Scope, "tests", "`tests` is gone: write `code = \"all\"` or `code = \"tests\"`"),
    (C::Scope, "except", "a scope has no `except`: write each excluded path in `paths` with a leading `!`"),
    (C::Call, "key", "`key = \"literal\"` is gone: write `arg = { at = 1, literal = true }`"),
];

/// The atom keys a table of the context holds.
pub fn atoms(ctx: Context) -> impl Iterator<Item = &'static str> {
    ctx.keys().filter(|k| k.context == Context::Atom).map(|k| k.key)
}
