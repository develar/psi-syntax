//! The check of the highlighting on a repository: every tracked file of a highlighted grammar (`git ls-files`), timed
//! one by one on this thread, with what must hold of each answer and how much of the lexer's tokens got their colour.
//!
//! - **Speed** (a file's time the least of three runs): files, megabytes, MB/s, the time of a file at p50, p95, p99 and the most, the slowest files, and the
//!   median of 20 runs of the Python file of about 2 000 lines and of the largest one.
//! - **Robustness**: no panic (`catch_unwind` per file); a file within `MAX_BYTES` without highlighting, with its
//!   parse errors.
//! - **Invariants**: one runs line per line of the view, offsets in each line increasing and inside it, each style a
//!   role of `Role::NAMES` with font bits only.
//! - **Coverage**: of the keywords, strings and comments of the lexer, the share that got the keyword, string and
//!   comment colours (a string also a doc comment's or an escape's at its start); a file under 99 % with examples; the
//!   runs of each role.
//!
//! `--median FILE…` prints the median of 20 runs of each file; `--excerpt FILE LINE COUNT` prints COUNT lines from LINE with each coloured piece as `text[role]`.
//!
//! `cargo run --release -p code-symbols --example highlight_check -- [--grammars py,ts] REPOSITORY…`

use code_symbols::highlight::lines::LineRuns;
use code_symbols::highlight::{BOLD, ITALIC, MAX_BYTES, ROLE_BITS, Role, UNDERLINE, highlight};
use code_tokens::{Grammar, TokenClass, grammar_of};
use python_syntax::ruff_python_ast::token::TokenKind;
use python_syntax::ruff_text_size::Ranged;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(index) = args.iter().position(|it| it == "--excerpt") {
        let (file, line, count) = (&args[index + 1], &args[index + 2], &args[index + 3]);
        excerpt(Path::new(file), line.parse().unwrap_or(1), count.parse().unwrap_or(40));
        return;
    }
    if args.first().is_some_and(|it| it == "--median") {
        for file in &args[1..] {
            println!("{:8.3} ms  {file}", median_of_20(&PathBuf::from(file)).as_secs_f64() * 1000.0);
        }
        return;
    }
    let grammars = args.iter().position(|it| it == "--grammars").map_or_else(
        || "py,ts".to_string(),
        |index| {
            args.remove(index);
            args.remove(index)
        },
    );
    std::panic::set_hook(Box::new(|_| {}));
    for repository in &args {
        check(Path::new(repository), &grammars);
    }
}

/// The view's group of a grammar: Python, or TypeScript with TSX and JavaScript
const fn group(grammar: Grammar) -> Option<&'static str> {
    match grammar {
        Grammar::Python | Grammar::PythonStub => Some("py"),
        Grammar::TypeScript | Grammar::Tsx | Grammar::JavaScript => Some("ts"),
        _ => None,
    }
}

#[derive(Default)]
struct Coverage {
    keywords: (u64, u64),
    strings: (u64, u64),
    comments: (u64, u64),
}

impl Coverage {
    fn add(&mut self, other: &Self) {
        for (mine, theirs) in [
            (&mut self.keywords, other.keywords),
            (&mut self.strings, other.strings),
            (&mut self.comments, other.comments),
        ] {
            mine.0 += theirs.0;
            mine.1 += theirs.1;
        }
    }
}

struct Timed {
    path: String,
    bytes: usize,
    lines: usize,
    time: Duration,
}

#[derive(Default)]
struct Report {
    timed: Vec<Timed>,
    panics: Vec<String>,
    without: Vec<String>,
    broken: Vec<String>,
    not_utf8: usize,
    over_limit: usize,
    coverage: Coverage,
    low: Vec<String>,
    roles: BTreeMap<u32, u64>,
}

