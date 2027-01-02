//! `NotesApp` methods: image viewer + audio/video player + recorder
//! (Wave 10). The pure logic (zoom math, EXIF/metadata parsing,
//! ffplay/arecord process control) lives in `crate::media`; this file
//! is the pane state, the render, and the command handlers.
//!
//! Honesty notes, also shown in the UI: playback runs through the
//! system `ffplay` (no codec crates are vendored) — audio hidden,
//! video in ffplay's own window; position is tracked from spawn time,
//! not measured from the decoder. Recording runs through
//! arecord/parecord/ffmpeg and says so when none can capture.

use super::*;
use crate::attachments::Kind;
use crate::media::{self, ImageInfo, ImageView, MediaInfo, ZoomMode};

/// State for the media file currently in the editor area.
pub(super) struct MediaPaneState {
    pub(super) path: PathBuf,
    pub(super) kind: Kind,
    pub(super) image: Option<ImageInfo>,
    pub(super) media: Option<MediaInfo>,
    pub(super) view: ImageView,
    pub(super) show_info: bool,
    pub(super) waveform: Option<Vec<f32>>,
    pub(super) waveform_pending: bool,
}

impl NotesApp {
    /// Open an image/audio/video/PDF attachment in the editor area.
    /// The single funnel every click/embed/command goes through, so
    /// the pane state (probe, zoom, waveform) is always fresh.
    pub(super) fn open_media_preview(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let kind = crate::attachments::classify(&path);
        // Switching files stops playback of the previous one.
        if self.player.path.as_ref() != Some(&path) {
            self.player.stop();
        }
        let image = (kind == Kind::Image).then(|| media::probe_image(&path));
        let media_info =
            matches!(kind, Kind::Audio | Kind::Video).then(|| media::probe_media(&path));
        let waveform_pending = kind == Kind::Audio;
        self.attachment_preview = Some(path.clone());
        self.media_pane = Some(MediaPaneState {
            path: path.clone(),
            kind,
            image,
            media: media_info,
            view: ImageView::default(),
            show_info: true,
            waveform: None,
            waveform_pending,
        });
        if waveform_pending {
            cx.spawn(async move |this, cx| {
                let peaks = cx
                    .background_executor()
                    .spawn(async move { media::waveform(&path, 96) })
                    .await;
                this.update(cx, |this, cx| {
                    if let Some(pane) = &mut this.media_pane
                        && pane.waveform_pending
                    {
                        pane.waveform = peaks;
                        pane.waveform_pending = false;
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    /// Approximate editor-area size for zoom math (the exact fit is
    /// done by layout; this feeds the % label and the first wheel
    /// notch out of Fit).
    pub(super) fn media_viewport(&self, window: &Window) -> (f32, f32) {
        let size = window.viewport_size();
        let mut width = f32::from(size.width) - 52.0; // ribbon
        if self.left_open {
            width -= 272.0;
        }
        if self.right_open {
            width -= 292.0;
        }
        let height = f32::from(size.height) - 150.0;
        (width.max(200.0), height.max(200.0))
    }

    fn media_image_size(&self) -> (f32, f32) {
        self.media_pane
            .as_ref()
            .and_then(|pane| pane.image.as_ref())
            .and_then(|info| Some((info.width? as f32, info.height? as f32)))
            .unwrap_or((800.0, 600.0))
    }

    // ---- image viewer commands --------------------------------------

    pub(super) fn media_zoom(&mut self, factor: f32, cx: &mut Context<Self>) {
        // No window here (palette/command path): a nominal viewport is
        // enough to leave Fit at roughly the painted scale.
        let image = self.media_image_size();
        if let Some(pane) = &mut self.media_pane {
            pane.view.zoom_by(factor, (1100.0, 750.0), image);
            cx.notify();
        } else {
            self.show_notice("Open an image first", cx);
        }
    }

    pub(super) fn media_zoom_fit(&mut self, cx: &mut Context<Self>) {
        if let Some(pane) = &mut self.media_pane {
            pane.view.set_fit();
            cx.notify();
        } else {
            self.show_notice("Open an image first", cx);
        }
    }

    pub(super) fn media_zoom_actual(&mut self, cx: &mut Context<Self>) {
        if let Some(pane) = &mut self.media_pane {
            pane.view.set_actual();
            cx.notify();
        } else {
            self.show_notice("Open an image first", cx);
        }
    }

    pub(super) fn media_neighbour(&mut self, step: isize, cx: &mut Context<Self>) {
        let Some(pane) = &self.media_pane else {
            self.show_notice("Open an image or media file first", cx);
            return;
        };
        match media::neighbour(&pane.path, pane.kind, step) {
            Some(next) => self.open_media_preview(next, cx),
            None => self.show_notice("No other file of this kind in the folder", cx),
        }
    }

    pub(super) fn media_copy_path(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self
            .media_pane
            .as_ref()
            .map(|pane| pane.path.clone())
            .or_else(|| self.attachment_preview.clone())
        else {
            self.show_notice("Open an image or media file first", cx);
            return;
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
            path.to_string_lossy().into_owned(),
        ));
        self.show_notice("Path copied", cx);
    }

    // ---- player commands ---------------------------------------------

    fn media_duration(&self) -> Option<f64> {
        self.media_pane
            .as_ref()
            .and_then(|pane| pane.media.as_ref())
            .and_then(|info| info.duration_secs)
    }

    pub(super) fn media_play_pause(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = &self.media_pane else {
            self.show_notice("Open an audio or video file first", cx);
            return;
        };
        if !matches!(pane.kind, Kind::Audio | Kind::Video) {
            self.show_notice("This file is not audio or video", cx);
            return;
        }
        let (path, is_video) = (pane.path.clone(), pane.kind == Kind::Video);
        match self.player.toggle(path, is_video) {
            Ok(()) => {
                if is_video && self.player.is_playing() {
                    self.show_notice("Video is playing in the ffplay window", cx);
                }
                self.media_tick(cx);
            }
            Err(error) => self.show_notice(error, cx),
        }
        cx.notify();
    }

    pub(super) fn media_stop(&mut self, cx: &mut Context<Self>) {
        self.player.stop();
        cx.notify();
    }

    pub(super) fn media_seek_fraction(&mut self, fraction: f64, cx: &mut Context<Self>) {
        let Some(duration) = self.media_duration() else {
            self.show_notice("Duration unknown — cannot seek", cx);
            return;
        };
        let Some(pane) = &self.media_pane else { return };
        let (path, is_video) = (pane.path.clone(), pane.kind == Kind::Video);
        if self.player.path.as_ref() != Some(&path) {
            self.player.path = Some(path);
            self.player.is_video = is_video;
        }
        match self
            .player
            .seek(fraction.clamp(0.0, 1.0) * duration, Some(duration))
        {
            Ok(()) => self.media_tick(cx),
            Err(error) => self.show_notice(error, cx),
        }
        cx.notify();
    }

    pub(super) fn media_seek_by(&mut self, delta: f64, cx: &mut Context<Self>) {
        let target = (self.player.position() + delta).max(0.0);
        let duration = self.media_duration();
        match self.player.seek(target, duration) {
            Ok(()) => self.media_tick(cx),
            Err(error) => self.show_notice(error, cx),
        }
        cx.notify();
    }

    pub(super) fn media_volume_by(&mut self, delta: i16, cx: &mut Context<Self>) {
        let volume = (i16::from(self.player.volume) + delta).clamp(0, 100) as u8;
        if let Err(error) = self.player.set_volume(volume) {
            self.show_notice(error, cx);
        }
        cx.notify();
    }

    pub(super) fn media_cycle_speed(&mut self, cx: &mut Context<Self>) {
        let speeds = [0.5f32, 0.75, 1.0, 1.25, 1.5, 2.0];
        let next = speeds
            .iter()
            .find(|s| **s > self.player.speed + 0.01)
            .copied()
            .unwrap_or(0.5);
        if let Err(error) = self.player.set_speed(next) {
            self.show_notice(error, cx);
        }
        cx.notify();
    }

    /// Repaint while playing/recording so position/elapsed move, and
    /// notice when ffplay exits on its own (end of file).
    fn media_tick(&mut self, cx: &mut Context<Self>) {
        self.media_tick_gen += 1;
        let generation = self.media_tick_gen;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                let keep = this
                    .update(cx, |this, cx| {
                        if this.media_tick_gen != generation {
                            return false;
                        }
                        let playing = this.player.is_playing();
                        let recording = this.recorder.is_some();
                        if playing || recording {
                            cx.notify();
                            true
                        } else {
                            // Playback ended (or was paused/stopped):
                            // one last repaint, then stop ticking.
                            cx.notify();
                            false
                        }
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    // ---- recorder ------------------------------------------------------

    pub(super) fn toggle_recording(&mut self, cx: &mut Context<Self>) {
        if self.recorder.is_some() {
            self.stop_recording(cx);
            return;
        }
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault first — recordings are saved into it", cx);
            return;
        };
        let dir = vault.join(crate::attachments::effective_folder(
            &self.settings.attachments_folder,
        ));
        if !media::Recorder::available() {
            self.show_notice(
                "No recorder found — install alsa-utils (arecord) or ffmpeg to record audio",
                cx,
            );
            return;
        }
        match media::Recorder::start(&dir) {
            Ok(recorder) => {
                let tool = recorder.tool.clone();
                self.recorder = Some(recorder);
                self.show_notice(
                    format!("Recording via {tool} — run the command again to stop"),
                    cx,
                );
                self.media_tick(cx);
            }
            Err(error) => self.show_notice(error, cx),
        }
        cx.notify();
    }

    pub(super) fn stop_recording(&mut self, cx: &mut Context<Self>) {
        let Some(recorder) = self.recorder.take() else {
            return;
        };
        match recorder.stop() {
            Ok(path) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "recording.wav".into());
                if self.active_note().is_some() {
                    let from_dir = self
                        .active_note()
                        .and_then(|note| self.note_dir(note))
                        .unwrap_or_else(|| {
                            self.vault_path
                                .clone()
                                .unwrap_or_else(|| PathBuf::from("."))
                        });
                    let link = crate::attachments::relative_link(&from_dir, &path)
                        .unwrap_or_else(|| name.clone());
                    let insert = format!("![[{link}]]\n");
                    let len = insert.len();
                    self.insert_text_at_caret(&insert, len..len, cx);
                    self.show_notice(format!("Recording saved and embedded: {name}"), cx);
                } else {
                    self.show_notice(
                        format!(
                            "Recording saved: {} (open a note to embed it)",
                            path.display()
                        ),
                        cx,
                    );
                }
            }
            Err(error) => self.show_notice(error, cx),
        }
        cx.notify();
    }

    pub(super) fn cancel_recording(&mut self, cx: &mut Context<Self>) {
        if let Some(recorder) = self.recorder.take() {
            recorder.cancel();
            self.show_notice("Recording discarded", cx);
            cx.notify();
        }
    }

    // ---- render --------------------------------------------------------

    /// Image/audio/video body + toolbar, inside the attachment page
    /// `render_attachment_preview` builds (header lives there).
    pub(super) fn render_media_body(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(pane) = &self.media_pane else {
            return gpui::div().into_any_element();
        };
        match pane.kind {
            Kind::Image => self.render_image_viewer(theme, window, cx),
            Kind::Audio | Kind::Video => self.render_media_player(theme, cx),
            Kind::Canvas | Kind::Base | Kind::Todo | Kind::Pdf | Kind::Archive | Kind::Other => {
                gpui::div().into_any_element()
            }
        }
    }

    fn info_rows(rows: Vec<(String, String)>, theme: &Theme) -> AnyElement {
        let mut column = stack::column().gap(px(theme::layout::space_2()));
        for (label, value) in rows {
            column = column.child(
                stack::row()
                    .gap(px(theme::layout::space_8()))
                    .child(
                        gpui::div()
                            .w(px(theme::layout::WIDTH_130))
                            .flex_none()
                            .text_color(theme.text_muted)
                            .text_size(crate::ui_tokens::TEXT_LABEL_PLUS)
                            .child(label),
                    )
                    .child(
                        gpui::div()
                            .flex_1()
                            .min_w_0()
                            .text_color(theme.text)
                            .text_size(crate::ui_tokens::TEXT_LABEL_PLUS)
                            .child(value),
                    ),
            );
        }
        column.into_any_element()
    }

    fn render_image_viewer(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(pane) = &self.media_pane else {
            return gpui::div().into_any_element();
        };
        let path = pane.path.clone();
        let info = pane.image.clone().unwrap_or_default();
        let image_size = self.media_image_size();
        let viewport = self.media_viewport(window);
        let scale = pane.view.effective_scale(viewport, image_size);
        let (index, total, _) = media::sibling_position(&path, Kind::Image);

        let picture: AnyElement = match pane.view.mode {
            ZoomMode::Fit => gpui::img(path.clone())
                .max_w_full()
                .max_h_full()
                .object_fit(gpui::ObjectFit::Contain)
                .into_any_element(),
            ZoomMode::Actual | ZoomMode::Custom => gpui::img(path.clone())
                .w(px((image_size.0 * scale).max(1.0)))
                .h(px((image_size.1 * scale).max(1.0)))
                .flex_none()
                .object_fit(gpui::ObjectFit::Contain)
                .into_any_element(),
        };
        let canvas = gpui::div()
            .id("image-viewer-canvas")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .cursor(gpui::CursorStyle::OpenHand)
            .on_scroll(
                cx.listener(move |this, event: &gpui::ScrollEvent, window, cx| {
                    let viewport = this.media_viewport(window);
                    let image = this.media_image_size();
                    let delta = f32::from(event.delta.pixel_delta(window.line_height()).y);
                    if let Some(pane) = &mut this.media_pane {
                        pane.view.zoom_wheel(delta, viewport, image);
                        cx.notify();
                    }
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    if let Some(pane) = &mut this.media_pane {
                        pane.view.drag_last =
                            Some((f32::from(event.position.x), f32::from(event.position.y)));
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(
                cx.listener(|this, event: &gpui::MouseMoveEvent, window, cx| {
                    let viewport = this.media_viewport(window);
                    let image = this.media_image_size();
                    if let Some(pane) = &mut this.media_pane
                        && let Some(last) = pane.view.drag_last
                    {
                        let now = (f32::from(event.position.x), f32::from(event.position.y));
                        pane.view
                            .pan_by(now.0 - last.0, now.1 - last.1, viewport, image);
                        pane.view.drag_last = Some(now);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if let Some(pane) = &mut this.media_pane {
                        pane.view.drag_last = None;
                        cx.notify();
                    }
                }),
            )
            .child(
                gpui::div()
                    .flex_none()
                    .ml(px(pane.view.pan_x * 2.0))
                    .mt(px(pane.view.pan_y * 2.0))
                    .child(picture),
            );

        let mut rows: Vec<(String, String)> = vec![
            ("Format".into(), info.format.clone()),
            (
                "Dimensions".into(),
                match (info.width, info.height) {
                    (Some(w), Some(h)) => format!("{w} × {h} px"),
                    _ => "unknown".into(),
                },
            ),
            ("File size".into(), media::human_size(info.size_bytes)),
            ("Path".into(), path.to_string_lossy().into_owned()),
        ];
        rows.extend(info.exif.iter().cloned());
        if info.exif.is_empty() {
            rows.push(("EXIF".into(), "none in file".into()));
        }

        let toolbar = stack::row()
            .flex_none()
            .gap(px(theme::layout::space_4()))
            .px(px(theme::layout::space_8()))
            .py(px(theme::layout::space_4()))
            .child(self.media_icon(
                theme,
                "image-prev",
                glyph::ChevronLeft,
                "Previous image in folder",
                cx,
                |this, cx| this.media_neighbour(-1, cx),
            ))
            .child(
                gpui::div()
                    .text_color(theme.text_muted)
                    .text_size(crate::ui_tokens::TEXT_LABEL_PLUS)
                    .child(format!("{} / {}", index + 1, total)),
            )
            .child(self.media_icon(
                theme,
                "image-next",
                glyph::ChevronRight,
                "Next image in folder",
                cx,
                |this, cx| this.media_neighbour(1, cx),
            ))
            .child(self.media_icon(
                theme,
                "image-zoom-out",
                glyph::ZoomOut,
                "Zoom out",
                cx,
                |this, cx| this.media_zoom(1.0 / 1.25, cx),
            ))
            .child(
                gpui::div()
                    .w(px(theme::layout::WIDTH_52))
                    .text_center()
                    .text_color(theme.text)
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .child(format!("{:.0}%", scale * 100.0)),
            )
            .child(self.media_icon(
                theme,
                "image-zoom-in",
                glyph::ZoomIn,
                "Zoom in",
                cx,
                |this, cx| this.media_zoom(1.25, cx),
            ))
            .child(
                theme
                    .button("Fit", ButtonStyle::Secondary, None)
                    .id("image-zoom-fit")
                    .on_click(cx.listener(|this, _, _, cx| this.media_zoom_fit(cx))),
            )
            .child(
                theme
                    .button("100%", ButtonStyle::Secondary, None)
                    .id("image-zoom-actual")
                    .on_click(cx.listener(|this, _, _, cx| this.media_zoom_actual(cx))),
            )
            .child(self.media_icon(
                theme,
                "image-copy-path",
                glyph::Copy,
                "Copy path",
                cx,
                |this, cx| this.media_copy_path(cx),
            ))
            .child(
                theme
                    .button(
                        if pane.show_info { "Hide info" } else { "Info" },
                        ButtonStyle::Secondary,
                        None,
                    )
                    .id("image-info-toggle")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(pane) = &mut this.media_pane {
                            pane.show_info = !pane.show_info;
                            cx.notify();
                        }
                    })),
            )
            .child(
                gpui::div()
                    .text_color(theme.text_faint)
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .child("Scroll to zoom · drag to pan"),
            );

        let mut body = stack::column()
            .flex_1()
            .min_h_0()
            .gap(px(theme::layout::space_0()));
        body = body.child(toolbar).child(canvas);
        if pane.show_info {
            body = body.child(
                gpui::div()
                    .flex_none()
                    .max_h(px(theme::layout::HEIGHT_300))
                    .overflow_hidden()
                    .px(px(theme::layout::space_16()))
                    .py(px(theme::layout::space_8()))
                    .border_t_1()
                    .border_color(theme.border_faint)
                    .child(Self::info_rows(rows, theme)),
            );
        }
        body.into_any_element()
    }

    fn render_media_player(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(pane) = &self.media_pane else {
            return gpui::div().into_any_element();
        };
        let info = pane.media.clone().unwrap_or_default();
        let is_video = pane.kind == Kind::Video;
        let duration = info.duration_secs;
        let position = if self.player.path.as_ref() == Some(&pane.path) {
            self.player.position()
        } else {
            0.0
        };
        let playing =
            self.player.path.as_ref() == Some(&pane.path) && self.player.child_is_running();
        let paused = self.player.is_paused();
        let (index, total, _) = media::sibling_position(&pane.path, pane.kind);
        let backend = media::Player::backend_available();

        let title = info.title.clone().unwrap_or_else(|| {
            pane.path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
        let mut rows: Vec<(String, String)> = vec![
            (
                "Duration".into(),
                duration
                    .map(media::format_duration)
                    .unwrap_or_else(|| "unknown".into()),
            ),
            (
                "Codec".into(),
                info.codec.clone().unwrap_or_else(|| "unknown".into()),
            ),
        ];
        if let (Some(w), Some(h)) = (info.width, info.height) {
            rows.push(("Dimensions".into(), format!("{w} × {h} px")));
        }
        if let Some(rate) = info.sample_rate {
            rows.push((
                "Audio".into(),
                format!(
                    "{rate} Hz{}",
                    info.channels
                        .map(|c| format!(", {c} ch"))
                        .unwrap_or_default()
                ),
            ));
        }
        if let Some(bitrate) = info.bitrate_kbps {
            rows.push(("Bitrate".into(), format!("{bitrate} kbps")));
        }
        if let Some(artist) = &info.artist {
            rows.push(("Artist".into(), artist.clone()));
        }
        rows.push(("Metadata".into(), info.source));
        rows.push(("Path".into(), pane.path.to_string_lossy().into_owned()));

        // Waveform (audio) or segmented progress track (video / no
        // waveform): every bar is a seek target.
        let fraction = match duration {
            Some(d) if d > 0.0 => (position / d).clamp(0.0, 1.0),
            _ => 0.0,
        };
        let track: AnyElement = if let Some(peaks) = &pane.waveform {
            let count = peaks.len().max(1);
            let mut row = stack::row()
                .gap(px(theme::layout::space_1()))
                .items_end()
                .h(px(theme::layout::HEIGHT_72))
                .w_full();
            for (i, peak) in peaks.iter().enumerate() {
                let played = (i as f64 / count as f64) <= fraction;
                let target = (i as f64 + 0.5) / count as f64;
                row = row.child(
                    gpui::div()
                        .id(gpui::ElementId::Name(format!("waveform-{i}").into()))
                        .flex_1()
                        .h(px((6.0 + peak * 62.0).max(3.0)))
                        .rounded(px(theme::corner::radius(1.0)))
                        .bg(if played {
                            theme.accent
                        } else {
                            theme.element_hover
                        })
                        .cursor(gpui::CursorStyle::PointingHand)
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.media_seek_fraction(target, cx)),
                        ),
                );
            }
            row.into_any_element()
        } else {
            let segments = 60usize;
            let mut row = stack::row()
                .gap(px(theme::layout::space_1()))
                .h(px(theme::layout::HEIGHT_14))
                .w_full();
            for i in 0..segments {
                let played = (i as f64 / segments as f64) <= fraction;
                let target = (i as f64 + 0.5) / segments as f64;
                row = row.child(
                    gpui::div()
                        .id(gpui::ElementId::Name(format!("seek-{i}").into()))
                        .flex_1()
                        .h_full()
                        .rounded(px(theme::corner::radius(1.0)))
                        .bg(if played {
                            theme.accent
                        } else {
                            theme.element_hover
                        })
                        .cursor(gpui::CursorStyle::PointingHand)
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.media_seek_fraction(target, cx)),
                        ),
                );
            }
            row.into_any_element()
        };

        let status = if !backend {
            "ffplay not found — install ffmpeg for in-app playback, or open in the default app"
                .to_string()
        } else if is_video {
            "Video plays in the ffplay window (no embedded decoder); controls here drive it"
                .to_string()
        } else if pane.waveform_pending {
            "Decoding waveform…".to_string()
        } else if pane.waveform.is_none() {
            "No waveform available (needs ffmpeg for this format)".to_string()
        } else {
            "Playback via ffplay · position tracked, click the waveform to seek".to_string()
        };

        let controls = stack::row()
            .gap(px(theme::layout::space_4()))
            .child(self.media_icon(
                theme,
                "media-prev",
                glyph::SkipBack,
                "Previous in folder",
                cx,
                |this, cx| this.media_neighbour(-1, cx),
            ))
            .child(
                gpui::div()
                    .text_color(theme.text_muted)
                    .text_size(crate::ui_tokens::TEXT_LABEL_PLUS)
                    .child(format!("{} / {}", index + 1, total)),
            )
            .child(self.media_icon(
                theme,
                "media-next",
                glyph::SkipForward,
                "Next in folder",
                cx,
                |this, cx| this.media_neighbour(1, cx),
            ))
            .child(self.media_icon(
                theme,
                "media-back10",
                glyph::RotateCcw,
                "Back 10 seconds",
                cx,
                |this, cx| this.media_seek_by(-10.0, cx),
            ))
            .child(self.media_icon(
                theme,
                "media-play",
                if playing && !paused {
                    glyph::Pause
                } else {
                    glyph::Play
                },
                "Play / pause",
                cx,
                |this, cx| this.media_play_pause(cx),
            ))
            .child(self.media_icon(
                theme,
                "media-fwd10",
                glyph::RotateCw,
                "Forward 10 seconds",
                cx,
                |this, cx| this.media_seek_by(10.0, cx),
            ))
            .child(self.media_icon(
                theme,
                "media-stop",
                glyph::Square,
                "Stop",
                cx,
                |this, cx| this.media_stop(cx),
            ))
            .child(
                gpui::div()
                    .text_color(theme.text)
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .child(format!(
                        "{} / {}",
                        media::format_duration(position),
                        duration
                            .map(media::format_duration)
                            .unwrap_or_else(|| "–:––".into())
                    )),
            )
            .child(self.media_icon(
                theme,
                "media-vol-down",
                glyph::Volume1,
                "Volume down",
                cx,
                |this, cx| this.media_volume_by(-10, cx),
            ))
            .child(
                gpui::div()
                    .w(px(theme::layout::WIDTH_40))
                    .text_center()
                    .text_color(theme.text_muted)
                    .text_size(crate::ui_tokens::TEXT_LABEL_PLUS)
                    .child(format!("{}%", self.player.volume)),
            )
            .child(self.media_icon(
                theme,
                "media-vol-up",
                glyph::Volume2,
                "Volume up",
                cx,
                |this, cx| this.media_volume_by(10, cx),
            ))
            .child(
                theme
                    .button(
                        format!("{:.2}×", self.player.speed),
                        ButtonStyle::Secondary,
                        None,
                    )
                    .id("media-speed")
                    .on_click(cx.listener(|this, _, _, cx| this.media_cycle_speed(cx))),
            )
            .child(self.media_icon(
                theme,
                "media-copy-path",
                glyph::Copy,
                "Copy path",
                cx,
                |this, cx| this.media_copy_path(cx),
            ));

        stack::column()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .gap(px(theme::layout::space_14()))
            .px(px(theme::layout::space_32()))
            .child(
                gpui::div()
                    .text_color(theme.text)
                    .text_size(crate::ui_tokens::TEXT_TITLE_SM)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(title),
            )
            .child(
                gpui::div()
                    .text_color(theme.text_faint)
                    .text_size(crate::ui_tokens::TEXT_LABEL_PLUS)
                    .child(status),
            )
            .child(
                gpui::div()
                    .w_full()
                    .max_w(px(theme::layout::WIDTH_860))
                    .child(track),
            )
            .child(controls)
            .child(
                gpui::div()
                    .w_full()
                    .max_w(px(theme::layout::WIDTH_860))
                    .child(Self::info_rows(rows, theme)),
            )
            .into_any_element()
    }

    fn media_icon(
        &self,
        theme: &Theme,
        key: &'static str,
        icon: impl Into<Icon>,
        tooltip: &'static str,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        shell::icon(theme, self.painter, key, icon, false)
            .id(key)
            .tooltip(move |window, cx| Tooltip::text(tooltip, window, cx))
            .on_click(cx.listener(move |this, _, _, cx| action(this, cx)))
            .into_any_element()
    }
}
