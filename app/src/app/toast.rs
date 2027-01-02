//! Toast rendering + app integration. Queue/state-machine logic in
//! `crate::toast`; every notice/error/status call site funnels
//! through `push_notice` / `show_notice` / `show_error` /
//! `set_status`, so no plain blue status text remains. Retry
//! closures live in `NotesApp::toast_actions` keyed by the token
//! on the card; progress cards are upserted by a stable key.

use super::*;
use crate::toast::{Toast, ToastAction, ToastKind};

/// A retry (or similar) closure behind a toast action button.
/// Runs on the UI thread with full app access, exactly like the
/// button that originally started the operation.
pub(super) type ToastRetry = Box<dyn Fn(&mut NotesApp, &mut Context<NotesApp>)>;

impl NotesApp {
    fn now_ms() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    fn reduced_motion(&self) -> bool {
        self.settings.reduce_motion
    }

    /// Register a retry closure and return the action to attach to
    /// its toast. The registry entry is pruned once the card is
    /// gone (dismissed, expired, evicted or replaced by a dedupe).
    fn register_toast_action(
        &mut self,
        label: impl Into<String>,
        retry: impl Fn(&mut NotesApp, &mut Context<NotesApp>) + 'static,
    ) -> ToastAction {
        self.next_toast_action += 1;
        let token = self.next_toast_action;
        self.toast_actions.insert(token, Box::new(retry));
        ToastAction {
            label: label.into(),
            token,
        }
    }

    pub(super) fn prune_toast_actions(&mut self) {
        let live = self.toasts.live_action_tokens();
        self.toast_actions.retain(|token, _| live.contains(token));
    }

    /// Push a toast from a legacy one-line message (no `Context`
    /// needed — save paths without one still surface).
    pub(super) fn push_notice(&mut self, message: String) {
        let (title, detail, path) = crate::toast::parse_notice(&message);
        let lower = message.to_lowercase();
        let kind = if crate::toast::looks_like_error(&message) {
            ToastKind::Error
        } else if [
            "exported", "saved", "created", "renamed", "moved", "deleted", "synced", "copied",
            "imported", "restored", "updated", "done", "added", "removed",
        ]
        .iter()
        .any(|verb| lower.contains(verb))
        {
            ToastKind::Success
        } else {
            ToastKind::Info
        };
        let mut toast = Toast::new(kind, title, Self::now_ms());
        toast.detail = detail;
        toast.path = path;
        self.toasts.push(toast);
        self.prune_toast_actions();
    }

    pub(crate) fn show_notice(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.push_notice(message.into());
        self.arm_toast_timer(cx);
        cx.notify();
    }

    /// Explicit-kind toast (export success with file actions,
    /// progress for long operations).
    pub(crate) fn show_toast(
        &mut self,
        kind: ToastKind,
        title: impl Into<String>,
        detail: Option<String>,
        path: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let mut toast = Toast::new(kind, title, Self::now_ms());
        toast.detail = detail;
        toast.path = path;
        self.toasts.push(toast);
        self.prune_toast_actions();
        self.arm_toast_timer(cx);
        cx.notify();
    }

    pub(crate) fn show_error(
        &mut self,
        context: &str,
        error: &dyn std::fmt::Display,
        cx: &mut Context<Self>,
    ) {
        crate::diagnostics::error(context, error);
        let mut toast = Toast::new(ToastKind::Error, context, Self::now_ms());
        toast.detail = Some(error.to_string());
        self.toasts.push(toast);
        self.prune_toast_actions();
        cx.notify();
    }

