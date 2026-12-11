//! A `macro_rules!` expanded as rust-analyzer expands it: its matcher and transcriber (`ra_ap_mbe`) over token trees
//! whose every token carries the place it came from (`ra_ap_span::Span`), the expansion parsed back into a tree of
//! items (`ra_ap_syntax_bridge::token_tree_to_syntax_node`). Where a token of an expansion was written is its span:
//! a token of the call's input (`ARGUMENT` of `flags! { ARGUMENT }`) is at its byte in the file, a token of the
//! macro's template (`const` of `$vis const $name: u32`) at its byte in the definition (`Written`). Which macro a call
//! names, how deep expansions nest and what a consumer reads of the items are the consumer's (accio's
//! `extract::rust::macros`).

use ra_ap_mbe::DeclarativeMacro;
use ra_ap_span::{EditionedFileId, FileId, ROOT_ERASED_FILE_AST_ID, Span, SpanAnchor, SpanMap, SyntaxContext};
use ra_ap_syntax::{AstNode, SyntaxNode, TextRange, TextSize, ast};
use ra_ap_syntax_bridge::{DocCommentDesugarMode, SpanMapper, TopEntryPoint};

use crate::EDITION;

/// Where a token of an expansion was written: in the input of a macro call or in a macro's template, at the bytes
/// `range` of the file. A token a transcriber makes of none (the `,` it repeats between items) is at the call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Written {
    pub range: TextRange,
    pub from: From,
}

/// What a token of an expansion was written in (`Written`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum From {
    /// The input of a call in the file (`ARGUMENT` of `flags! { ARGUMENT }`), passed on through any calls an expansion
    /// makes.
    Input,
    /// A macro's template (`const` of `$vis const $name: u32`): the definition's text, not the call's.
    Template,
    /// A macro's template read from text that is not the file's (another file's definition): its range is a byte of
    /// that text, none of the file's.
    Foreign,
}

impl From {
    fn file(self) -> FileId {
        FileId::from_raw(match self {
            From::Input => 0,
            From::Template => 1,
            From::Foreign => 2,
        })
    }
}

/// Where the tokens of a token tree were written: the file's own tree, every token at its byte (`From` names which
/// role its text has), or an expansion, every token where its span says.
#[derive(Clone, Copy)]
pub enum Origin<'e> {
    File(From),
    Expanded(&'e Expansion),
}

/// The span of each token of a tree of the file: its own range, in the role `From` gives it.
struct FileSpans(From);

impl SpanMapper for FileSpans {
    fn span_for(&self, range: TextRange) -> Span {
        file_span(self.0, range)
    }
}

fn file_span(from: From, range: TextRange) -> Span {
    Span {
        range,
        anchor: SpanAnchor { file_id: EditionedFileId::new(from.file(), EDITION), ast_id: ROOT_ERASED_FILE_AST_ID },
        ctx: SyntaxContext::root(EDITION),
    }
}

fn token_tree(tt: &ast::TokenTree, origin: Origin<'_>, call_site: Span) -> ra_ap_tt::TopSubtree {
    match origin {
        Origin::File(from) => {
            ra_ap_syntax_bridge::syntax_node_to_token_tree(tt.syntax(), FileSpans(from), call_site, DocCommentDesugarMode::Mbe)
        }
        Origin::Expanded(e) => {
            ra_ap_syntax_bridge::syntax_node_to_token_tree(tt.syntax(), &e.spans, call_site, DocCommentDesugarMode::Mbe)
        }
    }
}

/// A `macro_rules!` read from its definition: its rules, which rustc's own reading accepts or refuses alike.
pub struct Rules(DeclarativeMacro);

