//! [`HoverCard`] — the richer sibling of [`crate::tooltip::Tooltip`]: a card
//! that opens on hover and can itself be hovered, for a preview the pointer
//! can travel into (a profile, a link target, a definition).
//!
//! Mount with [`HoverCardExt::with_hover_card`]. Set the delay on the trigger
//! with `.tooltip_show_delay(..)`.
//!
//! ```ignore
//! use ui::hover_card::{HoverCard, HoverCardExt as _};
//!
//! div()
//!     .id("clearloop")
//!     .with_hover_card(|window, cx| {
//!         HoverCard::summary("clearloop", "Builds desktop software in Rust.", window, cx)
//!     })
//!     .child("@clearloop")
//! ```

use std::time::Duration;

use gpui::{
    AnyElement, AnyView, App, Context, InteractiveText, IntoElement, SharedString,
    StatefulInteractiveElement, Window, div, prelude::*, px,
};

use crate::{floating::HoverLayer, popover, surface, widgets::Content};
use theme::{TextStyle, Theme, Typeset};

pub trait HoverCardExt: StatefulInteractiveElement + Sized {
    /// Mount a hover card on this trigger. The card blocks the mouse beneath it.
    #[allow(clippy::disallowed_methods)]
    fn with_hover_card(self, build: impl Fn(&mut Window, &mut App) -> AnyView + 'static) -> Self {
        self.hoverable_tooltip(move |window, cx| {
            let content = build(window, cx);
            HoverLayer::with_view(content, cx)
        })
    }
}

impl<E: StatefulInteractiveElement> HoverCardExt for E {}

pub struct HoverCard {
    title: SharedString,
    body: SharedString,
    /// Initials for the leading avatar, when the subject is a person.
    initials: Option<SharedString>,
    /// The quiet line under the body — a role, a path, a timestamp.
    meta: Option<SharedString>,
}

impl HoverCard {
    /// Choose a card at the hovered byte index. Its content is rendered while
    /// the card is open.
    #[allow(clippy::disallowed_methods)]
    pub fn attach_text<F: Fn(&mut Window, &mut App) -> Option<AnyElement> + 'static>(
        trigger: InteractiveText,
        at: impl Fn(usize, &mut Window, &mut App) -> Option<F> + 'static,
    ) -> InteractiveText {
        Self::attach_text_delayed(trigger, |_, _| Duration::ZERO, at)
    }

    /// [`Self::attach_text`] with an extra hold-back: gpui's text
    /// tooltip waits its own fixed delay before asking for the
    /// card, and offers no knob; `delay` (asked at the hovered
    /// byte index, when the card is first requested) is waited
    /// *in addition*, painting nothing meanwhile. A zero delay is
    /// [`Self::attach_text`] exactly. The gate is created once per
    /// showing, so the content closure re-rendering every frame
    /// cannot restart the wait.
    #[allow(clippy::disallowed_methods)]
    pub fn attach_text_delayed<F: Fn(&mut Window, &mut App) -> Option<AnyElement> + 'static>(
        trigger: InteractiveText,
        delay: impl Fn(usize, &App) -> Duration + 'static,
        at: impl Fn(usize, &mut Window, &mut App) -> Option<F> + 'static,
    ) -> InteractiveText {
        trigger.hoverable_tooltip(move |index, window, cx| {
            let render = at(index, window, cx)?;
            let wait = delay(index, cx);
            if wait.is_zero() {
                return Some(HoverLayer::with_content(render, cx));
            }
            let gate = cx.new(|cx| {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    this.update(cx, |this: &mut DelayedCard, cx| {
                        this.ready = true;
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
                DelayedCard {
                    ready: false,
                    render: Box::new(render),
                }
            });
            Some(HoverLayer::with_view(gate.into(), cx))
        })
    }

    /// A plain card: heading plus a line or two of prose.
    pub fn summary(
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
        _window: &mut Window,
        cx: &mut App,
    ) -> AnyView {
        let (title, body) = (title.into(), body.into());
        cx.new(|_| Self {
            title,
            body,
            initials: None,
            meta: None,
        })
        .into()
    }

    /// A hover card for a person: avatar initials beside the name, and a meta
    /// line under the body.
    pub fn person(
        initials: impl Into<SharedString>,
        name: impl Into<SharedString>,
        body: impl Into<SharedString>,
        meta: impl Into<SharedString>,
        _window: &mut Window,
        cx: &mut App,
    ) -> AnyView {
        let (initials, name, body, meta) = (initials.into(), name.into(), body.into(), meta.into());
        cx.new(|_| Self {
            title: name,
            body,
            initials: Some(initials),
            meta: Some(meta),
        })
        .into()
    }
}

impl Render for HoverCard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.title.clone();
        let body = self.body.clone();
        let initials = self.initials.clone();
        let meta = self.meta.clone();
        surface::of(
            "hover-card",
            Theme::of(cx).popover_surface,
            move |theme, _, _| {
                let heading = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(theme::layout::space_10()))
                    .when_some(initials.clone(), |row, initials| {
                        row.child(theme.avatar(initials))
                    })
                    .child(
                        div()
                            .text_style(TextStyle::Headline)
                            .text_color(theme.text)
                            .child(title.clone()),
                    );

                // Wider and airier than a tooltip: this holds prose, not a label.
                popover::popover_card(theme)
                    .w(px(theme::layout::WIDTH_280))
                    .p(px(theme::layout::space_12()))
                    .flex()
                    .flex_col()
                    .gap(px(Theme::SPACE))
                    .child(heading)
                    .child(
                        div()
                            .text_style(TextStyle::Callout)
                            .line_height(px(theme::layout::TEXT_18))
                            .text_color(theme.text_muted)
                            .child(body.clone()),
                    )
                    .when_some(meta.clone(), |card, meta| {
                        card.child(
                            div()
                                .text_style(TextStyle::Subheadline)
                                .text_color(theme.text_faint)
                                .child(meta),
                        )
                    })
            },
        )
    }
}

/// The hold-back behind [`HoverCard::attach_text_delayed`]: paints
/// nothing until its timer lands, then the card's own content,
/// re-rendered per frame like an undelayed card's.
struct DelayedCard {
    ready: bool,
    render: Box<dyn Fn(&mut Window, &mut App) -> Option<AnyElement>>,
}

impl Render for DelayedCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .children(self.ready.then(|| (self.render)(window, cx)).flatten())
            .into_any_element()
    }
}