    /// Error toast with a Retry button that re-runs the failed
    /// operation. Use wherever the failure is plausibly transient
    /// (network fetch, download, sync, export, backup) and the
    /// operation can be started again from here.
    pub(crate) fn show_error_retry(
        &mut self,
        context: &str,
        error: &dyn std::fmt::Display,
        retry: impl Fn(&mut NotesApp, &mut Context<NotesApp>) + 'static,
        cx: &mut Context<Self>,
    ) {
        crate::diagnostics::error(context, error);
        let action = self.register_toast_action("Retry", retry);
        let mut toast = Toast::new(ToastKind::Error, context, Self::now_ms());
        toast.detail = Some(error.to_string());
        toast.action = Some(action);
        self.toasts.push(toast);
        self.prune_toast_actions();
        cx.notify();
    }

    /// Create or update the progress card for a long operation.
    /// `frac: Some(0..=1)` renders a determinate bar + percent;
    /// `None` renders an indeterminate sliding bar. Repeat calls
    /// with the same `key` update the one card in place.
    pub(crate) fn progress_toast(
        &mut self,
        key: &'static str,
        title: impl Into<String>,
        detail: Option<String>,
        frac: Option<f32>,
        cx: &mut Context<Self>,
    ) {
        self.toasts
            .upsert_progress(key, title, detail, frac, Self::now_ms());
        self.prune_toast_actions();
        cx.notify();
    }

    /// End a progress card (the operation finished; raise the
    /// success/error toast right after).
    pub(crate) fn finish_progress_toast(&mut self, key: &'static str, cx: &mut Context<Self>) {
        let reduced = self.reduced_motion();
        self.toasts.finish_progress(key, Self::now_ms(), reduced);
        self.prune_toast_actions();
        self.arm_toast_timer(cx);
        cx.notify();
    }