impl Rules {
    /// The rules of `def`, whose tokens were written where `origin` says; None for a definition without a body or
    /// one whose rules do not read (rustc refuses it as well).
    pub fn parse(def: &ast::MacroRules, origin: Origin<'_>) -> Option<Rules> {
        let tt = def.token_tree()?;
        let at = file_span(From::Template, def.syntax().text_range());
        let rules = DeclarativeMacro::parse_macro_rules(&token_tree(&tt, origin, at), |_| EDITION);
        (rules.err().is_none() && rules.num_rules() > 0).then_some(Rules(rules))
    }
}

/// The items an item macro's call writes: the tree of its expansion and where each of its tokens was written.
pub struct Expansion {
    root: SyntaxNode,
    spans: SpanMap,
    tokens: usize,
}

/// Why a call has no expansion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// No rule matches the input, or the expansion is no list of items: rustc refuses the call.
    NoMatch,
    /// The expansion has more tokens than the budget left.
    TooLarge,
    /// The expansion nests deeper than `EXPANSION_LEVELS`.
    TooDeep,
}

/// The expansion of a call `call` of `rules`, its input written where `origin` says; at most `budget` tokens.
pub fn expand(rules: &Rules, call: &ast::MacroCall, origin: Origin<'_>, budget: usize) -> Result<Expansion, Refused> {
    expand_as(rules, call, origin, budget, TopEntryPoint::MacroItems)
}

/// `expand` of a call in a statement's or an expression's position (`all_the!(h);` in a body), its expansion parsed as
/// statements: what a call there writes.
pub fn expand_statements(rules: &Rules, call: &ast::MacroCall, origin: Origin<'_>, budget: usize) -> Result<Expansion, Refused> {
    expand_as(rules, call, origin, budget, TopEntryPoint::MacroStmts)
}

/// `expand`, but none, the expansion not parsed, where no token at its top level (outside every bracket of it)
/// satisfies `top` (its text and the text of the token before it at the top level): a consumer that reads only what
/// such a token begins (an item macro's `mod`) skips the parse of an expansion that holds none.
pub fn expand_if(rules: &Rules, call: &ast::MacroCall, origin: Origin<'_>, budget: usize, top: impl Fn(Option<&str>, &str) -> bool) -> Result<Option<Expansion>, Refused> {
    let (out, tokens) = transcribed(rules, call, origin, budget)?;
    let mut before: Option<String> = None;
    let mut holds = false;
    for (_, at_top, t) in levelled(&out) {
        let ra_ap_tt::TokenTree::Leaf(leaf) = t else { continue };
        if !at_top {
            continue;
        }
        let text = match leaf {
            ra_ap_tt::Leaf::Ident(i) => i.sym.as_str().to_string(),
            ra_ap_tt::Leaf::Punct(p) => p.char.to_string(),
            ra_ap_tt::Leaf::Literal(_) => String::new(),
        };
        if top(before.as_deref(), &text) {
            holds = true;
            break;
        }
        before = Some(text);
    }
    if !holds {
        return Ok(None);
    }
    parsed_expansion(out, tokens, TopEntryPoint::MacroItems).map(Some)
}

/// The expansion of a call `call` of `rules` as a token tree, with its tokens; refused past `budget` tokens.
fn transcribed(rules: &Rules, call: &ast::MacroCall, origin: Origin<'_>, budget: usize) -> Result<(ra_ap_tt::TopSubtree, usize), Refused> {
    let (input, call_site) = input(call, origin).ok_or(Refused::NoMatch)?;
    let db = salsa::DatabaseImpl::default();
    let result = rules.0.expand(&db, &input, |_| (), ra_ap_mbe::MacroCallStyle::FnLike, call_site);
    if result.err.is_some() {
        return Err(Refused::NoMatch);
    }
    let (out, _) = result.value;
    let tokens = out.as_token_trees().len();
    if tokens > budget {
        return Err(Refused::TooLarge);
    }
    Ok((out, tokens))
}

fn expand_as(rules: &Rules, call: &ast::MacroCall, origin: Origin<'_>, budget: usize, entry: TopEntryPoint) -> Result<Expansion, Refused> {
    let (out, tokens) = transcribed(rules, call, origin, budget)?;
    parsed_expansion(out, tokens, entry)
}

