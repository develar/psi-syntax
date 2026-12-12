//! The reader: the file's TOML (`toml_edit`, with its spans) checked against the table of keys ([`crate::keys`]),
//! then the names it uses (ids, scope references, cycles). It checks the shape alone: no regex is compiled, no path
//! or type pattern parsed, nothing matched.
//!
//! No input sets the depth of a recursion. The walks across scopes (the cycle search, the `code` reads) keep their
//! own stacks; the walks into one value (a scope's inline `any` tables, an atom's tables, a list's values) follow the
//! TOML nesting, which toml_edit bounds at 80 (`const LIMIT: u32 = 80`, `src/parser/mod.rs` of 0.25.21, unless its
//! `unbounded` feature is on; `tests::the_toml_nesting_is_bounded` fails if the bound goes).

use std::fmt;

use toml_edit::{Item, TableLike, Value};

use crate::keys::{atoms, ArgKey, AtomKey, CallKey, ConditionKey, Constraint, Context, DeclarationKey, DeclarationNotKey, ExamplesKey, Field, FileKey, KeyDef, Lang, LiteralMatchKey, PropertyKeyKey, RefKey, RequireKey, RuleKey, ScopeKey, Shape, TextKey, WordSet, CONSTRAINTS, REMOVED};
use crate::model::*;
use crate::model::CodeReads;

/// What the reader made of a file: the scopes and the rules whose own keys read without an error (a name one of them
/// uses may still be undeclared or on a cycle, an error of the list), and the errors.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reading {
    pub file: RulesFile,
    pub errors: Vec<Error>,
}

/// An error of the file: what it is about, the bytes it points at, and what to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub subject: Subject,
    pub span: Span,
    pub message: String,
}

/// What an error is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    File,
    Scope(String),
    /// A rule by its id where it has one, else by its number from 1.
    Rule { id: Option<String>, number: usize },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.subject {
            Subject::File => write!(f, "{}", self.message),
            Subject::Scope(name) => write!(f, "scope `{name}`: {}", self.message),
            Subject::Rule { id: Some(id), .. } => write!(f, "rule `{id}`: {}", self.message),
            Subject::Rule { id: None, number } => write!(f, "rule {number}: {}", self.message),
        }
    }
}

impl std::error::Error for Error {}

/// Reads the rules file `text`.
pub fn read(text: &str) -> Reading {
    read_counting(text).0
}

/// [`read`], and the steps of its name checks (scopes and references visited): the work the tests bound.
pub(crate) fn read_counting(text: &str) -> (Reading, usize) {
    let mut reader = Reader { errors: Vec::new(), subject: Subject::File, steps: 0 };
    let file = reader.file(text);
    (Reading { file, errors: reader.errors }, reader.steps)
}

/// The rules of `text`, or every error of it.
pub fn parse(text: &str) -> Result<RulesFile, Vec<Error>> {
    let reading = read(text);
    if reading.errors.is_empty() { Ok(reading.file) } else { Err(reading.errors) }
}

