//! Toast / snackbar system (MD 2026-12-26): replaces plain blue
//! status-bar notice text with professional themed cards.
//!
//! Pure queue logic here (dedupe, cap, expiry) so it unit-tests
//! without GPUI; rendering lives in `app/toast.rs`. Every former
//! `show_notice` / `show_error` / `set_status` call site funnels
//! into this queue, so the whole app gets toasts at once.

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToastKind {
    Success,
    Info,
    Error,
    Progress,
}

#[derive(Clone, Debug)]
pub(crate) struct Toast {
    pub(crate) id: u64,
    pub(crate) kind: ToastKind,
    pub(crate) title: String,
    pub(crate) detail: Option<String>,
    /// File the toast is about (export target etc.) — enables
    /// Open / Show in folder / Copy path actions.
    pub(crate) path: Option<PathBuf>,
    pub(crate) created_ms: u64,
    /// 0..=1 for determinate progress, `None` = indeterminate bar.
    pub(crate) progress: Option<f32>,
}

impl Toast {
    /// Auto-dismiss delay; errors and progress stay until closed /
    /// replaced.
    pub(crate) fn ttl_ms(&self) -> Option<u64> {
        match self.kind {
            ToastKind::Success | ToastKind::Info => Some(6_000),
            ToastKind::Error | ToastKind::Progress => None,
        }
    }
}

pub(crate) const MAX_TOASTS: usize = 3;

#[derive(Default)]
pub(crate) struct ToastQueue {
    toasts: Vec<Toast>,
    next_id: u64,
}

impl ToastQueue {
    pub(crate) fn toasts(&self) -> &[Toast] {
        &self.toasts
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.toasts.is_empty()
    }

    /// Push, deduping an identical title+detail (refreshes its
    /// timer instead of stacking copies) and capping the stack —
    /// oldest non-error drops first, errors are kept longest.
    pub(crate) fn push(&mut self, mut toast: Toast) -> u64 {
        if let Some(existing) = self
            .toasts
            .iter_mut()
            .find(|t| t.title == toast.title && t.detail == toast.detail && t.kind == toast.kind)
        {
            existing.created_ms = toast.created_ms;
            existing.path = toast.path.take().or(existing.path.take());
            return existing.id;
        }
        self.next_id += 1;
        toast.id = self.next_id;
        let id = toast.id;
        self.toasts.push(toast);
        while self.toasts.len() > MAX_TOASTS {
            let drop_at = self
                .toasts
                .iter()
                .position(|t| t.kind != ToastKind::Error)
                .unwrap_or(0);
            self.toasts.remove(drop_at);
        }
        id
    }

    pub(crate) fn dismiss(&mut self, id: u64) {
        self.toasts.retain(|t| t.id != id);
    }

    pub(crate) fn dismiss_progress(&mut self, title: &str) {
        self.toasts
            .retain(|t| !(t.kind == ToastKind::Progress && t.title == title));
    }

    /// Drop expired toasts; the hovered one pauses (its timer is
    /// refreshed by the caller while hovered). Returns true when
    /// anything changed.
    pub(crate) fn expire(&mut self, now_ms: u64, hovered: Option<u64>) -> bool {
        let before = self.toasts.len();
        self.toasts.retain(|t| {
            Some(t.id) == hovered
                || t.ttl_ms()
                    .is_none_or(|ttl| now_ms.saturating_sub(t.created_ms) < ttl)
        });
        self.toasts.len() != before
    }

    /// Earliest expiry deadline, for scheduling one wake-up timer.
    pub(crate) fn next_deadline_ms(&self) -> Option<u64> {
        self.toasts
            .iter()
            .filter_map(|t| t.ttl_ms().map(|ttl| t.created_ms + ttl))
            .min()
    }
}

