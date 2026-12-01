//! The format spec of an f-string's or a t-string's field (`f"{x:>10.2f}"`), as `PyCharm`'s
//! `PyFStringFormatSpecAnnotator` colours it: `PyFormatSpec.parseStandard` over each piece of literal text of the spec,
//! a width's or a precision's digits in the colour of a number (`PY.FSTRING_FORMAT_SPEC_NUMBER`), every other piece it
//! knows but a fill in the colour of an escape (`PY.FSTRING_FORMAT_SPEC_SPECIAL_CHAR`).
//!
//! `PyCharm` parses a spec by the type of the field's value: a string or a number by the standard mini-language, a
//! date by `strftime`, and an unknown type not at all. Without types, `Marks` decides the type by the syntax
//! (`highlight::Marks::is_str_or_number`); a date is never known, so the `strftime` reading is not here. A decimal
//! digit outside ASCII, which Kotlin's `isDigit` takes, is no digit here.

use super::docstring::at;
use crate::highlight::Role;

const NUMBER: u32 = Role::Number.style();
const SPECIAL: u32 = Role::Escape.style();

/// `PyFormatSpec.ALIGN_CHARS`
const ALIGN: &[u8] = b"<>=^";
/// `PyFormatSpec.SIGN_CHARS`
const SIGN: &[u8] = b"+- ";
/// `PyFormatSpec.GROUPING_CHARS`
const GROUPING: &[u8] = b",_";
/// `PyFormatSpec.PRESENTATION_TYPE_CHARS`
const PRESENTATION_TYPE: &[u8] = b"bcdeEfFgGnosxX%";

/// The styled pieces of `text`, a piece of literal text of a spec at byte `offset`, as `(start, end, style)` in order:
/// `PyFormatSpec.parseStandard`, the fill left out and a width or a precision one span (its digits one by one in
/// `PyCharm`, which paints the same)
pub(super) fn spans(text: &str, offset: u32, out: &mut Vec<(u32, u32, u32)>) {
    let bytes = text.as_bytes();
    let mut push = |start: usize, end: usize, style: u32| out.push((at(offset, start), at(offset, end), style));
    // A fill is a fill only when an alignment follows it, so a fill that is a type's letter (the `f` of `f>5`) is none.
    let fill = text.chars().next().map_or(0, char::len_utf8);
    let mut index = if fill > 0 && bytes.get(fill).is_some_and(|it| ALIGN.contains(it)) {
        push(fill, fill + 1, SPECIAL);
        fill + 1
    } else {
        0
    };
    let (mut seen_zero_padding, mut seen_digit) = (false, false);
    while index < bytes.len() {
        let byte = bytes[index];
        match byte {
            _ if ALIGN.contains(&byte) || SIGN.contains(&byte) || GROUPING.contains(&byte) => {
                push(index, index + 1, SPECIAL);
                index += 1;
            }
            b'z' | b'#' | b'.' => {
                push(index, index + 1, SPECIAL);
                index += 1;
            }
            // a leading `0` is the flag of zero padding only when a width follows it
            b'0' if !seen_zero_padding && !seen_digit && bytes.get(index + 1).is_some_and(u8::is_ascii_digit) => {
                push(index, index + 1, SPECIAL);
                seen_zero_padding = true;
                index += 1;
            }
            b'0'..=b'9' => {
                let end = index + bytes[index..].iter().take_while(|it| it.is_ascii_digit()).count();
                push(index, end, NUMBER);
                seen_digit = true;
                index = end;
            }
            // a presentation type ends the spec, so it counts only at its end
            _ if PRESENTATION_TYPE.contains(&byte)
                && bytes.get(index + 1).is_none_or(|it| matches!(it, b' ' | b'\t' | b'}')) =>
            {
                push(index, index + 1, SPECIAL);
                index += 1;
            }
            _ => index += 1,
        }
    }
}
