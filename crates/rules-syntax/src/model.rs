//! The rules file as typed values. Every value keeps its byte span in the file, and every text says the language it
//! is written in ([`Text::lang`]).

use std::ops::Range;

use crate::keys::{AtomKey, ConditionKey, Lang, ScopeKey};

/// A byte range of the file.
pub type Span = Range<usize>;

/// A string value: its text as TOML reads it, the span of its literal (quotes included) and its language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    pub text: String,
    pub span: Span,
    pub lang: Lang,
}

impl Text {
    /// The span of the literal's body in `source`, between its quotes (and after the newline that opens a multi-line
    /// string); a bare key (a scope's name) is its body. A literal string's body is its text; a basic string's may
    /// hold escapes.
    pub fn body(&self, source: &str) -> Span {
        let literal = &source[self.span.clone()];
        let quotes = if literal.starts_with("'''") || literal.starts_with("\"\"\"") {
            3
        } else {
            usize::from(literal.starts_with(['\'', '"']))
        };
        let mut start = self.span.start + quotes;
        if quotes == 3 {
            let rest = &source[start..];
            start += if rest.starts_with("\r\n") { 2 } else { usize::from(rest.starts_with('\n')) };
        }
        start..(self.span.end - quotes).max(start)
    }
}

/// A value and its span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spanned<T> {
    pub value: T,
    pub span: Span,
}

/// The rules file: its named scopes in the order written, and its rules.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RulesFile {
    pub scopes: Vec<NamedScope>,
    pub rules: Vec<Rule>,
}

impl RulesFile {
    /// The named scope `name`, by a scan of the scopes; the reader's checks resolve names through a map instead.
    pub fn scope(&self, name: &str) -> Option<&NamedScope> {
        self.scopes.iter().find(|s| s.name.text == name)
    }

    /// The code of its files a scope reads ([`Scope`]): the code it writes; else, with `any`, what each member reads;
    /// else what its bases read, which agree in a file that reads without an error; else production.
    pub fn code_read(&self, scope: &Scope) -> CodeRead {
        CodeReads::new(self).of(scope).unwrap_or_else(|d| d.first.1)
    }

    /// Every text of the file, in the order of the model (scopes, then rules), each with its span and language: what a
    /// highlighter colours.
    pub fn texts(&self) -> Vec<&Text> {
        let mut out = Vec::new();
        for s in &self.scopes {
            out.push(&s.name);
            s.scope.texts(&mut out);
        }
        for r in &self.rules {
            out.extend([&r.id, &r.message]);
            match &r.scope {
                Some(ScopeRef::Name(n)) => out.push(n),
                Some(ScopeRef::Inline(s)) => s.texts(&mut out),
                None => {}
            }
            r.atom.kind.texts(&mut out);
            for c in r.when.iter().chain(&r.unless) {
                out.extend(&c.name);
                if let Some(related) = &c.related {
                    related.atom.kind.texts(&mut out);
                }
            }
            if let Some(e) = &r.examples {
                out.push(&e.lang);
                out.extend(e.bad.iter().chain(&e.ok));
            }
        }
        out
    }
}

/// `[scope.<name>]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedScope {
    /// The name; its span is the key's.
    pub name: Text,
    pub scope: Scope,
}

/// A predicate over files, every key of which holds (`base` intersects the files, `any` unites them, `not` takes
/// them out), and the code of those files a rule reads. `code` is no predicate over files: a scope reads the code it
/// writes; else, with `any`, what each member reads; else what its bases read, which must agree (the reader's error
/// says to write `code`); else production. So `{ base = "app", code = "all" }` is the files of `app` with their
/// tests. [`RulesFile::code_read`] answers it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scope {
    pub span: Span,
    pub paths: Vec<Text>,
    pub base: Vec<Text>,
    pub lang: Vec<Text>,
    pub code: Option<Spanned<Code>>,
    pub module: Option<Text>,
    pub imports: Option<Text>,
    pub declares: Option<Declaration>,
    pub has: Option<Box<Atom>>,
    pub any: Vec<ScopeRef>,
    pub not: Vec<Text>,
}

