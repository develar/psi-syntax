//! The shape of a label as Bazel writes it (bazel.build/concepts/labels), told from a word without resolving it:
//! which repository or package a label names is the caller's (accio's `crates/bazel/src/label.rs`).

/// Does a string read as a label rather than as a word: `//…`, `@x…`, `:x…`? A bare `name` is a label only where an
/// attribute holds one, which the caller decides.
pub fn shaped(s: &str) -> bool {
    let ident = |c: Option<char>| {
        c.is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '@' | '/' | '+' | '$'))
    };
    s.starts_with("//")
        || (s.starts_with('@') && ident(s[1..].chars().next()))
        || (s.starts_with(':') && ident(s[1..].chars().next()))
}

/// The package a label-shaped piece names when a value is joined to it: `"//p:" + x`, `"//p:%s" % x`, or `"//p" +
/// ":" + x`, the value after the package's `:`; empty for a label of the package it is written in (`":x" + v`,
/// `":x%s" % v`); None when the value may change the package or the repository (`"//" + x`, `x + "//p"`, `"//p" + x`).
pub fn package_of_join(piece: &str, after_value: bool, follows: Option<&str>) -> Option<String> {
    if after_value {
        return None;
    }
    if piece.starts_with(':') {
        return Some(String::new());
    }
    let (repo, rest) = piece.split_at(piece.find("//")?);
    if !repo.is_empty() && !repo.starts_with('@') {
        return None;
    }
    let pkg = match rest.split_once(':') {
        Some((p, _)) => p,
        None if follows.is_some_and(|f| f.starts_with(':')) => rest,
        None => return None,
    };
    (!pkg.contains(['{', '%'])).then(|| format!("{repo}{pkg}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes() {
        assert!(shaped("//a") && shaped("@x//:y") && shaped(":x") && shaped("//"));
        assert!(!shaped("a") && !shaped("@%s") && !shaped(":") && !shaped("/a") && !shaped("--add-opens"));
    }

    /// A join inside a package it names keeps the package; a package-relative one keeps its own package (empty); one
    /// that may change the package is computed.
    #[test]
    fn joins() {
        assert_eq!(package_of_join("//build/opts:", false, None).as_deref(), Some("//build/opts"));
        assert_eq!(package_of_join("//build/opts", false, Some(":")).as_deref(), Some("//build/opts"));
        assert_eq!(package_of_join("@c//p:%s", false, None).as_deref(), Some("@c//p"));
        assert_eq!(package_of_join(":jcef-files-", false, None).as_deref(), Some(""));
        assert_eq!(package_of_join(":files-%s", false, None).as_deref(), Some(""));
        assert_eq!(package_of_join(":x", true, None), None);
        assert_eq!(package_of_join("//", false, None), None);
        assert_eq!(package_of_join("//p", false, Some("/sub:x")), None);
        assert_eq!(package_of_join("//p:x", true, None), None);
    }
}
