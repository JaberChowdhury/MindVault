//! Toast / snackbar system (MD 2026-12-26, upgraded 2027-01-02):
//! replaces plain blue status-bar notice text with professional
//! themed cards — slide/fade in and out, a Retry action where the
//! failed operation can run again, progress bars for long
//! operations, pause-on-hover, dedupe and a capped stack.
//!
//! Pure queue/state-machine logic here (dedupe, cap, expiry, hover
//! pause accounting, leaving phase, progress upserts, one-shot
//! action tokens) so it unit-tests without GPUI; rendering and the
//! retry-closure registry live in `app/toast.rs`. Every former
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

/// A one-shot action button on a toast (Retry). The closure itself
/// lives in the app's registry keyed by `token`; the queue only
/// hands the token out once ([`ToastQueue::take_action`]), so a
/// double-click can never fire the retry twice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ToastAction {
    pub(crate) label: String,
    pub(crate) token: u64,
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
    /// Stable key for a long operation's progress toast, so repeat
    /// updates land on the same card instead of stacking new ones.
    pub(crate) progress_key: Option<&'static str>,
    /// Retry (or similar) action button, when the operation that
    /// produced this toast can be run again.
    pub(crate) action: Option<ToastAction>,
    /// Total hovered time before the current hover, excluded from
    /// the auto-dismiss age (pause-on-hover).
    pub(crate) paused_ms: u64,
    /// When the current hover started, if hovered right now.
    pub(crate) hover_since_ms: Option<u64>,
    /// When the exit animation started; the card is removed once
    /// [`EXIT_MS`] has elapsed. `None` = fully live.
    pub(crate) leaving_since_ms: Option<u64>,
}

/// Exit-animation span, from the motion catalog so the queue's
/// removal time and the rendered slide/fade can never drift apart.
pub(crate) const EXIT_MS: u64 = motion::TOAST_OUT.duration_ms;

impl Toast {
    pub(crate) fn new(kind: ToastKind, title: impl Into<String>, created_ms: u64) -> Self {
        Self {
            id: 0,
            kind,
            title: title.into(),
            detail: None,
            path: None,
            created_ms,
            progress: None,
            progress_key: None,
            action: None,
            paused_ms: 0,
            hover_since_ms: None,
            leaving_since_ms: None,
        }
    }

    /// Auto-dismiss delay; errors and progress stay until closed /
    /// replaced.
    pub(crate) fn ttl_ms(&self) -> Option<u64> {
        match self.kind {
            ToastKind::Success | ToastKind::Info => Some(6_000),
            ToastKind::Error | ToastKind::Progress => None,
        }
    }

    pub(crate) fn is_leaving(&self) -> bool {
        self.leaving_since_ms.is_some()
    }

    /// Age that counts against the TTL: wall age minus every
    /// hovered stretch, including the one in progress.
    pub(crate) fn effective_age_ms(&self, now_ms: u64) -> u64 {
        let hovering = self
            .hover_since_ms
            .map(|since| now_ms.saturating_sub(since))
            .unwrap_or(0);
        now_ms
            .saturating_sub(self.created_ms)
            .saturating_sub(self.paused_ms)
            .saturating_sub(hovering)
    }