impl Scope {
    /// This scope and the scopes written inline in its `any`, at any depth.
    pub fn with_inline(&self) -> Vec<&Scope> {
        let mut out = vec![self];
        for r in &self.any {
            if let ScopeRef::Inline(s) = r {
                out.extend(s.with_inline());
            }
        }
        out
    }

    /// The names of the scopes this one builds on, its own `base`, `any` and `not` and those of its inline tables.
    pub fn names(&self) -> Vec<&Text> {
        self.references().into_iter().map(|r| r.1).collect()
    }

    /// The names of the scopes this one builds on, each with the key that names it.
    pub fn references(&self) -> Vec<(ScopeKey, &Text)> {
        let mut out: Vec<(ScopeKey, &Text)> = self.base.iter().map(|n| (ScopeKey::Base, n)).collect();
        for r in &self.any {
            match r {
                ScopeRef::Name(n) => out.push((ScopeKey::Any, n)),
                ScopeRef::Inline(s) => out.extend(s.references().into_iter().map(|(_, n)| (ScopeKey::Any, n))),
            }
        }
        out.extend(self.not.iter().map(|n| (ScopeKey::Not, n)));
        out
    }
}

impl Scope {
    fn texts<'a>(&'a self, out: &mut Vec<&'a Text>) {
        out.extend(self.paths.iter().chain(&self.base).chain(&self.lang).chain(&self.module).chain(&self.imports));
        if let Some(d) = &self.declares {
            d.texts(out);
        }
        if let Some(a) = &self.has {
            a.kind.texts(out);
        }
        for r in &self.any {
            match r {
                ScopeRef::Name(n) => out.push(n),
                ScopeRef::Inline(s) => s.texts(out),
            }
        }
        out.extend(&self.not);
    }
}

/// The code of its files a scope reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeRead {
    Code(Code),
    /// Each member of its `any` reads its own.
    EachMember,
}

impl CodeRead {
    /// In a sentence: "production", "each member's".
    pub fn words(self) -> &'static str {
        match self {
            CodeRead::Code(code) => code.word(),
            CodeRead::EachMember => "each member's",
        }
    }
}

/// Which code scopes read, each named scope read once: the work is linear in the file whatever its bases share, and
/// the walk down a chain of bases keeps its own stack, so no input sets the depth of a recursion.
pub(crate) struct CodeReads<'f> {
    file: &'f RulesFile,
    /// The named scopes by name, built once.
    index: std::collections::HashMap<&'f str, usize>,
    /// Per named scope: not read yet (`None`); being read, on a cycle or with bases that disagree (`Some(None)`); read.
    memo: Vec<Option<Option<CodeRead>>>,
    /// The scopes and bases visited, a bound the tests hold.
    pub steps: usize,
}

/// What a scope reads by its own keys alone: its `code`, else each member's for an `any`; `None` when its bases decide.
fn own_read(scope: &Scope) -> Option<CodeRead> {
    match (&scope.code, scope.any.is_empty()) {
        (Some(code), _) => Some(CodeRead::Code(code.value)),
        (None, false) => Some(CodeRead::EachMember),
        (None, true) => None,
    }
}