    /// Dismiss one card (close button, file actions): slides/fades
    /// out, or vanishes instantly under reduced motion.
    pub(super) fn dismiss_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        let reduced = self.reduced_motion();
        if self.toasts.dismiss(id, Self::now_ms(), reduced) {
            self.prune_toast_actions();
            self.arm_toast_timer(cx);
            cx.notify();
        }
    }

    /// Fire a card's Retry action exactly once, then run the
    /// registered closure.
    fn run_toast_action(&mut self, id: u64, cx: &mut Context<Self>) {
        let reduced = self.reduced_motion();
        let Some(token) = self.toasts.take_action(id, Self::now_ms(), reduced) else {
            return;
        };
        let retry = self.toast_actions.remove(&token);
        self.prune_toast_actions();
        self.arm_toast_timer(cx);
        cx.notify();
        if let Some(retry) = retry {
            retry(self, cx);
        }
    }

    /// One wake-up at the earliest deadline (TTL expiry or leaving
    /// removal); re-arms itself while toasts remain. Each arm
    /// supersedes the previous via a generation counter, so a new
    /// toast with an earlier deadline is never stuck behind an old
    /// timer. Hovered cards contribute no deadline (pause-on-hover
    /// freezes their age in the queue).
    fn arm_toast_timer(&mut self, cx: &mut Context<Self>) {
        let now = Self::now_ms();
        let Some(deadline) = self.toasts.next_deadline_ms(now) else {
            return;
        };
        self.toast_timer_gen += 1;
        let generation = self.toast_timer_gen;
        let wait = deadline.saturating_sub(now).max(50);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(wait))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.toast_timer_gen != generation {
                    return; // superseded by a newer arm
                }
                let reduced = this.reduced_motion();
                if this.toasts.expire(Self::now_ms(), reduced) {
                    this.prune_toast_actions();
                    cx.notify();
                }
                this.arm_toast_timer(cx);
            });
        })
        .detach();
    }

    /// SHOT_TOAST=gaps seed: a labelled synthetic stack (progress
    /// determinate, error + Retry, success) rendered by the real
    /// toast code for screenshots. In-memory only; the Retry
    /// closure is a no-op and nothing persists.
    pub(super) fn seed_toast_shot(&mut self, cx: &mut Context<Self>) {
        self.progress_toast(
            "shot-download",
            "Downloading update…",
            Some("MindVault 0.1.2 · 7.4 MB of 12.0 MB".to_string()),
            Some(0.62),
            cx,
        );
        self.show_error_retry(
            "Link fetch failed",
            &"Could not reach example.com (network error). The link was saved; retry when you are back online.",
            |_, _| {},
            cx,
        );
        self.show_toast(
            ToastKind::Success,
            "Exported",
            Some("DBMS-Final.html · Downloads".to_string()),
            None,
            cx,
        );
    }

    /// Bottom-right toast stack overlay.
    pub(super) fn render_toasts(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if self.toasts.is_empty() {
            return gpui::div().into_any_element();
        }
        let reduced = self.reduced_motion();
        let now = Self::now_ms();
        let mut stack = stack::column()
            .gap(px(theme::layout::space_8()))
            .w(px(theme::layout::WIDTH_360));
        for toast in self.toasts.toasts() {
            let (icon, color) = match toast.kind {
                ToastKind::Success => (glyph::Check, theme.success),
                ToastKind::Info | ToastKind::Progress => (glyph::CircleQuestionMark, theme.accent),
                ToastKind::Error => (glyph::TriangleAlert, theme.danger),
            };
            let id = toast.id;
            let mut card = stack::column()
                .id(("toast", id))
                .gap(px(theme::layout::space_6()))
                .px(px(theme::layout::space_14()))
                .py(px(theme::layout::space_12()))
                .rounded(px(theme::corner::radius(12.0)))
                .bg(theme.modal_bg())
                .border_1()
                .border_color(theme.border)
                .shadow(theme::hig::Elevation::Dialog.shadows())
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    // Pause-on-hover: freeze this card's TTL while
                    // the pointer is on it; unhovering re-arms the
                    // wake-up for the preserved remainder.
                    this.toasts.set_hovered(id, *hovered, Self::now_ms());
                    if !*hovered {
                        this.arm_toast_timer(cx);
                    }
                }))
                .child(
                    stack::row()
                        .items_center()
                        .gap(px(theme::layout::space_8()))
                        .child(
                            ui::icons::icon(icon)
                                .size(crate::ui_tokens::icon_14())
                                .text_color(color),
                        )
                        .child(
                            gpui::div()
                                .flex_1()
                                .min_w_0()
                                .text_size(crate::ui_tokens::TEXT_BODY)
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme.text)
                                .truncate()
                                .child(toast.title.clone()),
                        )
                        .child(
                            theme
                                .icon_button(glyph::X, ButtonStyle::Ghost, None)
                                .id(("toast-close", id))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.dismiss_toast(id, cx);
                                })),
                        ),
                );
            if let Some(detail) = &toast.detail {
                card = card.child(
                    gpui::div()
                        .pl(px(theme::layout::space_22()))
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(theme.text_muted)
                        .child(detail.clone()),
                );
            }
            if toast.kind == ToastKind::Progress {
                card = card.child(progress_bar(toast, theme, reduced));
            }
            // Actions: Retry first when present; file toasts get
            // Open / Show in folder / Copy path; other errors get
            // Copy details.
            let mut actions = stack::row()
                .gap(px(theme::layout::space_6()))
                .pl(px(theme::layout::space_22()));
            let mut has_actions = false;
            if let Some(action) = &toast.action {
                has_actions = true;
                actions = actions.child(
                    theme
                        .button(action.label.clone(), ButtonStyle::Prominent, None)
                        .id(("toast-action", id))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.run_toast_action(id, cx);
                        })),
                );
            }
            if let Some(path) = &toast.path {
                has_actions = true;
                let open_path = path.clone();
                let reveal_path = path.clone();
                let copy_path = path.clone();
                actions = actions
                    .child(
                        theme
                            .button("Open file", ButtonStyle::Secondary, None)
                            .id(("toast-open", id))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.open_with_system(&open_path);
                                this.dismiss_toast(id, cx);
                            })),
                    )
                    .child(
                        theme
                            .button("Show in folder", ButtonStyle::Secondary, None)
                            .id(("toast-reveal", id))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.reveal_in_file_manager(&reveal_path, cx);
                                this.dismiss_toast(id, cx);
                            })),
                    )
                    .child(
                        theme
                            .button("Copy path", ButtonStyle::Secondary, None)
                            .id(("toast-copy-path", id))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    copy_path.display().to_string(),
                                ));
                                this.dismiss_toast(id, cx);
                            })),
                    );
            } else if toast.kind == ToastKind::Error {
                has_actions = true;
                let details = format!(
                    "{}{}",
                    toast.title,
                    toast
                        .detail
                        .as_ref()
                        .map(|d| format!(": {d}"))
                        .unwrap_or_default()
                );
                actions = actions.child(
                    theme
                        .button("Copy details", ButtonStyle::Secondary, None)
                        .id(("toast-copy-details", id))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(details.clone()));
                            this.dismiss_toast(id, cx);
                        })),
                );
            }
            if has_actions {
                card = card.child(actions);
            }
            // Slide/fade in on arrival, out on dismissal, from the
            // motion catalog. Reduced motion: no wrapper at all
            // (gpui would snap it anyway; leaving cards are removed
            // instantly by the queue in that mode).
            let card: AnyElement = if reduced {
                card.into_any_element()
            } else if let Some(frac) = toast.leaving_frac(now) {
                let eased = motion::TOAST_OUT.progress(frac);
                motion::toast_out(("toast-out", id), eased, card).into_any_element()
            } else {
                motion::toast_in(("toast-in", id), card).into_any_element()
            };
            stack = stack.child(card);
        }
        gpui::div()
            .absolute()
            .bottom(px(theme::layout::space_40()))
            .right(px(theme::layout::space_16()))
            .child(stack)
            .into_any_element()
    }
}

