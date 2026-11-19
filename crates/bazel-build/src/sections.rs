//! The sections a BUILD file generator writes between two marker comments: IntelliJ's JPS-to-Bazel generator writes
//! the rules of a module between ``### auto-generated section `build intellij.platform.core` start`` and
//! ``### auto-generated section `build intellij.platform.core` end``. A section's name is `<kind> <name>`: `build` and
//! `test` hold the rules that compile a module and run its tests, `iml` and `dev` its other files, `maven libs` no
//! module. Pure text: a marker is a comment, which no statement holds.

/// One section: its kind and name as the markers write them, and the 1-based lines of its two markers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// The first word of the name between the backticks: `build`, `test`, `iml`, `dev`, `maven`.
    pub kind: String,
    /// The rest of that name: the module (`intellij.platform.core`), or another name (`libs`).
    pub name: String,
    /// The 1-based line of the start marker.
    pub start: u32,
    /// The 1-based line of the end marker.
    pub end: u32,
}

impl Section {
    /// Does the section hold the 1-based `line` strictly between its markers?
    pub fn holds(&self, line: u32) -> bool {
        self.start < line && line < self.end
    }

    /// The module the rules of the section belong to: its name, for a section of the kind `build` or `test`.
    pub fn module(&self) -> Option<&str> {
        matches!(self.kind.as_str(), "build" | "test").then_some(self.name.as_str())
    }
}

/// The text the generator writes before a section's name, and after it.
const LEADER: &str = "### auto-generated section `";
const START: &str = "` start";
const END: &str = "` end";

/// The sections of `text`, by their start. An end closes the start of the same kind and name that is open; an end
/// without one, and a start that no end closes, make no section. A start opened inside another section makes neither
/// of the two a section, so sections never overlap.
pub fn sections(text: &[u8]) -> Vec<Section> {
    let mut out = Vec::new();
    let mut open: Option<(&str, u32)> = None;
    let mut nested = false;
    for (line, bytes) in (1u32..).zip(text.split(|&b| b == b'\n')) {
        let Ok(line_text) = std::str::from_utf8(bytes) else { continue };
        let Some(marker) = line_text.trim().strip_prefix(LEADER) else { continue };
        if let Some(name) = marker.strip_suffix(START) {
            nested = open.is_some();
            open = Some((name, line));
        } else if let Some(name) = marker.strip_suffix(END)
            && let Some((started, start)) = open.take_if(|(started, _)| *started == name)
        {
            if !nested && let Some((kind, name)) = started.split_once(' ') {
                out.push(Section { kind: kind.to_owned(), name: name.to_owned(), start, end: line });
            }
            nested = false;
        }
    }
    out
}

/// The section of `sections` (by start, without overlap) that holds the 1-based `line`.
pub fn section_at(sections: &[Section], line: u32) -> Option<&Section> {
    let after = sections.partition_point(|s| s.start < line);
    after.checked_sub(1).map(|i| &sections[i]).filter(|s| s.holds(line))
}