impl<'f> CodeReads<'f> {
    pub fn new(file: &'f RulesFile) -> CodeReads<'f> {
        let index = file.scopes.iter().enumerate().map(|(i, s)| (s.name.text.as_str(), i)).collect();
        CodeReads { file, index, memo: vec![None; file.scopes.len()], steps: 0 }
    }

    /// What `scope` reads, or the two of its own bases that read different code. A base that is undeclared, on a
    /// cycle or whose own bases disagree (each an error at its own place) is left out of the agreement.
    pub fn of(&mut self, scope: &Scope) -> Result<CodeRead, CodeDisagreement> {
        self.steps += 1;
        if let Some(read) = own_read(scope) {
            return Ok(read);
        }
        let mut read: Option<(&str, CodeRead)> = None;
        for base in &scope.base {
            self.steps += 1;
            let Some(&i) = self.index.get(base.text.as_str()) else { continue };
            let Some(this) = self.named(i) else { continue };
            match read {
                Some((first, code)) if code != this => {
                    return Err(CodeDisagreement { first: (first.to_string(), code), second: (base.text.clone(), this) });
                }
                Some(_) => {}
                None => read = Some((&base.text, this)),
            }
        }
        Ok(read.map_or(CodeRead::Code(Code::Production), |r| r.1))
    }

    /// The read of the named scope `root`, its bases read first by an explicit stack: each frame is a scope, the next of
    /// its bases to take and the read its bases agree on so far.
    fn named(&mut self, root: usize) -> Option<CodeRead> {
        if let Some(read) = self.memo[root] {
            return read;
        }
        let file = self.file;
        self.memo[root] = Some(None);
        let mut stack: Vec<(usize, usize, Option<CodeRead>)> = vec![(root, 0, None)];
        while let Some(&mut (at, ref mut next, ref mut read)) = stack.last_mut() {
            self.steps += 1;
            let scope = &file.scopes[at].scope;
            // `Some(result)` once the frame is done, `None` to descend into the base at `next` first.
            let done: Option<Option<CodeRead>> = match own_read(scope) {
                Some(own) => Some(Some(own)),
                None => loop {
                    let Some(base) = scope.base.get(*next) else { break Some(Some(read.unwrap_or(CodeRead::Code(Code::Production)))) };
                    self.steps += 1;
                    let Some(&b) = self.index.get(base.text.as_str()) else {
                        *next += 1;
                        continue;
                    };
                    match self.memo[b] {
                        None => break None,
                        Some(None) => *next += 1,
                        Some(Some(this)) => {
                            *next += 1;
                            match *read {
                                Some(code) if code != this => break Some(None),
                                Some(_) => {}
                                None => *read = Some(this),
                            }
                        }
                    }
                },
            };
            match done {
                Some(result) => {
                    self.memo[at] = Some(result);
                    stack.pop();
                }
                None => {
                    let b = self.index[scope.base[*next].text.as_str()];
                    self.memo[b] = Some(None);
                    stack.push((b, 0, None));
                }
            }
        }
        self.memo[root].flatten()
    }
}

/// Two bases of a scope that read different code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CodeDisagreement {
    pub first: (String, CodeRead),
    pub second: (String, CodeRead),
}

/// A scope by its name or written inline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopeRef {
    Name(Text),
    Inline(Box<Scope>),
}

macro_rules! words {
    ($(#[$doc:meta])* $name:ident { $($(#[$vdoc:meta])* $variant:ident = $word:literal),* $(,)? }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $($(#[$vdoc])* $variant),* }

        impl $name {
            /// The words of the file and the value each says.
            pub const WORDS: &'static [(&'static str, $name)] = &[$(($word, $name::$variant)),*];

            pub fn parse(word: &str) -> Option<$name> {
                Self::WORDS.iter().find(|w| w.0 == word).map(|w| w.1)
            }

            pub fn word(self) -> &'static str {
                Self::WORDS.iter().find(|w| w.1 == self).map(|w| w.0).unwrap_or_default()
            }
        }
    };
}

words!(
    /// The code a scope reads.
    Code { Production = "production", Tests = "tests", All = "all" }
);

words!(
    /// The unit of a condition: the innermost enclosing declaration of the kind, or the file.
    Unit { Function = "function", Class = "class", File = "file" }
);

words!(
    /// A kind of declaration.
    DeclarationKind {
        /// A member variable of a type: a Rust or Java field, a Kotlin property, a constant, a static.
        Field = "field",
        /// A parameter of a function or of a closure.
        Parameter = "parameter",
        /// A local variable.
        Local = "local",
        /// A function: its type is its return type.
        Function = "function",
        Class = "class",
        Interface = "interface",
        Object = "object",
        Typealias = "typealias",
    }
);