/// The expansion `out` of `tokens` tokens parsed at `entry`: refused as no list of items, or past `EXPANSION_LEVELS`.
fn parsed_expansion(out: ra_ap_tt::TopSubtree, tokens: usize, entry: TopEntryPoint) -> Result<Expansion, Refused> {
    let (root, spans) = parsed_as(&out, entry).ok_or(Refused::TooDeep)?;
    if root.children().next().is_none() && root.descendants_with_tokens().any(|e| e.kind() == ra_ap_syntax::SyntaxKind::ERROR) {
        return Err(Refused::NoMatch);
    }
    Ok(Expansion { root, spans, tokens })
}

/// The input of a call, its tokens written where `origin` says, and the span of the call itself: what is between its
/// delimiters, as a function-like call's input is (rust-analyzer's `macro_arg`).
fn input(call: &ast::MacroCall, origin: Origin<'_>) -> Option<(ra_ap_tt::TopSubtree, Span)> {
    let tt = call.token_tree()?;
    let call_site = match origin {
        Origin::File(from) => file_span(from, call.syntax().text_range()),
        Origin::Expanded(e) => e.spans.span_at(call.syntax().text_range().start()),
    };
    let mut input = token_tree(&tt, origin, call_site);
    input.set_top_subtree_delimiter_kind(ra_ap_tt::DelimiterKind::Invisible);
    Some((input, call_site))
}

/// The deepest expansion read, in `nesting::levels`: its `Parse` drops the tree on rust-analyzer's thread of 2 MiB
/// (`ParseNodeDropper`), whose recursion takes a frame of a few dozen bytes per level of the tree, and `levels` never
/// undercounts the tree's depth. A file this deep is generated; real macros nest a few levels.
pub const EXPANSION_LEVELS: usize = 4096;

/// The tree a token tree parses to at `entry` (items, statements) and the span of each of its tokens, parsed where the
/// stack holds the parse; None past `EXPANSION_LEVELS`.
fn parsed_as(tt: &ra_ap_tt::TopSubtree, entry: TopEntryPoint) -> Option<(SyntaxNode, SpanMap)> {
    let text = tt.to_string();
    if crate::nesting::levels(&text) > EXPANSION_LEVELS {
        return None;
    }
    let (parse, spans) = crate::nesting::run(&text, || ra_ap_syntax_bridge::token_tree_to_syntax_node(tt, entry, &mut |_| EDITION))?;
    Some((parse.syntax_node(), spans))
}

/// The items the input of a call `call` writes as they are, its tokens written where `origin` says: the reading of a
/// call whose macro is not at hand (`cfg_net! { pub struct Socket { … } }`, tokio's gates, defined in another file)
/// when its input is a list of items without an error. None for an input that is no such list (`lazy_static! {
/// static ref X: T = …; }`), whose meaning only its macro knows.
pub fn verbatim(call: &ast::MacroCall, origin: Origin<'_>) -> Option<Expansion> {
    verbatim_as(call, origin, TopEntryPoint::MacroItems)
}

/// The statements and expressions the input of a call `call` writes as they are, its tokens written where `origin` says:
/// the reading of a call in an expression's position whose macro is not at hand (`tri!(s.serialize_struct("D", 2))`,
/// `assert_eq!(a.f(), 1)`, `format!("{}", x.name())`), when its input is a list of statements without an error. None
/// for an input that is none (a type, a half of an expression), whose calls only its macro knows; a pattern reads,
/// its `_` an expression to the parser (`UNDERSCORE_EXPR`), which the consumer tells apart.
pub fn verbatim_statements(call: &ast::MacroCall, origin: Origin<'_>) -> Option<Expansion> {
    verbatim_as(call, origin, TopEntryPoint::MacroStmts)
}