    /// Raw (uneased) exit progress 0..=1, or `None` while live.
    /// Rendering eases it through `motion::TOAST_OUT`.
    pub(crate) fn leaving_frac(&self, now_ms: u64) -> Option<f32> {
        self.leaving_since_ms.map(|since| {
            (now_ms.saturating_sub(since) as f32 / EXIT_MS.max(1) as f32).clamp(0.0, 1.0)
        })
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
    /// timer and adopts the newest action/progress instead of
    /// stacking copies) and capping the live stack — oldest
    /// non-error drops first, errors are kept longest. Leaving
    /// cards don't count against the cap and never dedupe-match:
    /// re-raising a message that is animating out shows a fresh
    /// card.
    pub(crate) fn push(&mut self, mut toast: Toast) -> u64 {
        toast.progress = toast.progress.map(|frac| frac.clamp(0.0, 1.0));
        if let Some(existing) = self.toasts.iter_mut().find(|t| {
            !t.is_leaving()
                && t.title == toast.title
                && t.detail == toast.detail
                && t.kind == toast.kind
        }) {
            existing.created_ms = toast.created_ms;
            existing.paused_ms = 0;
            existing.hover_since_ms = None;
            if toast.path.is_some() {
                existing.path = toast.path.take();
            }
            if toast.action.is_some() {
                existing.action = toast.action.take();
            }
            if toast.progress.is_some() || toast.progress_key.is_some() {
                existing.progress = toast.progress;
                existing.progress_key = toast.progress_key;
            }
            return existing.id;
        }
        self.next_id += 1;
        toast.id = self.next_id;
        let id = toast.id;
        self.toasts.push(toast);
        while self.toasts.iter().filter(|t| !t.is_leaving()).count() > MAX_TOASTS {
            let drop_at = self
                .toasts
                .iter()
                .position(|t| !t.is_leaving() && t.kind != ToastKind::Error)
                .or_else(|| self.toasts.iter().position(|t| !t.is_leaving()));
            match drop_at {
                Some(at) => {
                    self.toasts.remove(at);
                }
                None => break,
            }
        }
        id
    }

    /// Create or update the progress card for `key`. Repeat calls
    /// update title/detail/fraction in place — a download polling
    /// every 400ms stays one card. `frac: None` = indeterminate.
    pub(crate) fn upsert_progress(
        &mut self,
        key: &'static str,
        title: impl Into<String>,
        detail: Option<String>,
        frac: Option<f32>,
        now_ms: u64,
    ) -> u64 {
        let title = title.into();
        let frac = frac.map(|f| f.clamp(0.0, 1.0));
        if let Some(existing) = self
            .toasts
            .iter_mut()
            .find(|t| !t.is_leaving() && t.progress_key == Some(key))
        {
            existing.title = title;
            existing.detail = detail;
            existing.progress = frac;
            return existing.id;
        }
        let mut toast = Toast::new(ToastKind::Progress, title, now_ms);
        toast.detail = detail;
        toast.progress = frac;
        toast.progress_key = Some(key);
        self.push(toast)
    }

    /// End a progress card (operation finished; the caller usually
    /// raises the success/error toast right after).
    pub(crate) fn finish_progress(&mut self, key: &'static str, now_ms: u64, reduced: bool) {
        let ids: Vec<u64> = self
            .toasts
            .iter()
            .filter(|t| t.progress_key == Some(key))
            .map(|t| t.id)
            .collect();
        for id in ids {
            self.dismiss(id, now_ms, reduced);
        }
    }

    /// Dismiss one card: it slides/fades out over [`EXIT_MS`], or
    /// vanishes instantly under reduced motion. Returns true when
    /// anything changed.
    pub(crate) fn dismiss(&mut self, id: u64, now_ms: u64, reduced: bool) -> bool {
        if reduced {
            let before = self.toasts.len();
            self.toasts.retain(|t| t.id != id);
            return self.toasts.len() != before;
        }
        match self.toasts.iter_mut().find(|t| t.id == id) {
            Some(toast) if !toast.is_leaving() => {
                toast.leaving_since_ms = Some(now_ms);
                toast.hover_since_ms = None;
                true
            }
            _ => false,
        }
    }

    /// Fire a card's action exactly once: returns its registry
    /// token and dismisses the card. A second call (double-click,
    /// stale render) returns `None`.
    pub(crate) fn take_action(&mut self, id: u64, now_ms: u64, reduced: bool) -> Option<u64> {
        let toast = self
            .toasts
            .iter_mut()
            .find(|t| t.id == id && !t.is_leaving())?;
        let token = toast.action.take()?.token;
        self.dismiss(id, now_ms, reduced);
        Some(token)
    }

    /// Tokens whose closures the app registry must keep; anything
    /// else there is dead (dismissed, expired, evicted, replaced
    /// by a dedupe) and gets pruned.
    pub(crate) fn live_action_tokens(&self) -> Vec<u64> {
        self.toasts
            .iter()
            .filter(|t| !t.is_leaving())
            .filter_map(|t| t.action.as_ref().map(|a| a.token))
            .collect()
    }

    /// Pause-on-hover: hovering freezes the auto-dismiss age;
    /// unhovering banks the hovered stretch into `paused_ms` so
    /// the remaining TTL is preserved, not restarted.
    pub(crate) fn set_hovered(&mut self, id: u64, hovered: bool, now_ms: u64) {
        let Some(toast) = self.toasts.iter_mut().find(|t| t.id == id) else {
            return;
        };
        if toast.is_leaving() {
            return;
        }
        match (hovered, toast.hover_since_ms) {
            (true, None) => toast.hover_since_ms = Some(now_ms),
            (false, Some(since)) => {
                toast.paused_ms += now_ms.saturating_sub(since);
                toast.hover_since_ms = None;
            }
            _ => {}
        }
    }

    /// Advance the state machine: live cards past their TTL start
    /// leaving (or vanish instantly under reduced motion), leaving
    /// cards past [`EXIT_MS`] are removed. Hovered cards never
    /// expire mid-hover — their effective age is frozen. Returns
    /// true when anything changed.
    pub(crate) fn expire(&mut self, now_ms: u64, reduced: bool) -> bool {
        let mut changed = false;
        for toast in &mut self.toasts {
            if toast.is_leaving() {
                continue;
            }
            if let Some(ttl) = toast.ttl_ms()
                && toast.effective_age_ms(now_ms) >= ttl
            {
                toast.leaving_since_ms = Some(now_ms);
                toast.hover_since_ms = None;
                changed = true;
            }
        }
        let before = self.toasts.len();
        self.toasts.retain(|t| match t.leaving_since_ms {
            Some(since) => !reduced && now_ms.saturating_sub(since) < EXIT_MS,
            None => true,
        });
        changed || self.toasts.len() != before
    }

    /// Earliest moment [`expire`](Self::expire) could change
    /// anything, for scheduling one wake-up timer. A hovered card
    /// contributes no deadline (its age is frozen); leaving cards
    /// contribute their removal time.
    pub(crate) fn next_deadline_ms(&self, _now_ms: u64) -> Option<u64> {
        self.toasts
            .iter()
            .filter_map(|t| {
                if let Some(since) = t.leaving_since_ms {
                    return Some(since + EXIT_MS);
                }
                if t.hover_since_ms.is_some() {
                    return None;
                }
                t.ttl_ms().map(|ttl| t.created_ms + t.paused_ms + ttl)
            })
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
        Toast::new(kind, title, created_ms)
    }

    fn retry_toast(title: &str, created_ms: u64, token: u64) -> Toast {
        let mut toast = Toast::new(ToastKind::Error, title, created_ms);
        toast.action = Some(ToastAction {
            label: "Retry".to_string(),
            token,
        });
        toast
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
    fn expiry_success_6s_error_sticky_leaving_then_removed() {
        let mut queue = ToastQueue::default();
        queue.push(toast(ToastKind::Success, "Saved", 0));
        queue.push(toast(ToastKind::Error, "Failed", 0));
        assert!(!queue.expire(5_999, false));
        // At the TTL the card starts leaving, it is not gone yet.
        assert!(queue.expire(6_000, false));
        assert_eq!(queue.toasts().len(), 2);
        assert!(queue.toasts()[0].is_leaving());
        assert_eq!(queue.toasts()[0].leaving_frac(6_000), Some(0.0));
        let mid = queue.toasts()[0].leaving_frac(6_000 + EXIT_MS / 2).unwrap();
        assert!(mid > 0.4 && mid < 0.6);
        assert_eq!(
            queue.next_deadline_ms(6_000),
            Some(6_000 + EXIT_MS),
            "only the leaving removal is scheduled; the error is sticky"
        );
        assert!(!queue.expire(6_000 + EXIT_MS - 1, false));
        assert!(queue.expire(6_000 + EXIT_MS, false));
        assert_eq!(queue.toasts().len(), 1);
        assert_eq!(queue.toasts()[0].kind, ToastKind::Error);
        assert_eq!(queue.next_deadline_ms(7_000), None);
    }

    #[test]
    fn reduced_motion_dismiss_and_expire_are_instant() {
        let mut queue = ToastQueue::default();
        let ok = queue.push(toast(ToastKind::Success, "Saved", 0));
        queue.push(toast(ToastKind::Info, "Note", 0));
        assert!(queue.dismiss(ok, 100, true));
        assert_eq!(queue.toasts().len(), 1);
        assert!(queue.expire(6_000, true));
        assert!(queue.is_empty());
    }

    #[test]
    fn hover_pauses_and_preserves_remaining_ttl() {
        let mut queue = ToastQueue::default();
        let ok = queue.push(toast(ToastKind::Success, "Saved", 0));
        // Hover at 1s, hold for 9s of wall time: age stays 1s.
        queue.set_hovered(ok, true, 1_000);
        assert_eq!(queue.next_deadline_ms(2_000), None, "hovered: no deadline");
        assert!(!queue.expire(10_000, false));
        queue.set_hovered(ok, false, 10_000);
        assert_eq!(queue.toasts()[0].paused_ms, 9_000);
        assert_eq!(queue.next_deadline_ms(10_000), Some(15_000));
        // A second hover banks more paused time.
        queue.set_hovered(ok, true, 12_000);
        queue.set_hovered(ok, false, 14_000);
        assert_eq!(queue.toasts()[0].paused_ms, 11_000);
        assert!(!queue.expire(16_999, false));
        assert!(queue.expire(17_000, false));
        assert!(queue.toasts()[0].is_leaving());
    }

    #[test]
    fn dismiss_marks_leaving_and_leaving_does_not_count_against_cap() {
        let mut queue = ToastQueue::default();
        let a = queue.push(toast(ToastKind::Info, "a", 0));
        queue.push(toast(ToastKind::Info, "b", 0));
        queue.push(toast(ToastKind::Info, "c", 0));
        assert!(queue.dismiss(a, 100, false));
        assert!(!queue.dismiss(a, 100, false), "already leaving");
        // A fourth live card fits beside the leaving one.
        queue.push(toast(ToastKind::Info, "d", 100));
        let live: Vec<&str> = queue
            .toasts()
            .iter()
            .filter(|t| !t.is_leaving())
            .map(|t| t.title.as_str())
            .collect();
        assert_eq!(live, ["b", "c", "d"]);
        // Re-raising the leaving message makes a fresh card.
        let a2 = queue.push(toast(ToastKind::Info, "a", 100));
        assert_ne!(a, a2);
    }

    #[test]
    fn progress_upsert_updates_one_card_and_clamps() {
        let mut queue = ToastQueue::default();
        let id = queue.upsert_progress("dl", "Downloading…", Some("v1".into()), Some(0.1), 0);
        let again = queue.upsert_progress("dl", "Downloading…", Some("v1".into()), Some(0.62), 400);
        assert_eq!(id, again);
        assert_eq!(queue.toasts().len(), 1);
        assert_eq!(queue.toasts()[0].progress, Some(0.62));
        queue.upsert_progress("dl", "Installing…", None, None, 800);
        assert_eq!(queue.toasts()[0].title, "Installing…");
        assert_eq!(queue.toasts()[0].progress, None, "indeterminate");
        queue.upsert_progress("dl", "Installing…", None, Some(1.7), 900);
        assert_eq!(queue.toasts()[0].progress, Some(1.0), "clamped");
        // Progress never auto-expires; finish starts the exit.
        assert!(!queue.expire(60_000, false));
        queue.finish_progress("dl", 60_000, false);
        assert!(queue.toasts()[0].is_leaving());
        assert!(queue.expire(60_000 + EXIT_MS, false));
        assert!(queue.is_empty());
    }

    #[test]
    fn retry_action_fires_exactly_once() {
        let mut queue = ToastQueue::default();
        let id = queue.push(retry_toast("Download failed", 0, 42));
        assert_eq!(queue.live_action_tokens(), [42]);
        assert_eq!(queue.take_action(id, 100, false), Some(42));
        assert!(queue.toasts()[0].is_leaving(), "firing dismisses the card");
        assert_eq!(queue.take_action(id, 100, false), None, "no double-fire");
        assert!(queue.live_action_tokens().is_empty());
    }

    #[test]
    fn dedupe_adopts_newest_retry_action() {
        let mut queue = ToastQueue::default();
        let first = queue.push(retry_toast("Sync failed", 0, 1));
        let again = queue.push(retry_toast("Sync failed", 5_000, 2));
        assert_eq!(first, again);
        assert_eq!(queue.live_action_tokens(), [2], "old token is prunable");
        assert_eq!(queue.take_action(first, 5_100, true), Some(2));
        assert!(queue.is_empty(), "reduced motion removes instantly");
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
