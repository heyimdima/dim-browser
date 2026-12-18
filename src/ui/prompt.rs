//! Prompts shown as a slim bar under the tab bar.
//!
//! - Permissions (camera, mic, location, notifications, ...): ↩ allows, esc
//!   denies; answers are remembered per site + permission for the session.
//! - Certificate errors: esc cancels; proceeding takes a deliberate click.

use super::{Dim, PROMPT_ACTIVE, cs, views::*};
use crate::{omnibox, theme::*};
use cef::*;
use std::collections::{HashMap, VecDeque};

pub enum PromptCallback {
    Media(MediaAccessCallback),
    Prompt(PermissionPromptCallback),
    /// An untrusted TLS certificate: continue loading or cancel.
    Cert(Callback),
}

pub struct PromptRequest {
    pub browser: i32,
    pub prompt_id: u64,
    pub origin: String,
    pub bits: u32,
    pub media: bool,
    /// Message to show instead of the generated permission text.
    pub note: String,
    pub callback: PromptCallback,
}

impl PromptRequest {
    fn respond(self, allow: bool) {
        match self.callback {
            PromptCallback::Media(cb) => {
                if allow {
                    cb.cont(self.bits);
                } else {
                    cb.cancel();
                }
            }
            PromptCallback::Prompt(cb) => cb.cont(if allow {
                PermissionRequestResult::ACCEPT
            } else {
                PermissionRequestResult::DENY
            }),
            PromptCallback::Cert(cb) => {
                if allow {
                    cb.cont();
                } else {
                    cb.cancel();
                }
            }
        }
    }

    fn is_cert(&self) -> bool {
        matches!(self.callback, PromptCallback::Cert(_))
    }

    fn key(&self) -> (String, u32, bool) {
        (self.origin.clone(), self.bits, self.media)
    }

    fn describe(&self) -> String {
        if !self.note.is_empty() {
            return self.note.clone();
        }
        let mut what: Vec<&str> = Vec::new();
        if self.media {
            let b = self.bits;
            if b & 2 != 0 {
                what.push("camera");
            }
            if b & 1 != 0 {
                what.push("microphone");
            }
            if b & 12 != 0 {
                what.push("screen");
            }
        } else {
            let names: [(PermissionRequestTypes, &str); 9] = [
                (PermissionRequestTypes::CAMERA_STREAM, "camera"),
                (PermissionRequestTypes::MIC_STREAM, "microphone"),
                (PermissionRequestTypes::GEOLOCATION, "location"),
                (PermissionRequestTypes::NOTIFICATIONS, "notifications"),
                (PermissionRequestTypes::CLIPBOARD, "clipboard"),
                (PermissionRequestTypes::MULTIPLE_DOWNLOADS, "multiple downloads"),
                (PermissionRequestTypes::LOCAL_FONTS, "local fonts"),
                (PermissionRequestTypes::MIDI_SYSEX, "MIDI devices"),
                (PermissionRequestTypes::WINDOW_MANAGEMENT, "window management"),
            ];
            for (t, name) in names {
                if self.bits & t.get_raw() != 0 {
                    what.push(name);
                }
            }
            if what.is_empty() {
                what.push("a permission");
            }
        }
        let host = if self.origin.starts_with("file:") {
            "this file".to_string()
        } else {
            omnibox::display_url(&self.origin)
        };
        format!("{host} wants {}", what.join(" + "))
    }
}

pub(super) struct PromptUi {
    controller: OverlayController,
    frame: Panel,
    panel: Panel,
    label: LabelButton,
    allow: LabelButton,
    deny: LabelButton,
}

#[derive(Default)]
pub(super) struct PromptState {
    pub queue: VecDeque<PromptRequest>,
    pub ui: Option<PromptUi>,
    decisions: HashMap<(String, u32, bool), bool>,
}

impl PromptState {
    pub fn deny_all(&mut self) {
        while let Some(r) = self.queue.pop_front() {
            r.respond(false);
        }
        PROMPT_ACTIVE.set(false);
    }
}

impl Dim {
    pub(super) fn enqueue_prompt(&mut self, req: PromptRequest) {
        if self.quitting {
            req.respond(false);
            return;
        }
        // Certificate decisions are never auto-answered by Dim (Chromium
        // itself remembers an accepted certificate for the session).
        if let Some(&allow) = self.prompts.decisions.get(&req.key()).filter(|_| !req.is_cert()) {
            req.respond(allow);
            return;
        }
        self.prompts.queue.push_back(req);
        self.show_prompt();
    }

    /// Chromium withdrew a prompt (navigation, tab closed): drop it unanswered.
    pub(super) fn dismiss_prompt(&mut self, prompt_id: u64) {
        let before = self.prompts.queue.len();
        self.prompts.queue.retain(|r| r.media || r.prompt_id != prompt_id);
        if self.prompts.queue.len() != before {
            self.show_prompt();
        }
    }

