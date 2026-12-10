//! The walk of a parser whose tree is nodes by their byte ranges beside a list of tokens (oxc's, ruff's): the nodes
//! sorted by their start, the longer first, and the order of the visit among the nodes of one range, a parent before
//! its child; before each token the nodes that start at or before it open, once those it is not inside are closed, and
//! the errors that stand before its end are written (`Spans::before`).

use crate::build::{Builder, Kinds};
use std::fmt::Debug;
use std::iter::Peekable;

/// A kind of a parser's node, numbered by the parser: its number keys the hash of its name (`Kinds`)
pub(crate) trait NodeKind: Copy + Debug {
    fn number(self) -> usize;
}

/// A node of the tree by its range in the text
pub(crate) struct NodeSpan<K> {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) kind: K,
}

/// The nodes and errors not yet written, and the nodes open at the last token, the end and the kind of each,
/// innermost last
pub(crate) struct Spans<'n, K> {
    nodes: Peekable<std::slice::Iter<'n, NodeSpan<K>>>,
    errors: Peekable<std::vec::IntoIter<(usize, u64)>>,
    open: Vec<(usize, u64)>,
    kinds: Kinds,
}

impl<'n, K: NodeKind> Spans<'n, K> {
    /// The walk of `spans` in the order of the visit and `errors`, each where it stands and its message's hash
    pub(crate) fn new(spans: &'n mut [NodeSpan<K>], mut errors: Vec<(usize, u64)>) -> Self {
        spans.sort_by(|left, right| left.start.cmp(&right.start).then(right.end.cmp(&left.end)));
        errors.sort_by_key(|(at, _)| *at);
        Self { nodes: spans.iter().peekable(), errors: errors.into_iter().peekable(), open: Vec::new(), kinds: Kinds::default() }
    }

    /// Before the token at `start..end`: the nodes that start at or before it opened, those that end at its start or
    /// before closed, the errors before its end written
    pub(crate) fn before(&mut self, out: &mut Builder<'_>, start: usize, end: usize) {
        while let Some(span) = self.nodes.next_if(|it| it.start <= start) {
            self.open(out, span);
        }
        self.close_until(out, start);
        while let Some((_, message)) = self.errors.next_if(|(at, _)| *at < end) {
            out.error(message);
        }
    }

    /// After the last token: the errors and the nodes left
    pub(crate) fn finish(mut self, out: &mut Builder<'_>) {
        for (_, message) in self.errors.by_ref() {
            out.error(message);
        }
        while let Some(span) = self.nodes.next() {
            self.open(out, span);
        }
        self.close_until(out, usize::MAX);
    }

    /// Opens the node at `span`, once the nodes it is not inside are closed
    fn open(&mut self, out: &mut Builder<'_>, span: &NodeSpan<K>) {
        while let Some((_, closed)) = self.open.pop_if(|it| span.end > it.0) {
            out.close(closed);
        }
        let kind = self.kinds.of(span.kind.number(), || format!("{:?}", span.kind));
        out.open(kind);
        self.open.push((span.end, kind));
    }

    /// Closes the nodes that end at `offset` or before it
    fn close_until(&mut self, out: &mut Builder<'_>, offset: usize) {
        while let Some((_, closed)) = self.open.pop_if(|it| it.0 <= offset) {
            out.close(closed);
        }
    }
}