fn check(repository: &Path, grammars: &str) {
    let listed = std::process::Command::new("git").arg("-C").arg(repository).args(["ls-files", "-z"]).output();
    let Ok(listed) = listed else { return };
    let mut reports: BTreeMap<&'static str, Report> = BTreeMap::new();
    // the first parse of a grammar pages in its code; keep it out of the first file's time
    for grammar in [Grammar::Python, Grammar::TypeScript, Grammar::Tsx, Grammar::JavaScript] {
        let _ = highlight(grammar, "x = 1\n");
    }
    for name in listed.stdout.split(|it| *it == 0).filter(|it| !it.is_empty()) {
        let name = String::from_utf8_lossy(name).into_owned();
        let Some(grammar) = grammar_of(&name) else { continue };
        let Some(group) = group(grammar).filter(|it| grammars.split(',').any(|wanted| wanted == *it)) else {
            continue;
        };
        let report = reports.entry(group).or_default();
        let Ok(bytes) = std::fs::read(repository.join(&name)) else { continue };
        let Ok(text) = String::from_utf8(bytes) else {
            report.not_utf8 += 1;
            continue;
        };
        if text.len() > MAX_BYTES {
            report.over_limit += 1;
            continue;
        }
        let start = Instant::now();
        let answer = std::panic::catch_unwind(|| highlight(grammar, &text));
        let mut time = start.elapsed();
        // the least of three runs: a run the machine preempted is no time of the highlighting
        if answer.is_ok() {
            for _ in 0..2 {
                let start = Instant::now();
                let _ = std::hint::black_box(highlight(grammar, &text));
                time = time.min(start.elapsed());
            }
        }
        let lines = view_lines(&text).len();
        report.timed.push(Timed { path: name.clone(), bytes: text.len(), lines, time });
        let runs = match answer {
            Err(_) => {
                report.panics.push(name);
                continue;
            }
            Ok(None) => {
                report.without.push(format!("{name}: {}", why_none(grammar, &text)));
                continue;
            }
            Ok(Some(runs)) => runs,
        };
        if let Err(fault) = invariants(&text, &runs) {
            report.broken.push(format!("{name}: {fault}"));
        }
        for pair in runs.runs.chunks(2) {
            *report.roles.entry(pair[1] & ((1 << ROLE_BITS) - 1)).or_default() += 1;
        }
        let (coverage, misses) = coverage(grammar, &text, &runs);
        let low = [coverage.keywords, coverage.strings, coverage.comments]
            .iter()
            .any(|(got, all)| *all > 0 && 100 * *got < 99 * *all);
        if low {
            report.low.push(format!(
                "{name}: keywords {}/{}, strings {}/{}, comments {}/{}; {}",
                coverage.keywords.0,
                coverage.keywords.1,
                coverage.strings.0,
                coverage.strings.1,
                coverage.comments.0,
                coverage.comments.1,
                misses.join("; ")
            ));
        }
        report.coverage.add(&coverage);
    }
    for (group, report) in &mut reports {
        print_report(repository, group, report);
    }
}

/// Why a file has no highlighting: its parse errors, of Python the depth of its statements
fn why_none(grammar: Grammar, text: &str) -> String {
    match grammar {
        Grammar::Python | Grammar::PythonStub => {
            let parsed = code_tokens::python::parse(grammar, text);
            format!("{} parse errors, indent depth {}", parsed.errors().len(), indent_depth(text))
        }
        _ => format!("{} bytes, {} lines", text.len(), text.lines().count()),
    }
}

/// The deepest indentation of a line, in levels of four columns
fn indent_depth(text: &str) -> usize {
    text.lines().map(|line| line.len() - line.trim_start().len()).max().unwrap_or(0) / 4
}

/// The lines of a text as the view splits them
fn view_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let (bytes, mut start, mut index) = (text.as_bytes(), 0, 0);
    while index < bytes.len() {
        if bytes[index] == b'\n' || bytes[index] == b'\r' {
            lines.push(&text[start..index]);
            index += if bytes[index] == b'\r' && bytes.get(index + 1) == Some(&b'\n') { 2 } else { 1 };
            start = index;
        } else {
            index += 1;
        }
    }
    lines.push(&text[start..]);
    lines
}

/// What must hold of an answer: a runs line per line of the view, in each line offsets that increase and lie inside
/// it, styles of roles of the view with font bits only
fn invariants(text: &str, runs: &LineRuns) -> Result<(), String> {
    let lines = view_lines(text);
    if runs.line_count() != lines.len() {
        return Err(format!("{} lines of runs, {} of the view", runs.line_count(), lines.len()));
    }
    let fonts = ITALIC | BOLD | UNDERLINE;
    for (number, line) in lines.iter().enumerate() {
        let length = u32::try_from(line.encode_utf16().count()).map_err(|error| format!("line {number}: {error}"))?;
        let mut last = None;
        for pair in runs.line(number).chunks(2) {
            let (offset, style) = (pair[0], pair[1]);
            if last.is_some_and(|last| offset <= last) || offset >= length.max(1) {
                return Err(format!("line {}: run at {offset} after {last:?}, the line is {length} long", number + 1));
            }
            let role = style & ((1 << ROLE_BITS) - 1);
            if role as usize > Role::NAMES.len() || style & !((1 << ROLE_BITS) - 1) & !fonts != 0 {
                return Err(format!("line {}: style {style}", number + 1));
            }
            last = Some(offset);
        }
    }
    Ok(())
}