    /// A tab went away: deny whatever it was still asking for.
    pub(super) fn drop_prompts_for(&mut self, browser: i32) {
        let (gone, keep): (VecDeque<_>, VecDeque<_>) =
            self.prompts.queue.drain(..).partition(|r| r.browser == browser);
        self.prompts.queue = keep;
        if !gone.is_empty() {
            gone.into_iter().for_each(|r| r.respond(false));
            self.show_prompt();
        }
    }

    pub(super) fn answer_prompt(&mut self, allow: bool) {
        let Some(req) = self.prompts.queue.pop_front() else { return };
        if !req.is_cert() {
            self.prompts.decisions.insert(req.key(), allow);
        }
        req.respond(allow);
        self.show_prompt();
    }

    fn show_prompt(&mut self) {
        let Some(window) = self.window.clone() else { return };
        if self.prompts.ui.is_none() {
            self.prompts.ui = Some(build(&window));
        }
        let ui = self.prompts.ui.as_ref().expect("prompt ui");
        match self.prompts.queue.front() {
            Some(req) => {
                // Overlay attach re-themes views: paint our colors each time.
                ui.frame.set_background_color(FRAME);
                ui.panel.set_background_color(ELEVATED);
                ui.label.set_background_color(ELEVATED);
                ui.allow.set_background_color(ACCENT);
                ui.allow.set_enabled_text_colors(BG);
                ui.allow.set_text_color(ButtonState::HOVERED, BG);
                ui.deny.set_background_color(CHIP);
                ui.deny.set_enabled_text_colors(TEXT);
                ui.label.set_text(Some(&cs(&req.describe())));
                let cert = req.is_cert();
                ui.label.set_enabled_text_colors(if cert { WARN } else { TEXT });
                ui.allow.set_text(Some(&cs(if cert { "Proceed anyway" } else { "Allow  ↩\u{FE0E}" })));
                ui.deny.set_text(Some(&cs(if cert { "Cancel  esc" } else { "Deny  esc" })));
                if cert {
                    // The risky choice must not be the highlighted default.
                    ui.allow.set_background_color(CHIP);
                    ui.allow.set_enabled_text_colors(TEXT);
                    ui.allow.set_text_color(ButtonState::HOVERED, TEXT);
                    ui.deny.set_background_color(ACCENT);
                    ui.deny.set_enabled_text_colors(BG);
                    ui.deny.set_text_color(ButtonState::HOVERED, BG);
                }
                ui.controller.set_visible(1);
                PROMPT_ACTIVE.set(true);
                super::PROMPT_ENTER.set(!cert);
                self.place_prompt();
            }
            None => {
                ui.controller.set_visible(0);
                PROMPT_ACTIVE.set(false);
            }
        }
    }

    pub(super) fn place_prompt(&self) {
        let (Some(ui), Some(w)) = (&self.prompts.ui, &self.window) else { return };
        if !PROMPT_ACTIVE.get() {
            return;
        }
        let ww = w.bounds().width;
        let width = PROMPT_W.min(ww - 32);
        ui.controller.size_to_preferred_size();
        let h = ui.controller.size().height;
        ui.controller.set_bounds(Some(&Rect {
            x: (ww - width) / 2,
            y: TITLEBAR_H + 1 + TABBAR_H + PROGRESS_H + 8,
            width,
            height: h,
        }));
    }
}

fn build(window: &Window) -> PromptUi {
    // Same card as the palette: elevated surface in a 1px frame.
    let frame = panel_create(None).expect("prompt frame");
    frame.set_background_color(FRAME);
    box_layout(&frame, false, AxisAlignment::STRETCH, 0, insets(1, 1, 1, 1));
    let panel = panel_create(None).expect("prompt");
    panel.set_background_color(ELEVATED);
    let layout = box_layout(&panel, true, AxisAlignment::CENTER, 6, insets(6, 8, 6, 6)).expect("prompt layout");
    add(&frame, &panel);
    let label = label_button(&mut InertDelegate::new(), "", FONT_PALETTE_ROW);
    label.set_enabled_text_colors(TEXT);
    label.set_horizontal_alignment(HorizontalAlignment::LEFT);
    let allow = glyph_button(&mut PromptButtonDelegate::new(true), "Allow  ↩\u{FE0E}", 112, 24);
    let deny = glyph_button(&mut PromptButtonDelegate::new(false), "Deny  esc", 84, 24);
    for b in [&allow, &deny] {
        b.set_font_list(Some(&cs(FONT)));
    }
    add(&panel, &label);
    add(&panel, &allow);
    add(&panel, &deny);
    layout.set_flex_for_view(Some(&mut label.view()), 1);
    let inner = panel;
    let panel = frame;
    // can_activate = 0: the page keeps keyboard focus; ↩/esc are caught in
    // the key handler while a prompt is showing.
    let controller = window
        .add_overlay_view(Some(&mut panel.view()), DockingMode::CUSTOM, 0)
        .expect("prompt overlay");
    controller.set_visible(0);
    PromptUi { controller, frame: panel, panel: inner, label, allow, deny }
}
