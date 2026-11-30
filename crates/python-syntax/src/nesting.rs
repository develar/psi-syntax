//! How deep ruff's parser, the drop of its tree and a walk over it recurse into a file, bounded before the parse.
//! ruff's parser is recursive descent without a depth limit when its `stacker` feature is off: each bracket, prefix
//! operator, `lambda`, conditional expression, `**`, nested f-string or indented block is a few frames more, and a stack
//! overflow aborts the process, which no `catch_unwind` recovers. 5 000 nested `lambda: ` (40 KB) overflowed a 2 MiB
//! thread. `levels` over-approximates the depth from ruff's tokens; `run` parses a shallow file on the caller's stack,
//! a deeper one on a thread with a stack sized for it, and gives up on a file deeper than any real code (`MAX_LEVELS`).
//! This is `rust_syntax::nesting`'s rule, for the same reason.

use ruff_python_ast::token::TokenKind as T;
use ruff_python_parser::Mode;
use ruff_python_parser::lexer::lex;

/// The stack a level may take: about four times the most a release build measured for a parse, its drop and
/// code-symbols' highlighting on a 2 MiB thread (`f(` 1.85 KiB a level, `(` and `[` 1.79, an f-string in an f-string
/// 1.58, an indented block 1.2, `not ` 0.79, `lambda: ` 0.34 of the levels `levels` counts), and more for a debug
/// build's larger frames.
#[cfg(not(debug_assertions))]
const BYTES_PER_LEVEL: usize = 8 * 1024;
#[cfg(debug_assertions)]
const BYTES_PER_LEVEL: usize = 32 * 1024;

/// The levels a file may have and still be parsed on the caller's stack: those of `psi_builder::stack::STACK`, half a
/// worker's 2 MiB, the caller having used some before it parses (128 in a release build).
pub const INLINE_LEVELS: usize = psi_builder::stack::STACK / BYTES_PER_LEVEL;

/// The deepest file parsed at all: past it no code is written by hand, and its thread would reserve 512 MiB of stack in
/// a release build.
pub const MAX_LEVELS: usize = 64 * 1024;

/// Runs `work` (a parse of `text` and what reads and drops its tree) where the stack holds its recursion: here when the
/// file is shallow, else on a thread with a stack for its `levels` (`psi_builder::stack::on_own_stack`). None when the
/// file is deeper than `MAX_LEVELS` or the thread cannot be made.
pub fn run<R: Send>(text: &str, work: impl FnOnce() -> R + Send) -> Option<R> {
    let levels = levels(text);
    if levels <= INLINE_LEVELS {
        return Some(work());
    }
    if levels > MAX_LEVELS {
        return None;
    }
    psi_builder::stack::on_own_stack((levels * BYTES_PER_LEVEL).next_multiple_of(1 << 20) + (1 << 20), work)
}

/// An upper bound on the levels the parser recurses through over `text`, from ruff's tokens: the indented blocks and
/// the brackets open around a token (an f-string or a t-string is a bracket, its `{` another) plus, at each bracket
/// level, the tokens since the last `,`, `;` or logical line end there that may nest an expression (a prefix operator,
/// `lambda`, `if`, `else`, `**`, `:=`, `=`, `:`, `await`, `yield`). A binary operator, a comparison, a boolean operator,
/// a member, a call and a subscript chain in a loop, so they count nothing: a `-`, `+`, `*` or `@` after an operand is
/// binary. Overcounting costs a thread; undercounting overflows the stack.
pub fn levels(text: &str) -> usize {
    // The tokens of each open bracket level since the last that ends a nesting, the top level first.
    let mut runs: Vec<usize> = vec![0];
    let mut open = 0usize;
    let mut blocks = 0usize;
    let mut most = 0usize;
    // Whether the last token ends an operand, so a `-`, `+`, `*` or `@` after it is a binary operator.
    let mut after_operand = false;
    let mut lexer = lex(text, Mode::Module);
    loop {
        let kind = lexer.next_token();
        let operand = matches!(
            kind,
            T::Identifier
                | T::Int
                | T::Float
                | T::Complex
                | T::String
                | T::FStringEnd
                | T::TStringEnd
                | T::Rpar
                | T::Rsqb
                | T::Rbrace
                | T::True
                | T::False
                | T::None
                | T::Ellipsis
        );
        match kind {
            T::EndOfFile => break,
            T::Lpar | T::Lsqb | T::Lbrace | T::FStringStart | T::TStringStart => {
                open += 1;
                runs.push(0);
            }
            T::Rpar | T::Rsqb | T::Rbrace | T::FStringEnd | T::TStringEnd => {
                if runs.len() > 1 {
                    open -= 1 + runs.pop().unwrap_or(0);
                }
            }
            T::Indent => blocks += 1,
            T::Dedent => blocks = blocks.saturating_sub(1),
            T::Comma | T::Semi | T::Newline => {
                if let Some(run) = runs.last_mut() {
                    open -= *run;
                    *run = 0;
                }
            }
            T::Minus | T::Plus | T::Star | T::At if after_operand => {}
            T::Lambda
            | T::Not
            | T::Minus
            | T::Plus
            | T::Tilde
            | T::Star
            | T::DoubleStar
            | T::Await
            | T::Yield
            | T::If
            | T::Else
            | T::ColonEqual
            | T::Equal
            | T::Colon
            | T::At => {
                open += 1;
                if let Some(run) = runs.last_mut() {
                    *run += 1;
                }
            }
            _ => {}
        }
        after_operand = operand;
        most = most.max(open + blocks);
    }
    most
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_count_the_nesting_and_not_a_chain() {
        assert_eq!(levels("x = 1\n"), 1, "`=` may nest the value");
        assert_eq!(levels(&format!("x = {}0{}\n", "(".repeat(50), ")".repeat(50))), 51);
        assert_eq!(levels(&format!("x = a{}\n", " + a".repeat(1_000))), 1, "a binary chain is a loop");
        assert_eq!(levels(&format!("x = a{}\n", ".f()".repeat(1_000))), 2, "a call chain is a loop");
        assert_eq!(levels(&format!("x = {}0\n", "-".repeat(50))), 51, "a prefix minus nests");
        assert_eq!(levels("f(a, -b)\nf(c)\n"), 2, "a comma and a line end close what nested");
        assert_eq!(levels("if a:\n    if b:\n        pass\n"), 3, "a block is a level");
        assert_eq!(levels("x = f'{f\"{a}\"}'\n"), 5, "an f-string and its field are brackets");
    }

    #[test]
    fn a_file_past_the_deepest_is_not_run() {
        let deep = format!("x = {}0\n", "(".repeat(MAX_LEVELS + 1));
        assert_eq!(run(&deep, || ()), None);
        assert_eq!(run("x = 1\n", || 7), Some(7));
    }

    /// 5 000 `lambda: ` overflowed a 2 MiB thread in the parse; `run` parses and drops it on a thread of its own
    #[test]
    fn a_deep_file_parses_and_drops_on_a_stack_that_holds_it() {
        let deep = format!("x = {}0\n", "lambda: ".repeat(20_000));
        let errors = std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || run(&deep, || crate::parse(&deep, crate::Dialect::Python).errors().len()))
            .unwrap()
            .join()
            .unwrap();
        assert_eq!(errors, Some(0));
    }
}