/// The byte each line of the view starts at
fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\n' || bytes[index] == b'\r' {
            index += if bytes[index] == b'\r' && bytes.get(index + 1) == Some(&b'\n') { 2 } else { 1 };
            starts.push(index);
        } else {
            index += 1;
        }
    }
    starts
}

/// The style at byte `at` of the text, its line and its UTF-16 column
fn style_at(text: &str, starts: &[usize], runs: &LineRuns, at: usize) -> (usize, u32) {
    let line = starts.partition_point(|it| *it <= at) - 1;
    let column = u32::try_from(text[starts[line]..at].encode_utf16().count()).expect("a line under 4 G UTF-16 units");
    let style = runs.line(line).chunks(2).take_while(|pair| pair[0] <= column).last().map_or(0, |pair| pair[1]);
    (line, style)
}

fn role_name(style: u32) -> &'static str {
    let role = style & ((1 << ROLE_BITS) - 1);
    if role == 0 { "plain" } else { Role::NAMES.get(role as usize - 1).copied().unwrap_or("?") }
}

/// Of the lexer's keywords, strings and comments, how many got their colour at their start, and a few that did not
fn coverage(grammar: Grammar, text: &str, runs: &LineRuns) -> (Coverage, Vec<String>) {
    let starts = line_starts(text);
    let mut coverage = Coverage::default();
    let mut misses = Vec::new();
    let mut count = |class: u8, start: usize, end: usize, coverage: &mut Coverage| {
        let (line, style) = style_at(text, &starts, runs, start);
        let role = style & ((1 << ROLE_BITS) - 1);
        let (slot, ok) = match class {
            0 => (&mut coverage.keywords, role == Role::Keyword as u32),
            1 => (
                &mut coverage.strings,
                [Role::String, Role::DocComment, Role::Escape, Role::Regexp].iter().any(|it| *it as u32 == role),
            ),
            _ => (&mut coverage.comments, [Role::Comment, Role::DocComment].iter().any(|it| *it as u32 == role)),
        };
        slot.1 += 1;
        if ok {
            slot.0 += 1;
        } else if misses.len() < 4 {
            let piece: String = text[start..end].chars().take(30).collect();
            misses.push(format!("{}: {piece:?} {}", line + 1, role_name(style)));
        }
    };
    match grammar {
        Grammar::Python | Grammar::PythonStub => {
            let parsed = code_tokens::python::parse(grammar, text);
            for token in parsed.tokens() {
                let range = token.range();
                let (start, end) = (range.start().to_usize(), range.end().to_usize());
                let class = match token.kind() {
                    kind if kind.is_keyword() => 0,
                    TokenKind::String
                    | TokenKind::FStringStart
                    | TokenKind::FStringMiddle
                    | TokenKind::FStringEnd
                    | TokenKind::TStringStart
                    | TokenKind::TStringMiddle
                    | TokenKind::TStringEnd => 1,
                    TokenKind::Comment => 2,
                    _ => continue,
                };
                if start < end {
                    count(class, start, end, &mut coverage);
                }
            }
        }
        _ => {
            let Some(tokens) = code_tokens::tokens(grammar, text) else { return (coverage, misses) };
            for token in tokens.all() {
                let (start, end) = (token.byte_start as usize, token.byte_end as usize);
                let piece = &text[start..end];
                let class = match token.class {
                    TokenClass::Keyword => 0,
                    TokenClass::Literal if piece.starts_with(['"', '\'', '`']) => 1,
                    TokenClass::Comment => 2,
                    _ => continue,
                };
                count(class, start, end, &mut coverage);
            }
        }
    }
    (coverage, misses)
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a report of sizes far below 2^52"
)]
fn print_report(repository: &Path, group: &str, report: &mut Report) {
    let total: usize = report.timed.iter().map(|it| it.bytes).sum();
    let time: Duration = report.timed.iter().map(|it| it.time).sum();
    let megabytes = total as f64 / 1e6;
    println!(
        "\n== {} {group}: {} files, {megabytes:.1} MB, {:.0} ms, {:.1} MB/s; not UTF-8 {}, over the limit {}",
        repository.display(),
        report.timed.len(),
        time.as_secs_f64() * 1000.0,
        megabytes / time.as_secs_f64(),
        report.not_utf8,
        report.over_limit
    );
    let mut times: Vec<Duration> = report.timed.iter().map(|it| it.time).collect();
    times.sort();
    let at = |share: f64| times.get(((times.len() as f64 * share) as usize).min(times.len().saturating_sub(1)));
    let ms = |time: Option<&Duration>| time.map_or(0.0, |it| it.as_secs_f64() * 1000.0);
    println!(
        "per file: p50 {:.3} ms, p95 {:.3} ms, p99 {:.3} ms, max {:.3} ms; over 20 ms: {}",
        ms(at(0.5)),
        ms(at(0.95)),
        ms(at(0.99)),
        ms(times.last()),
        times.iter().filter(|it| it.as_millis() > 20).count()
    );
    report.timed.sort_by_key(|it| std::cmp::Reverse(it.time));
    println!("slowest:");
    for timed in report.timed.iter().take(10) {
        println!(
            "  {:8.2} ms {:9} B {:6} lines  {}",
            timed.time.as_secs_f64() * 1000.0,
            timed.bytes,
            timed.lines,
            timed.path
        );
    }
    if group == "py" {
        let near = report.timed.iter().min_by_key(|it| it.lines.abs_diff(2000));
        let largest = report.timed.iter().max_by_key(|it| it.bytes);
        for (what, timed) in [("about 2 000 lines", near), ("the largest", largest)] {
            if let Some(timed) = timed {
                let median = median_of_20(&repository.join(&timed.path));
                println!(
                    "{what}: {} ({} lines, {} B): median of 20 runs {:.2} ms",
                    timed.path,
                    timed.lines,
                    timed.bytes,
                    median.as_secs_f64() * 1000.0
                );
            }
        }
    }
    println!("panics: {} {:?}", report.panics.len(), report.panics);
    println!("without highlighting: {}", report.without.len());
    for line in report.without.iter().take(20) {
        println!("  {line}");
    }
    println!("broken invariants: {}", report.broken.len());
    for line in report.broken.iter().take(20) {
        println!("  {line}");
    }
    let share = |(got, all): (u64, u64)| if all == 0 { 100.0 } else { got as f64 * 100.0 / all as f64 };
    let coverage = &report.coverage;
    println!(
        "coverage: keywords {:.3}% of {}, strings {:.3}% of {}, comments {:.3}% of {}; files under 99%: {}",
        share(coverage.keywords),
        coverage.keywords.1,
        share(coverage.strings),
        coverage.strings.1,
        share(coverage.comments),
        coverage.comments.1,
        report.low.len()
    );
    for line in report.low.iter().take(15) {
        println!("  {line}");
    }
    let mut roles = String::new();
    for role in 0..=u32::try_from(Role::NAMES.len()).expect("few roles") {
        let _ = write!(roles, "{} {}, ", role_name(role), report.roles.get(&role).copied().unwrap_or(0));
    }
    println!("runs per role: {roles}");
}

