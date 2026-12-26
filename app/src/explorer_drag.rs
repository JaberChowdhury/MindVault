//! What dragging a file out of the explorer into the editor writes.
//!
//! Obsidian's rule, as far as the vault model here can spell it: a note
//! becomes a wikilink, a file that paints becomes an embed, and a file
//! that does not becomes a wikilink to itself. The editor receives the
//! finished markdown ([`editor::FileDrop`]) — resolving duplicate
//! titles to a vault-relative path is this side's knowledge, the same
//! disambiguation the `[[` menu inserts ([`crate::wikilinks::target_for`]).

use crate::attachments::Kind;

/// The markdown a dragged note inserts: `[[Title]]`, or
/// `[[folder/Title]]` when `relative` disambiguates a shared title.
pub(crate) fn note_markdown(title: &str, relative: Option<&str>, wikilinks: bool) -> String {
    if wikilinks {
        format!("[[{}]]", relative.unwrap_or(title))
    } else {
        let path = format!("{}.md", relative.unwrap_or(title)).replace(' ', "%20");
        format!("[{title}]({path})")
    }
}

/// The markdown a dragged attachment inserts, by what it is: pictures,
/// PDFs, audio, video, canvases, bases and todo boards embed (`![[name]]` — the
/// embed painter resolves by name, as Obsidian does); anything else
/// links. Duplicate attachment names in different folders resolve to
/// whichever the embed painter finds first — the same ambiguity a
/// hand-typed `![[name]]` has here.
pub(crate) fn attachment_markdown(name: &str, kind: Kind, wikilinks: bool) -> String {
    if !wikilinks {
        let path = name.replace(' ', "%20");
        return match kind {
            Kind::Image
            | Kind::Pdf
            | Kind::Audio
            | Kind::Video
            | Kind::Canvas
            | Kind::Base
            | Kind::Todo => {
                format!("![{name}]({path})")
            }
            Kind::Archive | Kind::Other => format!("[{name}]({path})"),
        };
    }
    match kind {
        Kind::Image
        | Kind::Pdf
        | Kind::Audio
        | Kind::Video
        | Kind::Canvas
        | Kind::Base
        | Kind::Todo => {
            format!("![[{name}]]")
        }
        Kind::Archive | Kind::Other => format!("[[{name}]]"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_drag_writes_a_wikilink() {
        assert_eq!(note_markdown("Ideas", None, true), "[[Ideas]]");
        assert_eq!(
            note_markdown("Ideas", Some("projects/Ideas"), true),
            "[[projects/Ideas]]",
            "a shared title carries its folder"
        );
    }

    #[test]
    fn markdown_link_mode_writes_standard_links() {
        assert_eq!(
            note_markdown("My Note", Some("projects/My Note"), false),
            "[My Note](projects/My%20Note.md)"
        );
        assert_eq!(
            attachment_markdown("pic.png", Kind::Image, false),
            "![pic.png](pic.png)"
        );
    }

    #[test]
    fn a_paintable_attachment_drag_writes_an_embed() {
        for kind in [
            Kind::Image,
            Kind::Pdf,
            Kind::Audio,
            Kind::Video,
            Kind::Canvas,
            Kind::Base,
        ] {
            assert_eq!(attachment_markdown("pic.png", kind, true), "![[pic.png]]");
        }
    }

    #[test]
    fn an_unpaintable_attachment_drag_writes_a_link() {
        for kind in [Kind::Archive, Kind::Other] {
            assert_eq!(
                attachment_markdown("backup.zip", kind, true),
                "[[backup.zip]]"
            );
        }
    }
}