fn verbatim_as(call: &ast::MacroCall, origin: Origin<'_>, entry: TopEntryPoint) -> Option<Expansion> {
    let (input, _) = input(call, origin)?;
    let input = if matches!(entry, TopEntryPoint::MacroStmts) { statements(input) } else { input };
    let tokens = input.as_token_trees().len();
    let (root, spans) = parsed_as(&input, entry)?;
    let clean = root.children().next().is_some() && !root.descendants_with_tokens().any(|e| e.kind() == ra_ap_syntax::SyntaxKind::ERROR);
    clean.then_some(Expansion { root, spans, tokens })
}

/// A call's input read as statements, as rustc's `$($e:expr),*` reads a list of arguments (`assert_eq!(a.f(), 1)`,
/// `vec![x, y]`): the commas between the expressions (`separators`) become the `;` between statements, each at its
/// comma's span. A comma the expression parser takes into an expression stays: a turbofish's (`Ok::<_, E>(x)`), a
/// qualified path's type (`<HashMap<K, V>>::new()`), a closure's parameters (`|a, b| a + b`), any comma in brackets. An
/// input that is no list of expressions (`matches!(x, P if g)`, `x; n`) has every comma at its top level replaced.
fn statements(tt: ra_ap_tt::TopSubtree) -> ra_ap_tt::TopSubtree {
    use ra_ap_tt::{Leaf, Punct, TokenTree};
    let separators = separators(&tt);
    let commas: Vec<(usize, Punct)> = levelled(&tt)
        .filter_map(|(i, top, t)| match t {
            TokenTree::Leaf(Leaf::Punct(p)) if p.char == ',' && top && separators.as_ref().is_none_or(|s| s.contains(&p.span)) => Some((i, p)),
            _ => None,
        })
        .collect();
    if commas.is_empty() {
        return tt;
    }
    // The serialized list holds the top subtree at 0, its children after it. Every comma is replaced in one list and
    // the tree built once: `TopSubtree::set_token` rebuilds the whole tree, so a call per comma made an input of many
    // arguments (`vec![…]` of a table) the square of its length.
    let mut serialized: Vec<TokenTree> = tt.as_token_trees().iter_flat_tokens().collect();
    for (i, p) in commas {
        serialized[i + 1] = Leaf::Punct(Punct { char: ';', spacing: p.spacing, span: p.span }).into();
    }
    ra_ap_tt::TopSubtree::from_serialized(serialized)
}

/// The commas between the expressions the input of call `call` of the file lists (`separators`), at their bytes of the
/// file; None for an input that is no list of expressions. The arena's reader of an input (accio's `exprs`) splits it
/// at these, as `verbatim_statements` does.
pub fn input_separators(call: &ast::MacroCall) -> Option<Vec<TextRange>> {
    let (input, _) = input(call, Origin::File(From::Input))?;
    Some(separators(&input)?.into_iter().map(|s| s.range).collect())
}

/// The spans of the commas between the expressions input `tt` lists: its tokens in parentheses parsed as one
/// expression without an error, a tuple's own commas, none of one expression in parentheses. None for an input that is
/// no list of expressions.
fn separators(tt: &ra_ap_tt::TopSubtree) -> Option<Vec<Span>> {
    use ra_ap_syntax::SyntaxKind as SK;
    let mut list = tt.clone();
    list.set_top_subtree_delimiter_kind(ra_ap_tt::DelimiterKind::Parenthesis);
    let text = list.to_string();
    if crate::nesting::levels(&text) > EXPANSION_LEVELS {
        return None;
    }
    let (parse, spans) = crate::nesting::run(&text, || ra_ap_syntax_bridge::token_tree_to_syntax_node(&list, TopEntryPoint::Expr, &mut |_| EDITION))?;
    // The expression is the tree's root.
    let root = parse.syntax_node();
    if !matches!(root.kind(), SK::TUPLE_EXPR | SK::PAREN_EXPR) || !parse.errors().is_empty() || root.descendants_with_tokens().any(|e| e.kind() == SK::ERROR) {
        return None;
    }
    Some(root.children_with_tokens().filter(|t| t.kind() == SK::COMMA).map(|c| spans.span_at(c.text_range().start())).collect())
}