/// Does this message read as a failure? `show_notice` call sites
/// mix successes and failures in one string channel.
pub(crate) fn looks_like_error(message: &str) -> bool {
    let lower = message.to_lowercase();
    [
        "failed",
        "could not",
        "couldn't",
        "unable",
        "error",
        "not found",
        "permission denied",
        "invalid",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Split a legacy one-line notice into (title, detail, path).
/// "Exported DBMS … to /home/jaber/Downloads/x.html" becomes
/// title "Exported", detail "x.html · Downloads", path set — never
/// a raw full-path dump as the headline.
pub(crate) fn parse_notice(message: &str) -> (String, Option<String>, Option<PathBuf>) {
    let message = message.trim();
    // Trailing absolute/relative path after " to " / ": ".
    for sep in [" to ", ": "] {
        if let Some((head, tail)) = message.rsplit_once(sep) {
            let tail = tail.trim().trim_end_matches('.');
            let looks_path =
                (tail.starts_with('/') || tail.starts_with("~/")) && !tail.contains(' ');
            if looks_path {
                let path = PathBuf::from(tail);
                let file = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| tail.to_string());
                let folder = path
                    .parent()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned());
                let detail = match folder {
                    Some(folder) => format!("{file} · {folder}"),
                    None => file,
                };
                // "Exported <long note title>" → just the verb;
                // the filename carries the specifics.
                let title = if head.len() > 42 {
                    head.split_whitespace().next().unwrap_or(head).to_string()
                } else {
                    head.to_string()
                };
                return (title, Some(detail), Some(path));
            }
        }
    }
    // Long messages: first sentence is the title, rest is detail.
    if message.len() > 64
        && let Some((first, rest)) = message.split_once(". ")
    {
        return (
            first.trim_end_matches('.').to_string(),
            Some(rest.trim().to_string()),
            None,
        );
    }
    (message.to_string(), None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toast(kind: ToastKind, title: &str, created_ms: u64) -> Toast {
        Toast {
            id: 0,
            kind,
            title: title.to_string(),
            detail: None,
            path: None,
            created_ms,
            progress: None,
        }
    }

    #[test]
    fn dedupe_refreshes_instead_of_stacking() {
        let mut queue = ToastQueue::default();
        let first = queue.push(toast(ToastKind::Success, "Exported", 0));
        let again = queue.push(toast(ToastKind::Success, "Exported", 5_000));
        assert_eq!(first, again);
        assert_eq!(queue.toasts().len(), 1);
        assert_eq!(queue.toasts()[0].created_ms, 5_000);
    }

    #[test]
    fn cap_drops_oldest_non_error_first() {
        let mut queue = ToastQueue::default();
        queue.push(toast(ToastKind::Error, "Boom", 0));
        for i in 0..4 {
            queue.push(toast(ToastKind::Info, &format!("n{i}"), i));
        }
        assert_eq!(queue.toasts().len(), MAX_TOASTS);
        assert!(queue.toasts().iter().any(|t| t.title == "Boom"));
    }

    #[test]
    fn expiry_success_6s_error_sticky_hover_pauses() {
        let mut queue = ToastQueue::default();
        let ok = queue.push(toast(ToastKind::Success, "Saved", 0));
        queue.push(toast(ToastKind::Error, "Failed", 0));
        assert!(!queue.expire(5_999, None));
        assert!(!queue.expire(6_000, Some(ok))); // hovered: paused, nothing dropped
        assert_eq!(queue.toasts().len(), 2);
        assert!(queue.expire(6_000, None));
        assert_eq!(queue.toasts().len(), 1);
        assert_eq!(queue.toasts()[0].kind, ToastKind::Error);
        assert_eq!(queue.next_deadline_ms(), None);
    }

    #[test]
    fn parse_export_notice() {
        let (title, detail, path) = parse_notice(
            "Exported DBMS Final Exam Summer 2026 - Solutions to /home/jaber/Downloads/DBMS.html",
        );
        assert_eq!(title, "Exported");
        assert_eq!(detail.as_deref(), Some("DBMS.html · Downloads"));
        assert_eq!(path, Some(PathBuf::from("/home/jaber/Downloads/DBMS.html")));
        let (title, detail, path) = parse_notice("Vault synced");
        assert_eq!(title, "Vault synced");
        assert!(detail.is_none() && path.is_none());
        assert!(looks_like_error("Export failed: disk full"));
        assert!(!looks_like_error("Exported to /tmp/x.html"));
    }
}