words!(
    /// Where a `text` atom's match counts, by the byte it starts at.
    Within { Code = "code", Comment = "comment", Text = "text", Any = "any" }
);

words!(
    /// How a declaration's type reads its `?` marks: `any` drops them at every depth; the default reads them as
    /// written.
    Nullability { Any = "any" }
);


/// A `[[rule]]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// The rule's number in the file, from 1.
    pub number: usize,
    /// The span of its `[[rule]]` header.
    pub span: Span,
    pub id: Text,
    pub message: Text,
    /// None: every file.
    pub scope: Option<ScopeRef>,
    pub atom: Atom,
    pub when: Vec<Condition>,
    pub unless: Vec<Condition>,
    /// None: the rule forbids its hits.
    pub require: Option<Require>,
    pub examples: Option<Examples>,
}

/// The number of hits a `require` rule asks for: `true` is at least one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Require {
    pub span: Span,
    pub min: u64,
    pub max: Option<u64>,
}

/// One table of `when` or `unless`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Condition {
    pub span: Span,
    pub unit: Spanned<Unit>,
    /// A regex the unit's name holds a match of.
    pub name: Option<Text>,
    /// The atom related to the hit; none for a condition that names its unit alone.
    pub related: Option<Related>,
}

/// A condition's relation and its atom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Related {
    /// The relation; its span is its key's.
    pub relation: Spanned<Relation>,
    pub atom: Atom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Relation {
    Has,
    PrecededBy,
    FollowedBy,
}

impl Relation {
    /// The relation a condition's key states, if it states one.
    pub fn of(key: ConditionKey) -> Option<Relation> {
        match key {
            ConditionKey::Has => Some(Relation::Has),
            ConditionKey::PrecededBy => Some(Relation::PrecededBy),
            ConditionKey::FollowedBy => Some(Relation::FollowedBy),
            ConditionKey::In | ConditionKey::Name => None,
        }
    }

    /// The condition's key of the relation.
    pub fn field(self) -> ConditionKey {
        match self {
            Relation::Has => ConditionKey::Has,
            Relation::PrecededBy => ConditionKey::PrecededBy,
            Relation::FollowedBy => ConditionKey::FollowedBy,
        }
    }

    /// The relation's key in the file.
    pub fn key(self) -> &'static str {
        self.field().key()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Examples {
    pub span: Span,
    pub lang: Text,
    pub bad: Vec<Text>,
    pub ok: Vec<Text>,
}

/// One atom: the span of its key, of its value, and what it matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Atom {
    pub key_span: Span,
    pub span: Span,
    pub kind: AtomKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AtomKind {
    Call(Call),
    /// An index by a text literal whose receiver's type is one of the paths.
    Index(Vec<Text>),
    /// A macro call of one of the names, as written: a trailing `!` (`dbg!`) is the consumer's to drop.
    Macro(Vec<Text>),
    Declaration(Declaration),
    /// A `match` with at least `min_arms` arms of text literals; `true` is one.
    LiteralMatch { min_arms: u64 },
    LiteralTable,
    Text(TextAtom),
    Ref(Ref),
    Import(Vec<Text>),
    /// The hits of each atom; none of them is an `any`.
    Any(Vec<Atom>),
    Package(Vec<Text>),
    PropertyKey { bundle: Option<Text> },
}

impl AtomKind {
    /// The atom's key.
    pub fn field(&self) -> AtomKey {
        match self {
            AtomKind::Call(_) => AtomKey::Call,
            AtomKind::Index(_) => AtomKey::Index,
            AtomKind::Macro(_) => AtomKey::Macro,
            AtomKind::Declaration(_) => AtomKey::Declaration,
            AtomKind::LiteralMatch { .. } => AtomKey::LiteralMatch,
            AtomKind::LiteralTable => AtomKey::LiteralTable,
            AtomKind::Text(_) => AtomKey::Text,
            AtomKind::Ref(_) => AtomKey::Ref,
            AtomKind::Import(_) => AtomKey::Import,
            AtomKind::Package(_) => AtomKey::Package,
            AtomKind::Any(_) => AtomKey::Any,
            AtomKind::PropertyKey { .. } => AtomKey::PropertyKey,
        }
    }

