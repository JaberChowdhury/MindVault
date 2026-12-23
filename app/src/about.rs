//! About/Updates surface data: the embedded changelog (Wave 14).
//!
//! `CHANGELOG.md` at the repo root is the single source of truth
//! for release notes; it is embedded with `include_str!` and the
//! newest releases are sliced out as raw markdown for rendering
//! with our own markdown renderer in Settings -> Updates/About.

/// The changelog bundled with this build.
pub(crate) const CHANGELOG: &str = include_str!("../../CHANGELOG.md");

/// Raw markdown of the newest `limit` releases (`## [version]`
/// blocks, newest first in file order).
pub(crate) fn changelog_markdown(limit: usize) -> String {
    let mut seen = 0;
    let mut out = String::new();
    for line in CHANGELOG.lines() {
        if line.starts_with("## ") {
            seen += 1;
            if seen > limit {
                break;
            }
        }
        if seen >= 1 {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn changelog_markdown_slices_newest_releases() {
        let md = changelog_markdown(2);
        assert!(md.contains("## [Unreleased]"), "{md}");
        assert_eq!(
            md.matches("\n## [").count() + usize::from(md.starts_with("## [")),
            2
        );
        assert!(!md.contains("First release"), "{md}");
        // The full embedded changelog reaches the first release.
        let all = changelog_markdown(usize::MAX);
        assert!(all.contains("## [0.0.1]"), "first release missing");
        assert!(all.contains("First release"), "0.0.1 notes missing");
    }
}