/// Each token of `tt` below its top subtree, in order: its index in the flat list, whether it is at the top level (in
/// no bracket of `tt`), and the token.
fn levelled(tt: &ra_ap_tt::TopSubtree) -> impl Iterator<Item = (usize, bool, ra_ap_tt::TokenTree)> + '_ {
    // For each bracket open around the token, the tokens of it still to come: a subtree's `len` counts every token
    // after it that it holds, those of the brackets inside it too, so each token is one of every open bracket's.
    let mut nested: Vec<usize> = Vec::new();
    tt.token_trees().iter_flat_tokens().enumerate().map(move |(i, t)| {
        while nested.last() == Some(&0) {
            nested.pop();
        }
        let top = nested.is_empty();
        for n in &mut nested {
            *n -= 1;
        }
        if let ra_ap_tt::TokenTree::Subtree(s) = &t {
            nested.push(s.usize_len());
        }
        (i, top, t)
    })
}

/// How deep `input_expressions` reads the calls an expansion makes: a template's `assert_eq!($v, …)` and a call inside
/// its input, past which a reading is the expansion's own.
const INPUT_CALL_LEVELS: usize = 8;

/// The expressions of the program `expansion` writes whose every token the call's input wrote, at their bytes of the
/// file, in order, each once: what the call's input is to a reader of expressions where the macro is at hand (the Rust
/// reference's "Macros by example": a fragment is parsed by its specifier, and the transcription is the program). An
/// `expr` or `literal` fragment, an `ident` or a `tt` the template puts in an expression are; a `ty` fragment, a path in a
/// type's place, a pattern are none. An expression mixing the template's tokens with the input's is read by its parts
/// (`$a + 1` gives `$a`), and one the template hands to a call is read in that call's input as written
/// (`verbatim_statements`: `assert_eq!(<$ty>::f(), $value)` gives the `$value` piece).
pub fn input_expressions(expansion: &Expansion) -> Vec<TextRange> {
    let mut out = Vec::new();
    expressions_in(expansion, &mut out, 0);
    out.sort_by_key(|r| (r.start(), std::cmp::Reverse(r.end())));
    // A piece inside another (a template that writes `$e` twice, once inside a call it hands `$e` to) is the outer's.
    let mut kept: Vec<TextRange> = Vec::new();
    for r in out {
        if kept.last().is_none_or(|k| !k.contains_range(r)) {
            kept.push(r);
        }
    }
    kept
}

fn expressions_in(expansion: &Expansion, out: &mut Vec<TextRange>, depth: usize) {
    let mut events = expansion.root.preorder();
    while let Some(event) = events.next() {
        let ra_ap_syntax::WalkEvent::Enter(node) = event else { continue };
        if ast::Expr::can_cast(node.kind()) && let Some(r) = written_whole(expansion, &node) {
            out.push(r);
            events.skip_subtree();
        } else if let Some(call) = ast::MacroCall::cast(node.clone()) {
            events.skip_subtree();
            if depth < INPUT_CALL_LEVELS && let Some(inner) = verbatim_statements(&call, Origin::Expanded(expansion)) {
                expressions_in(&inner, out, depth + 1);
            }
        }
    }
}

/// The bytes of the file node `node` of `expansion` is written at, where the call's input wrote every token of it in
/// the file's order.
fn written_whole(expansion: &Expansion, node: &SyntaxNode) -> Option<TextRange> {
    let mut range: Option<TextRange> = None;
    for t in node.descendants_with_tokens().filter_map(|e| e.into_token()).filter(|t| !t.kind().is_trivia()) {
        let w = expansion.written(t.text_range().start());
        if w.from != From::Input || range.is_some_and(|r| w.range.start() < r.end()) {
            return None;
        }
        range = Some(range.map_or(w.range, |r| r.cover(w.range)));
    }
    range
}