    /// The atom's key in the file.
    pub fn key(&self) -> &'static str {
        self.field().key()
    }
}

impl AtomKind {
    fn texts<'a>(&'a self, out: &mut Vec<&'a Text>) {
        match self {
            AtomKind::Call(c) => {
                out.extend(match &c.target {
                    Target::Paths(t) | Target::Names(t) => t,
                });
                out.extend(&c.not);
                if let Some(a) = &c.arg {
                    out.extend(a.names.iter().chain(&a.text));
                }
            }
            AtomKind::Index(t) | AtomKind::Macro(t) | AtomKind::Import(t) | AtomKind::Package(t) => out.extend(t),
            AtomKind::Declaration(d) => d.texts(out),
            AtomKind::Text(t) => out.push(&t.pattern),
            AtomKind::Ref(r) => {
                out.extend(match &r.target {
                    Target::Paths(t) | Target::Names(t) => t,
                });
                out.extend(&r.not);
            }
            AtomKind::Any(atoms) => atoms.iter().for_each(|a| a.kind.texts(out)),
            AtomKind::PropertyKey { bundle } => out.extend(bundle),
            AtomKind::LiteralMatch { .. } | AtomKind::LiteralTable => {}
        }
    }
}

impl Declaration {
    fn texts<'a>(&'a self, out: &mut Vec<&'a Text>) {
        out.extend(self.name.iter().chain(&self.types).chain(&self.extends).chain(&self.owner).chain(&self.annotations));
        if let Some(n) = &self.not {
            out.extend(n.name.iter().chain(&n.types));
        }
    }
}

/// A `call` atom: by the paths of its declarations (a string or a list is `path`) or by its written name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub target: Target,
    /// Written names whose calls are no hit; beside a `Target::Names` alone.
    pub not: Vec<Text>,
    pub arg: Option<Arg>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Paths(Vec<Text>),
    Names(Vec<Text>),
}

/// `arg = { name | at, literal | text }`: the argument a call passes, by the parameter it binds or by its position past
/// the receiver from 1, exactly one of them (on a typed call the declaration's parameter, on a written name the argument as written); a
/// text literal alone where `literal`, whose content `text` matches where given (`text` implies `literal`, so
/// `literal` is true with it). `arg = { at = 1, literal = true }` is what `key = "literal"` was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arg {
    pub span: Span,
    pub names: Vec<Text>,
    pub at: Option<u64>,
    pub literal: bool,
    pub text: Option<Text>,
}

/// A declaration matcher; an absent key takes any.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Declaration {
    pub span: Span,
    pub kinds: Vec<Spanned<DeclarationKind>>,
    pub name: Option<Text>,
    pub types: Vec<Text>,
    pub nested: bool,
    pub nullability: Option<Spanned<Nullability>>,
    pub extends: Vec<Text>,
    pub owner: Option<Text>,
    pub annotations: Vec<Text>,
    pub not: Option<DeclarationNot>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclarationNot {
    pub span: Span,
    pub name: Option<Text>,
    pub types: Vec<Text>,
}

/// A `text` atom: a regex, and where its match counts (code where absent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextAtom {
    pub pattern: Text,
    pub within: Option<Spanned<Within>>,
}

/// A `ref` atom (a string or a list is `path`): every use of the declarations of the paths in code, or, by `name`, an
/// identifier written in code; `not` leaves out paths beside paths, written names beside names (read as
/// [`Lang::WrittenName`] there).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ref {
    pub target: Target,
    pub not: Vec<Text>,
}
