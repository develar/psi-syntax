//! Python and its stubs (`.py`, `.pyi`), from ruff's parser (`python-syntax`), the parse accio's extraction reads
//! Python with: the highlighting (`highlight`). No summary and no navigation: `Language` and `navigate` do not read
//! Python.

pub(crate) mod highlight;
#[cfg(test)]
mod highlight_test;