impl Expansion {
    /// The items the call writes, at offsets of the expansion's own text.
    pub fn root(&self) -> &SyntaxNode {
        &self.root
    }

    /// The expansion with `root`, an edit of its tree whose text is as long as the tree's at every offset (whitespace
    /// in place of the tokens of an item no build compiles): `written` answers by the offset, which the edit keeps.
    pub fn with_root(self, root: SyntaxNode) -> Expansion {
        debug_assert_eq!(root.text_range(), self.root.text_range());
        Expansion { root, ..self }
    }

    /// The tokens of the expansion, what a consumer's budget counts.
    pub fn tokens(&self) -> usize {
        self.tokens
    }

    /// Where the token at `offset` of the expansion was written (`Written`).
    pub fn written(&self, offset: TextSize) -> Written {
        let span = self.spans.span_at(offset);
        let file = span.anchor.file_id.file_id();
        let from = [From::Template, From::Foreign].into_iter().find(|f| f.file() == file).unwrap_or(From::Input);
        Written { range: span.range, from }
    }
}

#[cfg(test)]
mod tests {
    use ra_ap_syntax::ast::HasName;

    use super::*;

    fn first<N: AstNode>(root: &SyntaxNode) -> N {
        root.descendants().find_map(N::cast).unwrap()
    }

    /// A recursive macro of declarations: each name of the call's input declares a constant, written at its byte of
    /// the call, its `const` at the template's.
    #[test]
    fn an_expansion_says_where_each_token_was_written() {
        let src = "macro_rules! flags {\n    ($($name:ident),*) => { flags!(@bits 0u32; $($name),*); };\n    (@bits $n:expr; $name:ident $(, $rest:ident)*) => { pub const $name: u64 = 1 << $n; flags!(@bits $n + 1; $($rest),*); };\n    (@bits $n:expr;) => {};\n}\nflags! { A, B }\n";
        let root = crate::parse(src.as_bytes());
        let rules = Rules::parse(&first::<ast::MacroRules>(&root), Origin::File(From::Template)).unwrap();
        let call = root.children().filter_map(ast::MacroCall::cast).next().unwrap();
        let outer = expand(&rules, &call, Origin::File(From::Input), 10_000).unwrap();
        // the first rule writes one call of the second
        let inner = first::<ast::MacroCall>(outer.root());
        let one = expand(&rules, &inner, Origin::Expanded(&outer), 10_000).unwrap();
        let c = first::<ast::Const>(one.root());
        let name = c.name().unwrap();
        let w = one.written(name.syntax().text_range().start());
        assert_eq!((w.from, &src[w.range]), (From::Input, "A"));
        let kw = c.const_token().unwrap();
        let w = one.written(kw.text_range().start());
        assert_eq!((w.from, &src[w.range]), (From::Template, "const"));
        assert_eq!(expand(&rules, &inner, Origin::Expanded(&outer), 3).err(), Some(Refused::TooLarge));
    }

    /// `expand_if` parses an expansion only where a token at its top level satisfies the test, each with the token
    /// before it there: one in a bracket of it (an item's body) is not at its top level.
    #[test]
    fn an_expansion_is_parsed_only_where_its_top_level_asks() {
        let src = "macro_rules! m {\n    ($t:ident) => { impl $t { fn f() { g!(); } } };\n    (@m $t:ident) => { pub mod $t; };\n}\nm!(S);\nm!(@m n);\n";
        let root = crate::parse(src.as_bytes());
        let rules = Rules::parse(&first::<ast::MacroRules>(&root), Origin::File(From::Template)).unwrap();
        let calls: Vec<ast::MacroCall> = root.children().filter_map(ast::MacroCall::cast).collect();
        let writes = |before: Option<&str>, t: &str| t == "mod" || t == "!" && before != Some("#");
        assert!(expand_if(&rules, &calls[0], Origin::File(From::Input), 10_000, writes).unwrap().is_none(), "a `!` in the impl's body only");
        let kept = expand_if(&rules, &calls[1], Origin::File(From::Input), 10_000, writes).unwrap().unwrap();
        assert!(kept.root().descendants().any(|n| ast::Module::cast(n).is_some()), "a `mod` at the top level: parsed");
        let after = |before: Option<&str>, t: &str| before == Some("impl") && t == "S";
        assert!(expand_if(&rules, &calls[0], Origin::File(From::Input), 10_000, after).unwrap().is_some(), "the token before, at the top level");
    }