/// A value of the TOML document at a place, with its span.
#[derive(Clone, Copy)]
enum View<'a> {
    Str(&'a toml_edit::Formatted<String>),
    Bool(bool),
    Int(i64),
    Array(&'a toml_edit::Array),
    ArrayOfTables(&'a toml_edit::ArrayOfTables),
    Table(&'a dyn TableLike),
    Other,
}

#[derive(Clone)]
struct Node<'a> {
    view: View<'a>,
    span: Option<std::ops::Range<usize>>,
}

impl<'a> Node<'a> {
    fn of_item(item: &'a Item) -> Node<'a> {
        match item {
            Item::Value(v) => Node::of_value(v),
            Item::Table(t) => Node { view: View::Table(t), span: t.span() },
            Item::ArrayOfTables(a) => Node { view: View::ArrayOfTables(a), span: a.span() },
            Item::None => Node { view: View::Other, span: None },
        }
    }

    fn of_value(value: &'a Value) -> Node<'a> {
        let view = match value {
            Value::String(s) => View::Str(s),
            Value::Boolean(b) => View::Bool(*b.value()),
            Value::Integer(i) => View::Int(*i.value()),
            Value::Array(a) => View::Array(a),
            Value::InlineTable(t) => View::Table(t),
            Value::Float(_) | Value::Datetime(_) => View::Other,
        };
        Node { view, span: value.span() }
    }

    fn span(&self, fallback: &Span) -> Span {
        self.span.clone().unwrap_or_else(|| fallback.clone())
    }
}

/// A table to read as a context.
#[derive(Clone)]
struct Tbl<'a> {
    table: &'a dyn TableLike,
    span: Span,
}

/// A value checked against its shape.
enum Val<'a> {
    Str(Text),
    /// A string or a list of strings, as a list.
    Strs(Vec<Text>),
    Word(Spanned<&'static str>),
    Words(Vec<Spanned<&'static str>>),
    True,
    Bool(bool),
    Count(u64),
    Table(Tbl<'a>),
    Tables(Vec<Tbl<'a>>),
    List(Vec<Val<'a>>),
    Named(Vec<(Text, Tbl<'a>)>),
}

/// A key of a table, checked.
struct Checked<'a> {
    def: &'static KeyDef,
    key_span: Span,
    span: Span,
    val: Val<'a>,
}

/// The checked keys of a table.
struct Fields<'a> {
    span: Span,
    path: String,
    fields: Vec<Checked<'a>>,
}

impl<'a> Fields<'a> {
    fn get(&self, field: impl Into<Field>) -> Option<&Checked<'a>> {
        let field = field.into();
        self.fields.iter().find(|f| f.def.field == field)
    }

    fn texts(&self, field: impl Into<Field>) -> Vec<Text> {
        self.get(field).map(|f| texts(&f.val)).unwrap_or_default()
    }

    fn text(&self, field: impl Into<Field>) -> Option<Text> {
        self.get(field).map(|f| text(&f.val))
    }

    fn word<T>(&self, field: impl Into<Field>, parse: fn(&str) -> Option<T>) -> Option<Spanned<T>> {
        match &self.get(field)?.val {
            Val::Word(w) => Some(Spanned { value: parse(w.value)?, span: w.span.clone() }),
            _ => unreachable!("a word of the table of keys"),
        }
    }

    fn count(&self, field: impl Into<Field>) -> Option<u64> {
        match self.get(field)?.val {
            Val::Count(n) => Some(n),
            _ => unreachable!("a count of the table of keys"),
        }
    }

    /// A table's value and its path below this table's.
    fn table(&self, field: impl Into<Field>) -> Option<(Tbl<'a>, String)> {
        let field = field.into();
        match &self.get(field)?.val {
            Val::Table(t) => Some((t.clone(), sub(&self.path, field.key()))),
            _ => None,
        }
    }

    /// The path of a key below this table's.
    fn sub(&self, field: impl Into<Field>) -> String {
        sub(&self.path, field.into().key())
    }
}

fn texts(val: &Val) -> Vec<Text> {
    match val {
        Val::Strs(v) => v.clone(),
        Val::Str(t) => vec![t.clone()],
        _ => unreachable!("texts of the table of keys"),
    }
}

fn table<'a>(val: &Val<'a>) -> Tbl<'a> {
    match val {
        Val::Table(t) => t.clone(),
        _ => unreachable!("a table of the table of keys"),
    }
}

fn text(val: &Val) -> Text {
    match val {
        Val::Str(t) => t.clone(),
        _ => unreachable!("a text of the table of keys"),
    }
}

/// The path of a key below a table's path (`when.has`).
fn sub(path: &str, key: &str) -> String {
    if path.is_empty() { key.to_string() } else { format!("{path}.{key}") }
}

/// A list in a sentence: "a, b and c".
fn and(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The shape in a sentence.
fn describe(shape: &Shape) -> String {
    match *shape {
        Shape::Str(lang) => lang.noun().0.to_string(),
        Shape::Strs(lang) => format!("{} or a list of {}", lang.noun().0, lang.noun().1),
        Shape::Word(set) => format!("one of {}", and(&set.words())),
        Shape::Words(set) => format!("one of {}, or a list of them", and(&set.words())),
        Shape::True => "`true`".to_string(),
        Shape::Bool => "true or false".to_string(),
        Shape::Count(min) => format!("a number of {min} or more"),
        Shape::Table(ctx) => format!("a table of {}", holds(ctx)),
        Shape::Tables(ctx) => format!("a table of {}, or a list of them", holds(ctx)),
        Shape::List(item) => format!("a list of {}", plural(item)),
        Shape::Or(alternatives) => alternatives.iter().map(describe).collect::<Vec<_>>().join(" or "),
        Shape::Named(ctx) => format!("a table of named {} tables", ctx.schema_name()),
        Shape::ArrayOfTables(ctx) => format!("an array of tables: write each {} under `[[{}]]`", ctx.schema_name(), ctx.schema_name()),
    }
}

/// The values of the shape in a sentence, plural: "scope names or tables of ...".
fn plural(shape: &Shape) -> String {
    match *shape {
        Shape::Str(lang) => lang.noun().1.to_string(),
        Shape::Table(ctx) => format!("tables of {}", holds(ctx)),
        Shape::Or(alternatives) => alternatives.iter().map(plural).collect::<Vec<_>>().join(" or "),
        _ => describe(shape),
    }
}

/// What a table of the context holds, in a sentence.
fn holds(ctx: Context) -> String {
    let own: Vec<&str> = ctx.keys().filter(|k| k.context == ctx).map(|k| k.key).collect();
    let atoms: Vec<&str> = atoms(ctx).collect();
    match (own.is_empty(), ctx.holds_atoms()) {
        (true, true) => format!("one atom of {}", atoms.join(", ")),
        (false, true) => format!("{} and one atom of {}", own.join(", "), atoms.join(", ")),
        _ => and(&own),
    }
}

/// Does the value's TOML type fit the shape?
fn fits(view: View, shape: &Shape) -> bool {
    match (shape, view) {
        (Shape::Str(_) | Shape::Word(_), View::Str(_)) => true,
        (Shape::Strs(_) | Shape::Words(_), View::Str(_) | View::Array(_)) => true,
        (Shape::True | Shape::Bool, View::Bool(_)) => true,
        (Shape::Count(_), View::Int(_)) => true,
        (Shape::Table(_) | Shape::Named(_), View::Table(_)) => true,
        (Shape::Tables(_), View::Table(_) | View::Array(_) | View::ArrayOfTables(_)) => true,
        (Shape::ArrayOfTables(_), View::Array(_) | View::ArrayOfTables(_)) => true,
        (Shape::List(_), View::Array(_)) => true,
        (Shape::Or(alternatives), view) => alternatives.iter().any(|a| fits(view, a)),
        _ => false,
    }
}

struct Reader {
    errors: Vec<Error>,
    subject: Subject,
    /// The scopes and references the name checks visited, a bound the tests hold.
    steps: usize,
}

impl Reader {
    fn error(&mut self, span: Span, message: String) {
        self.errors.push(Error { subject: self.subject.clone(), span, message });
    }

    fn file(&mut self, source: &str) -> RulesFile {
        let doc = match toml_edit::Document::parse(source) {
            Ok(doc) => doc,
            Err(e) => {
                self.error(e.span().unwrap_or(0..0), format!("the rules file is no TOML: {}", e.message().trim_end()));
                return RulesFile::default();
            }
        };
        let whole = 0..source.len();
        let fields = self.fields(&Tbl { table: doc.as_table(), span: whole }, Context::File, "");
        let mut file = RulesFile::default();
        let mut declared: Vec<Text> = Vec::new();
        let mut ids: Vec<(String, usize)> = Vec::new();
        for &key in FileKey::ALL {
            match key {
                FileKey::Scope => self.scopes(&fields, &mut file, &mut declared),
                FileKey::Rule => self.rules(&fields, &mut file, &mut ids),
            }
        }
        self.names(&file, &declared);
        file
    }

    fn scopes(&mut self, fields: &Fields, file: &mut RulesFile, declared: &mut Vec<Text>) {
        if let Some(Val::Named(scopes)) = fields.get(FileKey::Scope).map(|f| &f.val) {
            for (name, tbl) in scopes {
                declared.push(name.clone());
                self.subject = Subject::Scope(name.text.clone());
                let before = self.errors.len();
                let scope = self.scope(tbl, "");
                if self.errors.len() == before {
                    file.scopes.push(NamedScope { name: name.clone(), scope });
                }
            }
        }
    }

    fn rules(&mut self, fields: &Fields, file: &mut RulesFile, ids: &mut Vec<(String, usize)>) {
        if let Some(Val::Tables(rules)) = fields.get(FileKey::Rule).map(|f| &f.val) {
            for (n, tbl) in rules.iter().enumerate() {
                let id = tbl.table.get(RuleKey::Id.key()).and_then(Item::as_str).map(str::to_string);
                self.subject = Subject::Rule { id: id.clone(), number: n + 1 };
                let before = self.errors.len();
                let rule = self.rule(tbl, n + 1);
                if let Some(id) = &id {
                    if let Some((_, first)) = ids.iter().find(|(i, _)| i == id) {
                        let span = tbl.table.get(RuleKey::Id.key()).and_then(Item::span).unwrap_or(tbl.span.clone());
                        self.error(span, format!("the id is used twice: rule {first} has it too"));
                    } else {
                        ids.push((id.clone(), n + 1));
                    }
                }
                if let Some(rule) = rule.filter(|_| self.errors.len() == before) {
                    file.rules.push(rule);
                }
            }
        }
    }

    /// The references to scopes resolve and form no cycle, and the bases of a scope agree on the code they read. The
    /// work is linear in the scopes and their references: names resolve through one map, the cycle check is one
    /// depth-first search over all scopes, the `code` reads are memoized. `steps` counts it for the tests.
    fn names(&mut self, file: &RulesFile, declared: &[Text]) {
        let known: std::collections::HashSet<&str> = declared.iter().map(|d| d.text.as_str()).collect();
        let table = FileKey::Scope.key();
        let undeclared = |name: &str| format!("no scope `{name}` is declared: declare `[{table}.{name}]`");
        for scope in &file.scopes {
            self.subject = Subject::Scope(scope.name.text.clone());
            for name in scope.scope.names() {
                self.steps += 1;
                if !known.contains(name.text.as_str()) {
                    self.error(name.span.clone(), undeclared(&name.text));
                }
            }
        }
        for rule in &file.rules {
            self.subject = Subject::Rule { id: Some(rule.id.text.clone()), number: rule.number };
            let names: Vec<&Text> = match &rule.scope {
                Some(ScopeRef::Name(name)) => {
                    if !known.contains(name.text.as_str()) {
                        let (scope, paths) = (RuleKey::Scope.key(), ScopeKey::Paths.key());
                        self.error(name.span.clone(), format!("{}, or write a path as `{scope} = {{ {paths} = [\"{}\"] }}`", undeclared(&name.text), name.text));
                    }
                    continue;
                }
                Some(ScopeRef::Inline(scope)) => scope.names(),
                None => continue,
            };
            for name in names {
                self.steps += 1;
                if !known.contains(name.text.as_str()) {
                    self.error(name.span.clone(), undeclared(&name.text));
                }
            }
        }
        self.cycles(file);
        // `code`: a scope that writes none and has no `any` reads what its bases read, which must agree; the error stands
        // at the scope whose own bases disagree.
        let mut reads = CodeReads::new(file);
        let code = ScopeKey::Code.key();
        let mut disagree = |reader: &mut Reader, subject: Subject, scope: &Scope, at: Span| {
            for s in scope.with_inline() {
                if let Err(d) = reads.of(s) {
                    reader.subject = subject.clone();
                    let at = if std::ptr::eq(s, scope) { at.clone() } else { s.span.clone() };
                    reader.error(at, format!("its bases read different code (`{}` reads {}, `{}` reads {}): write `{code}`", d.first.0, d.first.1.words(), d.second.0, d.second.1.words()));
                }
            }
        };
        for scope in &file.scopes {
            disagree(self, Subject::Scope(scope.name.text.clone()), &scope.scope, scope.name.span.clone());
        }
        for rule in &file.rules {
            if let Some(ScopeRef::Inline(scope)) = &rule.scope {
                disagree(self, Subject::Rule { id: Some(rule.id.text.clone()), number: rule.number }, scope, scope.span.clone());
            }
        }
        self.steps += reads.steps;
    }

    /// A cycle: a scope that reaches itself through `base`, `any` or `not`. One depth-first search over all scopes, each
    /// scope and each reference visited once; a reference back to a scope on the search's path closes a cycle, reported
    /// at that scope with each step's key.
    fn cycles(&mut self, file: &RulesFile) {
        #[derive(Clone, Copy, PartialEq)]
        enum Colour {
            White,
            Grey,
            Black,
        }
        let index: std::collections::HashMap<&str, usize> = file.scopes.iter().enumerate().map(|(i, s)| (s.name.text.as_str(), i)).collect();
        let edges: Vec<Vec<(ScopeKey, usize)>> = file
            .scopes
            .iter()
            .map(|s| s.scope.references().into_iter().filter_map(|(k, n)| index.get(n.text.as_str()).map(|&i| (k, i))).collect())
            .collect();
        let mut colour = vec![Colour::White; file.scopes.len()];
        for root in 0..file.scopes.len() {
            if colour[root] != Colour::White {
                continue;
            }
            // The search's path: a scope, the next of its references to follow, and the key it was reached by.
            let mut path: Vec<(usize, usize, Option<ScopeKey>)> = vec![(root, 0, None)];
            colour[root] = Colour::Grey;
            while let Some(top) = path.last_mut() {
                let (node, next) = (top.0, top.1);
                if next == edges[node].len() {
                    colour[node] = Colour::Black;
                    path.pop();
                    continue;
                }
                top.1 += 1;
                self.steps += 1;
                let (key, to) = edges[node][next];
                match colour[to] {
                    Colour::White => {
                        colour[to] = Colour::Grey;
                        path.push((to, 0, Some(key)));
                    }
                    Colour::Grey => {
                        let start = path.iter().position(|p| p.0 == to).expect("a grey scope is on the path");
                        let mut steps: Vec<String> = path[start + 1..].iter().map(|p| format!("{} (`{}`)", file.scopes[p.0].name.text, p.2.map_or("", ScopeKey::key))).collect();
                        steps.push(format!("{} (`{}`)", file.scopes[to].name.text, key.key()));
                        let scope = &file.scopes[to];
                        self.subject = Subject::Scope(scope.name.text.clone());
                        self.error(scope.name.span.clone(), format!("the scope builds on itself: {} → {}", scope.name.text, steps.join(" → ")));
                    }
                    Colour::Black => {}
                }
            }
        }
    }

    /// The keys of a table checked against the context: unknown and removed keys, shapes, constraints. A key in
    /// error is left out of the answer.
    fn fields<'a>(&mut self, tbl: &Tbl<'a>, ctx: Context, path: &str) -> Fields<'a> {
        let mut fields = Vec::new();
        let mut present: Vec<&str> = Vec::new();
        let mut unknown = false;
        for (key, item) in tbl.table.iter() {
            present.push(key);
            let key_span = tbl.table.key(key).and_then(toml_edit::Key::span).unwrap_or(tbl.span.clone());
            if let Some((_, _, says)) = REMOVED.iter().find(|(c, k, _)| *c == ctx && *k == key) {
                self.error(key_span, says.to_string());
                continue;
            }
            let Some(def) = ctx.key(key) else {
                let message = match (ctx, path.is_empty()) {
                    (Context::File, _) => format!("unknown key `{key}`: the rules file holds `[{}.<name>]` and `[[{}]]` tables", FileKey::Scope.key(), FileKey::Rule.key()),
                    (Context::Rule, true) => format!("unknown key `{key}`; a rule holds {}", holds(ctx)),
                    (Context::Scope, true) => format!("unknown key `{key}`; a scope holds {}", holds(ctx)),
                    _ => format!("unknown key `{key}` of `{path}`; it holds {}", holds(ctx)),
                };
                self.error(key_span, message);
                unknown = true;
                continue;
            };
            let node = Node::of_item(item);
            let span = node.span(&key_span);
            let place = sub(path, key);
            match self.check(node, &def.shape, &def.shape, &place, def.hint, &span) {
                Ok(val) => fields.push(Checked { def, key_span, span, val }),
                Err(message) => self.error(span, message),
            }
        }
        let place = if path.is_empty() { String::new() } else { format!("`{path}` ") };
        // An unknown key may be a misspelt one: the constraints are judged once every key is known.
        for (c, constraint) in CONSTRAINTS {
            if *c != ctx || unknown {
                continue;
            }
            let has_key = |k: &str| present.contains(&k);
            let has = |f: Field| has_key(f.key());
            let names = |fields: &[Field]| fields.iter().map(|f| f.key()).collect::<Vec<_>>().join(", ");
            match *constraint {
                Constraint::Required(field, hint) if !has(field) => {
                    let key = field.key();
                    let hint = if hint.is_empty() { String::new() } else { format!(": {hint}") };
                    let message = if path.is_empty() { format!("no `{key}`{hint}") } else { format!("{place}needs `{key}`{hint}") };
                    self.error(tbl.span.clone(), message);
                }
                Constraint::OneAtom => {
                    let found: Vec<&str> = atoms(ctx).filter(|a| has_key(a)).collect();
                    if found.len() != 1 {
                        let holder = if path.is_empty() { "a rule ".to_string() } else { place.clone() };
                        let list: Vec<&str> = atoms(ctx).collect();
                        let this = if found.is_empty() { "none".to_string() } else { found.join(", ") };
                        self.error(tbl.span.clone(), format!("{holder}holds exactly one atom of {}; this one holds {this}", list.join(", ")));
                    }
                }
                Constraint::ExactlyOne(fields) => {
                    let found: Vec<&str> = fields.iter().filter(|f| has(**f)).map(|f| f.key()).collect();
                    if found.len() != 1 {
                        let this = if found.is_empty() { "none".to_string() } else { found.join(", ") };
                        self.error(tbl.span.clone(), format!("{place}holds exactly one of {}; this one holds {this}", names(fields)));
                    }
                }
                Constraint::AtLeastOne(fields, hint) if !fields.iter().any(|f| has(*f)) => {
                    let hint = if hint.is_empty() { String::new() } else { format!("; {hint}") };
                    self.error(tbl.span.clone(), format!("{place}needs one of {}{hint}", names(fields)));
                }
                Constraint::ExcludedByWord(field, word_key, word, hint) if has(field) && tbl.table.get(word_key.key()).and_then(Item::as_str) == Some(word()) => {
                    self.error(tbl.span.clone(), format!("{place}holds `{}` with `{} = \"{}\"`: {hint}", field.key(), word_key.key(), word()));
                }
                Constraint::Excludes(field, others, hint) if has(field) => {
                    if let Some(other) = others.iter().find(|o| has(**o)) {
                        self.error(tbl.span.clone(), format!("{place}holds `{}` and `{}`: {hint}", field.key(), other.key()));
                    }
                }
                _ => {}
            }
        }
        // A key whose texts take a sibling's language where the table holds that sibling (`KeyDef::lang_beside`).
        let present_fields: Vec<Field> = fields.iter().map(|f| f.def.field).collect();
        for f in &mut fields {
            if let Some((_, lang)) = f.def.lang_beside.filter(|(s, _)| present_fields.contains(s)) {
                match &mut f.val {
                    Val::Str(t) => t.lang = lang,
                    Val::Strs(ts) => ts.iter_mut().for_each(|t| t.lang = lang),
                    _ => unreachable!("a key of texts carries a language"),
                }
            }
        }
        Fields { span: tbl.span.clone(), path: path.to_string(), fields }
    }

    /// The value checked against its shape, a part of the key's shape `top`; the error says what the key's value is
    /// to be.
    fn check<'a>(&mut self, node: Node<'a>, shape: &Shape, top: &Shape, place: &str, hint: Option<&str>, at: &Span) -> Result<Val<'a>, String> {
        let span = node.span(at);
        let wrong = || {
            let hint = hint.map(|h| format!("; {h}")).unwrap_or_default();
            format!("`{place}` is {}{hint}", describe(top))
        };
        let string = |s: &toml_edit::Formatted<String>, lang: Lang| -> Result<Text, String> {
            let text = s.value().clone();
            if lang.allows(&text) {
                return Ok(Text { text, span: s.span().unwrap_or(span.clone()), lang });
            }
            let rule = lang.charset().expect("a language the reader checks").words;
            if lang == Lang::Id {
                return Err(hint.unwrap_or(rule).to_string());
            }
            let noun = lang.noun().0.split_once(' ').map_or(lang.noun().0, |n| n.1);
            let hint = hint.map(|h| format!("; {h}")).unwrap_or_default();
            Err(format!("`{place}`: `{text}` is no {noun}, which is {rule}{hint}"))
        };
        let list = |a: &'a toml_edit::Array| -> Result<Vec<Node<'a>>, String> {
            if a.is_empty() {
                return Err(format!("`{place}` is an empty list: write one or more"));
            }
            Ok(a.iter().map(Node::of_value).collect())
        };
        let word = |s: &toml_edit::Formatted<String>, set: WordSet| -> Result<Spanned<&'static str>, String> {
            let words = set.words();
            match words.iter().find(|w| **w == s.value()) {
                Some(w) => Ok(Spanned { value: *w, span: s.span().unwrap_or(span.clone()) }),
                None => Err(format!("`{place}` is one of {}", and(&words))),
            }
        };
        let tables = |nodes: Vec<Node<'a>>| -> Result<Vec<Tbl<'a>>, String> {
            nodes.into_iter().map(|n| match n.view {
                View::Table(t) => Ok(Tbl { table: t, span: n.span(&span) }),
                _ => Err(wrong()),
            }).collect()
        };
        Ok(match (*shape, node.view) {
            (Shape::Str(lang), View::Str(s)) => Val::Str(string(s, lang)?),
            (Shape::Strs(lang), View::Str(s)) => Val::Strs(vec![string(s, lang)?]),
            (Shape::Strs(lang), View::Array(a)) => Val::Strs(list(a)?.into_iter().map(|n| match n.view {
                View::Str(s) => string(s, lang),
                _ => Err(wrong()),
            }).collect::<Result<_, _>>()?),
            (Shape::Word(set), View::Str(s)) => Val::Word(word(s, set)?),
            (Shape::Words(set), View::Str(s)) => Val::Words(vec![word(s, set)?]),
            (Shape::Words(set), View::Array(a)) => Val::Words(list(a)?.into_iter().map(|n| match n.view {
                View::Str(s) => word(s, set),
                _ => Err(wrong()),
            }).collect::<Result<_, _>>()?),
            (Shape::True, View::Bool(true)) => Val::True,
            (Shape::Bool, View::Bool(b)) => Val::Bool(b),
            (Shape::Count(min), View::Int(n)) if n >= 0 && n as u64 >= min => Val::Count(n as u64),
            (Shape::Table(_), View::Table(t)) => Val::Table(Tbl { table: t, span }),
            (Shape::Tables(_), View::Table(t)) => Val::Tables(vec![Tbl { table: t, span }]),
            (Shape::Tables(_) | Shape::ArrayOfTables(_), View::Array(a)) => Val::Tables(tables(list(a)?)?),
            (Shape::Tables(_) | Shape::ArrayOfTables(_), View::ArrayOfTables(a)) => {
                Val::Tables(a.iter().map(|t| Tbl { table: t, span: t.span().unwrap_or(span.clone()) }).collect())
            }
            (Shape::List(item), View::Array(a)) => {
                let mut out = Vec::new();
                for n in list(a)? {
                    if !fits(n.view, item) {
                        return Err(wrong());
                    }
                    out.push(self.check(n, item, top, place, hint, &span)?);
                }
                Val::List(out)
            }
            (Shape::Or(alternatives), view) => match alternatives.iter().find(|a| fits(view, a)) {
                Some(a) => self.check(node, a, top, place, hint, at)?,
                None => return Err(wrong()),
            },
            (Shape::Named(_), View::Table(t)) => {
                let mut out = Vec::new();
                for (name, item) in t.iter() {
                    let name_span = t.key(name).and_then(toml_edit::Key::span).unwrap_or(span.clone());
                    let text = Text { text: name.to_string(), span: name_span.clone(), lang: Lang::ScopeName };
                    if !Lang::ScopeName.allows(name) {
                        self.error(name_span, format!("`{place}.{name}`: a scope's name is {}", Lang::ScopeName.charset().unwrap().words));
                        continue;
                    }
                    let n = Node::of_item(item);
                    match n.view {
                        View::Table(table) => out.push((text, Tbl { table, span: n.span(&name_span) })),
                        _ => self.error(n.span(&name_span), format!("`{place}.{name}` is a table: write it under `[{place}.{name}]`")),
                    }
                }
                Val::Named(out)
            }
            _ => return Err(wrong()),
        })
    }

    // Each builder walks every key of its context in a `match` without a rest arm: a key the table holds and no
    // builder reads does not compile.

    fn scope(&mut self, tbl: &Tbl, path: &str) -> Scope {
        let f = self.fields(tbl, Context::Scope, path);
        let mut scope = Scope { span: f.span.clone(), ..Scope::default() };
        for &key in ScopeKey::ALL {
            match key {
                ScopeKey::Paths => scope.paths = f.texts(key),
                ScopeKey::Base => scope.base = f.texts(key),
                ScopeKey::Lang => scope.lang = f.texts(key),
                ScopeKey::Code => scope.code = f.word(key, Code::parse),
                ScopeKey::Module => scope.module = f.text(key),
                ScopeKey::Imports => scope.imports = f.text(key),
                ScopeKey::Declares => scope.declares = f.table(key).map(|(t, p)| self.declaration(&t, &p)),
                ScopeKey::Has => scope.has = f.table(key).and_then(|(t, p)| self.atom_table(&t, Context::AtomTable, &p)).map(Box::new),
                ScopeKey::Any => {
                    if let Some(Val::List(items)) = f.get(key).map(|x| &x.val) {
                        let p = f.sub(key);
                        for item in items {
                            match item {
                                Val::Str(name) => scope.any.push(ScopeRef::Name(name.clone())),
                                Val::Table(t) => scope.any.push(ScopeRef::Inline(Box::new(self.scope(t, &p)))),
                                _ => unreachable!("a scope reference of the table of keys"),
                            }
                        }
                    }
                }
                ScopeKey::Not => scope.not = f.texts(key),
            }
        }
        scope
    }

    fn rule(&mut self, tbl: &Tbl, number: usize) -> Option<Rule> {
        let f = self.fields(tbl, Context::Rule, "");
        let (mut id, mut message, mut scope, mut require, mut examples) = (None, None, None, None, None);
        let (mut when, mut unless) = (Vec::new(), Vec::new());
        for &key in RuleKey::ALL {
            match key {
                RuleKey::Id => id = f.text(key),
                RuleKey::Message => message = f.text(key),
                RuleKey::Scope => {
                    scope = match f.get(key).map(|x| &x.val) {
                        Some(Val::Str(name)) => Some(ScopeRef::Name(name.clone())),
                        Some(Val::Table(t)) => Some(ScopeRef::Inline(Box::new(self.scope(t, &f.sub(key))))),
                        _ => None,
                    }
                }
                RuleKey::When | RuleKey::Unless => {
                    let out = if key == RuleKey::When { &mut when } else { &mut unless };
                    if let Some(Val::Tables(tables)) = f.get(key).map(|x| &x.val) {
                        for t in tables {
                            out.extend(self.condition(t, &f.sub(key)));
                        }
                    }
                }
                RuleKey::Require => {
                    require = match f.get(key) {
                        None => None,
                        Some(Checked { val: Val::True, span, .. }) => Some(Require { span: span.clone(), min: 1, max: None }),
                        Some(Checked { val: Val::Table(t), span, .. }) => self.require(t, &f.sub(key), span),
                        Some(_) => unreachable!("a require of the table of keys"),
                    }
                }
                RuleKey::Examples => examples = f.table(key).and_then(|(t, p)| self.examples(&t, &p)),
            }
        }
        let atom = self.atom(&f);
        Some(Rule { number, span: tbl.span.clone(), id: id?, message: message?, scope, atom: atom?, when, unless, require, examples })
    }

    fn require(&mut self, tbl: &Tbl, path: &str, span: &Span) -> Option<Require> {
        let r = self.fields(tbl, Context::Require, path);
        let (mut exactly, mut min, mut max) = (None, None, None);
        for &key in RequireKey::ALL {
            match key {
                RequireKey::Exactly => exactly = r.count(key),
                RequireKey::Min => min = r.count(key),
                RequireKey::Max => max = r.count(key),
            }
        }
        let (min, max) = match exactly {
            Some(n) => (n, Some(n)),
            None => (min.unwrap_or(0), max),
        };
        if max.is_some_and(|max| max < min) {
            let (k, lo, hi) = (RuleKey::Require.key(), RequireKey::Min.key(), RequireKey::Max.key());
            self.error(span.clone(), format!("`{k}` asks for more hits than it allows: `{lo}` is above `{hi}`"));
        }
        Some(Require { span: span.clone(), min, max })
    }

    fn examples(&mut self, tbl: &Tbl, path: &str) -> Option<Examples> {
        let e = self.fields(tbl, Context::Examples, path);
        let (mut lang, mut bad, mut ok) = (None, Vec::new(), Vec::new());
        for &key in ExamplesKey::ALL {
            match key {
                ExamplesKey::Lang => lang = e.text(key),
                ExamplesKey::Bad => bad = e.texts(key),
                ExamplesKey::Ok => ok = e.texts(key),
            }
        }
        Some(Examples { span: e.span.clone(), lang: lang?, bad, ok })
    }

    fn condition(&mut self, tbl: &Tbl, path: &str) -> Option<Condition> {
        let f = self.fields(tbl, Context::Condition, path);
        let (mut unit, mut name, mut related) = (None, None, None);
        for &key in ConditionKey::ALL {
            match key {
                ConditionKey::In => unit = f.word(key, Unit::parse),
                ConditionKey::Name => name = f.text(key),
                ConditionKey::Has | ConditionKey::PrecededBy | ConditionKey::FollowedBy => {
                    let relation = Relation::of(key).expect("a relation key");
                    if let (Some(field), Some((t, p))) = (f.get(key), f.table(key)) {
                        related = Some(self.atom_table(&t, Context::AtomTable, &p).map(|atom| Related { relation: Spanned { value: relation, span: field.key_span.clone() }, atom }));
                    }
                }
            }
        }
        let related = match related {
            Some(r) => Some(r?),
            None if name.is_some() => None,
            None => return None,
        };
        Some(Condition { span: f.span.clone(), unit: unit?, name, related })
    }

    fn atom_table(&mut self, tbl: &Tbl, ctx: Context, path: &str) -> Option<Atom> {
        let f = self.fields(tbl, ctx, path);
        self.atom(&f)
    }

    /// The one atom of a table; none where it holds none or more (the constraint said so).
    fn atom(&mut self, f: &Fields) -> Option<Atom> {
        let mut found = f.fields.iter().filter_map(|x| match x.def.field {
            Field::Atom(key) => Some((key, x)),
            _ => None,
        });
        let (key, field) = found.next()?;
        if found.next().is_some() {
            return None;
        }
        let path = f.sub(key);
        let val = &field.val;
        let kind = match key {
            AtomKey::Call => match val {
                Val::Table(t) => AtomKind::Call(self.call(t, &path)?),
                val => AtomKind::Call(Call { target: Target::Paths(texts(val)), not: Vec::new(), arg: None }),
            },
            AtomKey::Index => AtomKind::Index(texts(val)),
            AtomKey::Macro => AtomKind::Macro(texts(val)),
            AtomKey::Declaration => AtomKind::Declaration(self.declaration(&table(val), &path)),
            AtomKey::LiteralMatch => match val {
                Val::Table(t) => {
                    let m = self.fields(t, Context::LiteralMatch, &path);
                    let mut min_arms = None;
                    for &key in LiteralMatchKey::ALL {
                        match key {
                            LiteralMatchKey::MinArms => min_arms = m.count(key),
                        }
                    }
                    AtomKind::LiteralMatch { min_arms: min_arms? }
                }
                _ => AtomKind::LiteralMatch { min_arms: 1 },
            },
            AtomKey::LiteralTable => AtomKind::LiteralTable,
            AtomKey::Text => match val {
                Val::Table(t) => {
                    let x = self.fields(t, Context::Text, &path);
                    let (mut pattern, mut within) = (None, None);
                    for &key in TextKey::ALL {
                        match key {
                            TextKey::Pattern => pattern = x.text(key),
                            TextKey::In => within = x.word(key, Within::parse),
                        }
                    }
                    AtomKind::Text(TextAtom { pattern: pattern?, within })
                }
                val => AtomKind::Text(TextAtom { pattern: text(val), within: None }),
            },
            AtomKey::Ref => match val {
                Val::Table(t) => {
                    let r = self.fields(t, Context::Ref, &path);
                    let (mut target, mut not) = (None, Vec::new());
                    for &key in RefKey::ALL {
                        match key {
                            RefKey::Path => target = target.or(r.get(key).map(|p| Target::Paths(texts(&p.val)))),
                            RefKey::Name => target = target.or(r.get(key).map(|n| Target::Names(texts(&n.val)))),
                            RefKey::Not => not = r.texts(key),
                        }
                    }
                    AtomKind::Ref(Ref { target: target?, not })
                }
                val => AtomKind::Ref(Ref { target: Target::Paths(texts(val)), not: Vec::new() }),
            },
            AtomKey::Import => AtomKind::Import(texts(val)),
            AtomKey::Package => AtomKind::Package(texts(val)),
            AtomKey::Any => {
                let Val::List(items) = val else { unreachable!("a list of the table of keys") };
                let mut atoms = Vec::new();
                for item in items {
                    atoms.push(self.atom_table(&table(item), Context::AnyMember, &path));
                }
                AtomKind::Any(atoms.into_iter().collect::<Option<_>>()?)
            }
            AtomKey::PropertyKey => match val {
                Val::Table(t) => {
                    let b = self.fields(t, Context::PropertyKey, &path);
                    let mut bundle = None;
                    for &key in PropertyKeyKey::ALL {
                        match key {
                            PropertyKeyKey::Bundle => bundle = b.text(key),
                        }
                    }
                    AtomKind::PropertyKey { bundle }
                }
                _ => AtomKind::PropertyKey { bundle: None },
            },
        };
        Some(Atom { key_span: field.key_span.clone(), span: field.span.clone(), kind })
    }

    fn call(&mut self, tbl: &Tbl, path: &str) -> Option<Call> {
        let c = self.fields(tbl, Context::Call, path);
        let (mut target, mut not, mut arg) = (None, Vec::new(), None);
        for &key in CallKey::ALL {
            match key {
                CallKey::Path => target = target.or(c.get(key).map(|p| Target::Paths(texts(&p.val)))),
                CallKey::Name => target = target.or(c.get(key).map(|n| Target::Names(texts(&n.val)))),
                CallKey::Not => not = c.texts(key),
                CallKey::Arg => arg = c.table(key).map(|(t, p)| self.arg(&t, &p)),
            }
        }
        Some(Call { target: target?, not, arg })
    }

    fn arg(&mut self, tbl: &Tbl, path: &str) -> Arg {
        let a = self.fields(tbl, Context::CallArg, path);
        let mut arg = Arg { span: a.span.clone(), names: Vec::new(), at: None, literal: false, text: None };
        for &key in ArgKey::ALL {
            match key {
                ArgKey::Name => arg.names = a.texts(key),
                ArgKey::At => arg.at = a.count(key),
                ArgKey::Literal => arg.literal |= a.get(key).is_some(),
                ArgKey::Text => {
                    arg.text = a.text(key);
                    arg.literal |= arg.text.is_some();
                }
            }
        }
        arg
    }

    fn declaration(&mut self, tbl: &Tbl, path: &str) -> Declaration {
        let f = self.fields(tbl, Context::Declaration, path);
        let mut d = Declaration { span: f.span.clone(), ..Declaration::default() };
        for &key in DeclarationKey::ALL {
            match key {
                DeclarationKey::Kind => {
                    if let Some(Val::Words(words)) = f.get(key).map(|x| &x.val) {
                        d.kinds = words.iter().filter_map(|w| Some(Spanned { value: DeclarationKind::parse(w.value)?, span: w.span.clone() })).collect();
                    }
                }
                DeclarationKey::Name => d.name = f.text(key),
                DeclarationKey::Type => d.types = f.texts(key),
                DeclarationKey::Nested => d.nested = matches!(f.get(key).map(|x| &x.val), Some(Val::Bool(true))),
                DeclarationKey::Nullability => d.nullability = f.word(key, Nullability::parse),
                DeclarationKey::Extends => d.extends = f.texts(key),
                DeclarationKey::Owner => d.owner = f.text(key),
                DeclarationKey::Annotation => d.annotations = f.texts(key),
                DeclarationKey::Not => {
                    d.not = f.table(key).map(|(t, p)| {
                        let n = self.fields(&t, Context::DeclarationNot, &p);
                        let mut not = DeclarationNot { span: n.span.clone(), name: None, types: Vec::new() };
                        for &key in DeclarationNotKey::ALL {
                            match key {
                                DeclarationNotKey::Name => not.name = n.text(key),
                                DeclarationNotKey::Type => not.types = n.texts(key),
                            }
                        }
                        not
                    })
                }
            }
        }
        d
    }
}
