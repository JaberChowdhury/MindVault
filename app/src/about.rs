//! About surface data: the embedded changelog (Wave 14).
//!
//! `CHANGELOG.md` at the repo root is the single source of truth
//! for release notes; it is embedded with `include_str!` and
//! parsed here into releases → sections → bullets for
//! Settings → About → Changelog. The version shown next to it is
//! always the real build version (`CARGO_PKG_VERSION`, via
//! `update::current_version`) — never a string typed into the UI,
//! so the coordinator's version bump is the only edit a release
//! needs.

/// The changelog bundled with this build.
pub(crate) const CHANGELOG: &str = include_str!("../../CHANGELOG.md");

/// One `## [version] - date` block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReleaseNotes {
    /// `Unreleased`, `0.0.1`, … (brackets stripped).
    pub(crate) version: String,
    /// ISO date after the dash, when present (`2026-12-22`).
    pub(crate) date: Option<String>,
    /// `(heading, bullets)` per `###` section, in file order.
    /// Bullets before any heading land in an empty-heading section.
    pub(crate) sections: Vec<(String, Vec<String>)>,
}

/// Parse Keep-a-Changelog markdown. Deliberately forgiving:
/// prose outside release blocks is ignored, wrapped bullet lines
/// are folded into their bullet, and a malformed heading degrades
/// to a version-only entry instead of dropping the release.
pub(crate) fn parse_changelog(text: &str) -> Vec<ReleaseNotes> {
    let mut releases: Vec<ReleaseNotes> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_end();
        if let Some(heading) = trimmed.strip_prefix("## ") {
            let heading = heading.trim();
            // `## [0.0.1] - 2026-12-22` or `## [Unreleased]`.
            let (version, rest) = match heading.strip_prefix('[') {
                Some(after) => match after.split_once(']') {
                    Some((version, rest)) => (version.trim().to_string(), rest.trim()),
                    None => (heading.to_string(), ""),
                },
                None => (heading.to_string(), ""),
            };
            let date = rest
                .strip_prefix('-')
                .map(str::trim)
                .filter(|date| !date.is_empty())
                .map(str::to_string);
            releases.push(ReleaseNotes {
                version,
                date,
                sections: Vec::new(),
            });
        } else if let Some(section) = trimmed.strip_prefix("### ") {
            if let Some(release) = releases.last_mut() {
                release
                    .sections
                    .push((section.trim().to_string(), Vec::new()));
            }
        } else if let Some(bullet) = trimmed.trim_start().strip_prefix("- ") {
            if let Some(release) = releases.last_mut() {
                if release.sections.is_empty() {
                    release.sections.push((String::new(), Vec::new()));
                }
                if let Some((_, bullets)) = release.sections.last_mut() {
                    bullets.push(bullet.trim().to_string());
                }
            }
        } else if trimmed.starts_with("  ") && !trimmed.trim().is_empty() {
            // Wrapped bullet continuation.
            if let Some(release) = releases.last_mut()
                && let Some((_, bullets)) = release.sections.last_mut()
                && let Some(last) = bullets.last_mut()
            {
                last.push(' ');
                last.push_str(trimmed.trim());
            }
        }
    }
    releases
}

/// The embedded changelog, newest first (file order).
pub(crate) fn releases() -> Vec<ReleaseNotes> {
    parse_changelog(CHANGELOG)
}

/// Split an ISO `YYYY-MM-DD` changelog date for locale
/// formatting; `None` for anything else (the raw string is shown).
pub(crate) fn iso_date_parts(date: &str) -> Option<(i32, u32, u32)> {
    let mut parts = date.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some((year, month, day))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn embedded_changelog_parses_with_unreleased_first() {
        let releases = releases();
        assert!(releases.len() >= 2, "expected Unreleased + a release");
        assert_eq!(releases[0].version, "Unreleased");
        assert!(releases[0].date.is_none());
        // Unreleased may be empty right after a release is cut
        // (its bullets move into the version section).
        let latest = &releases[1];
        assert!(
            latest
                .sections
                .iter()
                .any(|(_, bullets)| !bullets.is_empty()),
            "latest release must carry generated bullets (script/changelog.py)"
        );
        let first = releases.last().expect("a first release");
        assert_eq!(first.version, "0.0.1");
        assert_eq!(first.date.as_deref(), Some("2026-12-22"));
        assert!(
            first
                .sections
                .iter()
                .flat_map(|(_, bullets)| bullets)
                .any(|bullet| bullet.contains("First release")),
            "0.0.1 notes missing: {first:?}"
        );
    }

    #[test]
    fn parser_folds_wrapped_bullets_and_ignores_prose() {
        let parsed = parse_changelog(
            "# Changelog\n\nIntro prose.\n\n## [1.2.0] - 2027-01-02\n\n### Fixed\n\n- A bug\n  wrapped here.\n- Another.\n\n## [1.1.0]\n\n- No section bullet.\n",
        );
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].version, "1.2.0");
        assert_eq!(parsed[0].date.as_deref(), Some("2027-01-02"));
        assert_eq!(
            parsed[0].sections,
            vec![(
                "Fixed".to_string(),
                vec!["A bug wrapped here.".to_string(), "Another.".to_string()]
            )]
        );
        assert_eq!(parsed[1].date, None);
        assert_eq!(
            parsed[1].sections,
            vec![(String::new(), vec!["No section bullet.".to_string()])]
        );
    }

    #[test]
    fn iso_dates_split_for_locale_formatting() {
        assert_eq!(iso_date_parts("2026-12-22"), Some((2026, 12, 22)));
        assert_eq!(iso_date_parts("2026-13-01"), None);
        assert_eq!(iso_date_parts("soon"), None);
        assert_eq!(iso_date_parts("2026-12-22-extra"), None);
    }
}