/// Progress bar row: determinate fill + percent, or an
/// indeterminate segment sliding across the track (static under
/// reduced motion).
fn progress_bar(toast: &Toast, theme: &Theme, reduced: bool) -> AnyElement {
    // Card 360 - padding 28 - indent 22 = 310 track width.
    const TRACK_W: f32 = 310.0;
    let track = gpui::div()
        .relative()
        .flex_1()
        .h(px(theme::layout::HEIGHT_4))
        .rounded(px(theme::layout::RADIUS_2))
        .bg(theme.surface_card)
        .overflow_hidden();
    let (track, percent) = match toast.progress {
        Some(frac) => {
            let frac = frac.clamp(0.0, 1.0);
            (
                track.child(
                    gpui::div()
                        .h_full()
                        .w(gpui::relative(frac))
                        .rounded(px(theme::layout::RADIUS_2))
                        .bg(theme.accent),
                ),
                Some(format!("{}%", (frac * 100.0).round() as u32)),
            )
        }
        None if reduced => (
            track.child(
                gpui::div()
                    .h_full()
                    .w(gpui::relative(0.35))
                    .rounded(px(theme::layout::RADIUS_2))
                    .bg(theme.accent),
            ),
            None,
        ),
        None => {
            use motion::AnimationExt as _;
            let segment = gpui::div()
                .absolute()
                .top(px(0.0))
                .h_full()
                .w(px(90.0))
                .rounded(px(theme::layout::RADIUS_2))
                .bg(theme.accent)
                .with_animation(
                    ("toast-progress", toast.id),
                    gpui::Animation::new(std::time::Duration::from_millis(1200))
                        .repeat()
                        .with_easing(|t| motion::EASE_IN_OUT.eval(t)),
                    |el, t| el.left(px(-90.0 + (TRACK_W + 90.0) * t)),
                );
            (track.child(segment), None)
        }
    };
    let mut row = stack::row()
        .items_center()
        .gap(px(theme::layout::space_8()))
        .ml(px(theme::layout::space_22()))
        .child(track);
    if let Some(percent) = percent {
        row = row.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .child(percent),
        );
    }
    row.into_any_element()
}
