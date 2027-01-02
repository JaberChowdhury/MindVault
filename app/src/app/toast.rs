//! Toast rendering + app integration. Queue logic in
//! `crate::toast`; every notice/error/status call site funnels
//! through `push_notice` / `show_notice` / `show_error` /
//! `set_status`, so no plain blue status text remains.

use super::*;
use crate::toast::{Toast, ToastKind};

impl NotesApp {
    fn now_ms() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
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
        self.toasts.push(Toast {
            id: 0,
            kind,
            title,
            detail,
            path,
            created_ms: Self::now_ms(),
            progress: None,
        });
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
        self.toasts.push(Toast {
            id: 0,
            kind,
            title: title.into(),
            detail,
            path,
            created_ms: Self::now_ms(),
            progress: None,
        });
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
        self.toasts.push(Toast {
            id: 0,
            kind: ToastKind::Error,
            title: context.to_string(),
            detail: Some(error.to_string()),
            path: None,
            created_ms: Self::now_ms(),
            progress: None,
        });
        cx.notify();
    }

    /// One wake-up at the earliest expiry; re-arms itself while
    /// toasts remain. Hovered toast pauses (deadline pushed out).
    fn arm_toast_timer(&mut self, cx: &mut Context<Self>) {
        if self.toast_timer_armed {
            return;
        }
        let Some(deadline) = self.toasts.next_deadline_ms() else {
            return;
        };
        self.toast_timer_armed = true;
        let wait = deadline.saturating_sub(Self::now_ms()).max(50);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(wait))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.toast_timer_armed = false;
                if this.toasts.expire(Self::now_ms(), this.toast_hovered) {
                    cx.notify();
                }
                this.arm_toast_timer(cx);
            });
        })
        .detach();
    }

    /// Bottom-right toast stack overlay.
    pub(super) fn render_toasts(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if self.toasts.is_empty() {
            return gpui::div().into_any_element();
        }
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
                    this.toast_hovered = if *hovered { Some(id) } else { None };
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
                                    this.toasts.dismiss(id);
                                    cx.notify();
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
                let frac = toast.progress.unwrap_or(0.35).clamp(0.0, 1.0);
                card = card.child(
                    gpui::div()
                        .ml(px(theme::layout::space_22()))
                        .h(px(theme::layout::HEIGHT_4))
                        .rounded(px(theme::layout::RADIUS_2))
                        .bg(theme.surface_card)
                        .child(
                            gpui::div()
                                .h_full()
                                .w(px(300.0 * frac))
                                .rounded(px(theme::layout::RADIUS_2))
                                .bg(theme.accent),
                        ),
                );
            }
            // Actions: file toasts get Open / Show in folder /
            // Copy path; errors get Copy details.
            let mut actions = stack::row()
                .gap(px(theme::layout::space_6()))
                .pl(px(theme::layout::space_22()));
            let mut has_actions = false;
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
                                this.toasts.dismiss(id);
                                cx.notify();
                            })),
                    )
                    .child(
                        theme
                            .button("Show in folder", ButtonStyle::Secondary, None)
                            .id(("toast-reveal", id))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.reveal_in_file_manager(&reveal_path, cx);
                                this.toasts.dismiss(id);
                                cx.notify();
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
                                this.toasts.dismiss(id);
                                cx.notify();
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
                            this.toasts.dismiss(id);
                            cx.notify();
                        })),
                );
            }
            if has_actions {
                card = card.child(actions);
            }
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