    /// An input of items read as written, every token at its byte of the call; an input that is no list of items reads
    /// as none.
    #[test]
    fn an_input_of_items_reads_as_written() {
        let src = "cfg_net! {\n    pub struct Socket { io: u32 }\n}\nlazy_static! { static ref X: T = 1; }\n";
        let root = crate::parse(src.as_bytes());
        let calls: Vec<ast::MacroCall> = root.children().filter_map(ast::MacroCall::cast).collect();
        let items = verbatim(&calls[0], Origin::File(From::Input)).unwrap();
        let s = first::<ast::Struct>(items.root());
        let w = items.written(s.name().unwrap().syntax().text_range().start());
        assert_eq!((w.from, &src[w.range]), (From::Input, "Socket"));
        assert!(verbatim(&calls[1], Origin::File(From::Input)).is_none());
    }

    /// An input of statements read as written, each call at its byte of the file; a pattern input reads as none.
    #[test]
    fn an_input_of_statements_reads_as_written() {
        let src = "fn f(st: St) -> R { tri!(st.field(\"x\")); assert_eq!(a.g(), 1); matches!(x, Some(_)); Ok(()) }\n";
        let root = crate::parse(src.as_bytes());
        let calls: Vec<ast::MacroCall> = root.descendants().filter_map(ast::MacroCall::cast).collect();
        let stmts = verbatim_statements(&calls[0], Origin::File(From::Input)).unwrap();
        let call = first::<ast::MethodCallExpr>(stmts.root());
        let w = stmts.written(call.name_ref().unwrap().syntax().text_range().start());
        assert_eq!((w.from, &src[w.range]), (From::Input, "field"));
        assert!(verbatim_statements(&calls[1], Origin::File(From::Input)).is_some(), "arguments read as statements");
        // `_` is an expression to the parser: a pattern input reads, and the consumer tells it by its `UNDERSCORE_EXPR`.
        assert!(verbatim_statements(&calls[2], Origin::File(From::Input)).is_some());
    }

    /// The commas between the arguments are top-level after an argument that nests brackets in brackets: a closure's
    /// call (`all(|(i, r)| …)`, `is_none_or(|w| (w.b() as usize) < …)`) reads as the statement it is, and the arguments
    /// after it too.
    #[test]
    fn an_argument_of_brackets_in_brackets_ends_at_its_comma() {
        let src = "fn f() {\n    ensure!(s.a.last().is_none_or(|w| (w.b() as usize) < s.c.len()), \"x {}\", p.d());\n    ensure!(s.a.iter().all(|(i, r)| r.b() as usize <= i), \"x\");\n    ensure!(g(h([1, 2]), (3, [4])), k(5));\n}\n";
        let root = crate::parse(src.as_bytes());
        for call in root.descendants().filter_map(ast::MacroCall::cast) {
            let stmts = verbatim_statements(&call, Origin::File(From::Input)).unwrap_or_else(|| panic!("{call}"));
            let at_top = stmts.root().children().count();
            assert!(at_top >= 2, "{call}: {}", stmts.root());
        }
        let first = root.descendants().find_map(ast::MacroCall::cast).unwrap();
        let stmts = verbatim_statements(&first, Origin::File(From::Input)).unwrap();
        let d = stmts.root().descendants().filter_map(ast::MethodCallExpr::cast).find(|c| c.name_ref().is_some_and(|n| n.text() == "d")).unwrap();
        let w = stmts.written(d.name_ref().unwrap().syntax().text_range().start());
        assert_eq!((w.from, &src[w.range]), (From::Input, "d"), "the argument after the closure's");
    }