/// The median of 20 timed runs of the highlighting of a file
fn median_of_20(path: &PathBuf) -> Duration {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let Some(grammar) = grammar_of(&path.to_string_lossy()) else { return Duration::ZERO };
    let mut times: Vec<Duration> = (0..20)
        .map(|_| {
            let start = Instant::now();
            let _ = std::hint::black_box(highlight(grammar, &text));
            start.elapsed()
        })
        .collect();
    times.sort();
    times[10]
}

/// `count` lines from line `from` (from 1) of a file, each coloured piece as `text[role]`
fn excerpt(path: &Path, from: usize, count: usize) {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let Some(runs) = grammar_of(&path.to_string_lossy()).and_then(|grammar| highlight(grammar, &text)) else {
        println!("{}: no highlighting", path.display());
        return;
    };
    for (number, line) in view_lines(&text).into_iter().enumerate().skip(from.saturating_sub(1)).take(count) {
        let units: Vec<u16> = line.encode_utf16().collect();
        let pairs = runs.line(number);
        let mut out = String::new();
        let mut at = 0;
        for (index, pair) in pairs.chunks(2).enumerate() {
            let end = pairs.get(index * 2 + 2).map_or(units.len(), |it| *it as usize);
            out.push_str(&String::from_utf16_lossy(&units[at..pair[0] as usize]));
            let piece = String::from_utf16_lossy(&units[pair[0] as usize..end]);
            if pair[1] == 0 {
                out.push_str(&piece);
            } else {
                let _ = write!(out, "{piece}[{}]", role_name(pair[1]));
            }
            at = end;
        }
        out.push_str(&String::from_utf16_lossy(&units[at.min(units.len())..]));
        println!("{:>5}: {out}", number + 1);
    }
}