    /// A call's input is what its expansion makes of it: a `ty` fragment is no expression (rustc parses it as a type:
    /// `make!(Named)` of a non-unit struct compiles where `as_value!(Named)` is E0423), an `expr` fragment and a
    /// `literal` one are, also inside a call the template hands them to, and a path fragment the template calls is a
    /// path expression (#2130).
    #[test]
    fn a_call_input_is_what_its_expansion_reads_as_expressions() {
        let src = "macro_rules! check {\n    ($ty:ty, $s:literal, $value:expr) => {{ let v: $ty = <$ty>::from($s); assert_eq!(v, $value); }};\n}\nmacro_rules! via { ($p:path, $e:expr) => { $p($e + 1) }; }\nfn f() { check!(String, \"abc\", x.y()); via!(wrap, 3u8); }\n";
        let root = crate::parse(src.as_bytes());
        let defs: Vec<ast::MacroRules> = root.descendants().filter_map(ast::MacroRules::cast).collect();
        let calls: Vec<ast::MacroCall> = root.descendants().filter_map(ast::MacroCall::cast).filter(|c| c.syntax().parent().is_some_and(|p| p.kind() != ra_ap_syntax::SyntaxKind::MACRO_RULES)).collect();
        let read = |def: &ast::MacroRules, call: &ast::MacroCall| -> Vec<&str> {
            let rules = Rules::parse(def, Origin::File(From::Template)).unwrap();
            let e = expand_statements(&rules, call, Origin::File(From::Input), 10_000).unwrap();
            input_expressions(&e).into_iter().map(|r| &src[r]).collect()
        };
        assert_eq!(read(&defs[0], &calls[0]), ["\"abc\"", "x.y()"]);
        assert_eq!(read(&defs[1], &calls[1]), ["wrap", "3u8"]);
    }

    /// A comma the expression parser takes into an argument separates nothing, as rustc's `$($e:expr),*` reads the
    /// input (#2129): a turbofish's and a qualified type's commas, a closure's parameters; a comparison's `<` and `>`
    /// open nothing; an input that is no list of expressions (`x; n`, a pattern with a guard) has its top-level commas
    /// replaced.
    #[test]
    fn a_comma_inside_an_argument_separates_nothing() {
        let src = "fn f() {\n    vec![Ok::<_, E>(1u8), Ok::<u8, E>(2)];\n    m!(<HashMap<K, V>>::new(), x);\n    m!(|a, b| a + b, c);\n    m!(a < b, c > d);\n    m!(Ok::<_, E>(1));\n    vec![x; n];\n    matches!(a.b, P(c) if c == D);\n}\n";
        let root = crate::parse(src.as_bytes());
        let read: Vec<String> = root
            .descendants()
            .filter_map(ast::MacroCall::cast)
            .map(|call| {
                let stmts = verbatim_statements(&call, Origin::File(From::Input)).unwrap_or_else(|| panic!("{call}"));
                let kinds: Vec<String> = stmts.root().children().map(|c| format!("{:?}", c.kind())).collect();
                kinds.join(" ")
            })
            .collect();
        // Each list's last expression is the statements' tail.
        assert_eq!(read, ["EXPR_STMT CALL_EXPR", "EXPR_STMT PATH_EXPR", "EXPR_STMT PATH_EXPR", "EXPR_STMT BIN_EXPR", "CALL_EXPR", "EXPR_STMT PATH_EXPR", "EXPR_STMT EXPR_STMT IF_EXPR"]);
    }
}
