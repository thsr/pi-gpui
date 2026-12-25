//! Optional pi-nolo integration for the GPUI composer over Pi's RPC protocol.

use std::sync::LazyLock;

use gpui::{AnyElement, App, KeyBinding, actions, px};
use regex::Regex;
use serde_json::{Value, json};

use crate::ui::prelude::*;

pub(crate) const STATUS_KEY: &str = "nolo";
pub(crate) const COMPOSER_CONTEXT: &str = "NoloComposer";
const COMMAND: &str = "yolo";

actions!(nolo, [CycleMode]);

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(
        "ctrl-]",
        CycleMode,
        Some("NoloComposer > TextInput"),
    )]);
}

#[derive(Default)]
pub(crate) struct Integration {
    mode: Option<Mode>,
    command_available: bool,
    pub(crate) pending_cycle: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Nolo,
    Reads,
    Writes,
    Yolo,
}

impl Mode {
    fn from_status(text: &str) -> Option<Self> {
        static ANSI_COLOR: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\x1b\[[0-9;:]*m").unwrap());
        match ANSI_COLOR.replace_all(text, "").as_ref() {
            "nolo" => Some(Self::Nolo),
            "reads" => Some(Self::Reads),
            "writes" => Some(Self::Writes),
            "yolo" => Some(Self::Yolo),
            _ => None,
        }
    }

    fn label(self) -> (&'static str, Color) {
        match self {
            Self::Nolo => ("nolo", Color::Muted),
            Self::Reads => ("reads", Color::Muted),
            Self::Writes => ("writes", Color::Warning),
            Self::Yolo => ("yolo", Color::Error),
        }
    }
}

impl Integration {
    pub(crate) fn update_status(&mut self, record: &Value) {
        self.mode = record["statusText"].as_str().and_then(Mode::from_status);
    }

    pub(crate) fn update_commands(&mut self, data: &Value) {
        self.command_available = data["commands"].as_array().is_some_and(|commands| {
            commands
                .iter()
                .any(|command| command["name"] == COMMAND && command["source"] == "extension")
        });
    }

    pub(crate) fn has_shortcut(&self) -> bool {
        self.mode.is_some() && self.command_available
    }

    pub(crate) fn cycle_request(&self) -> Option<Value> {
        (self.has_shortcut() && self.pending_cycle.is_none())
            .then(|| json!({ "type": "prompt", "message": format!("/{COMMAND}") }))
    }

    pub(crate) fn finish_cycle(&mut self, response: &Value) -> bool {
        let matches = self
            .pending_cycle
            .as_deref()
            .is_some_and(|id| response["id"] == id);
        if matches {
            self.pending_cycle = None;
        }
        matches
    }

    pub(crate) fn render_status(&self) -> Option<AnyElement> {
        let (text, color) = self.mode?.label();
        Some(
            h_flex()
                .flex_none()
                .gap(px(4.))
                .child(Label::new(text).size(LabelSize::Small).color(color))
                .when(self.has_shortcut(), |this| {
                    this.child(KeyHint::new("Ctrl+]"))
                })
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mode_labels_from_plain_and_colored_rpc_status() {
        for (text, mode) in [
            ("nolo", Mode::Nolo),
            ("reads", Mode::Reads),
            ("writes", Mode::Writes),
            ("yolo", Mode::Yolo),
        ] {
            assert_eq!(Mode::from_status(text), Some(mode));
            assert_eq!(
                Mode::from_status(&format!("\x1b[38;5;238m{text}\x1b[39m")),
                Some(mode),
            );
        }
        assert_eq!(Mode::from_status("unknown"), None);
    }

    #[test]
    fn only_cycles_when_both_nolo_status_and_extension_command_are_present() {
        let mut integration = Integration::default();
        assert!(integration.render_status().is_none());
        assert!(integration.cycle_request().is_none());

        let commands = json!({ "commands": [{ "name": "yolo", "source": "extension" }] });
        integration.update_commands(&commands);
        assert!(integration.cycle_request().is_none());

        integration.update_status(&json!({ "statusText": "nolo" }));
        assert!(integration.render_status().is_some());
        assert_eq!(
            integration.cycle_request(),
            Some(json!({ "type": "prompt", "message": "/yolo" })),
        );

        integration.pending_cycle = Some("ui-1".into());
        assert!(!integration.finish_cycle(&json!({ "id": "ui-2" })));
        assert!(integration.cycle_request().is_none());
        assert!(integration.finish_cycle(&json!({ "id": "ui-1" })));
        assert!(integration.cycle_request().is_some());

        integration
            .update_commands(&json!({ "commands": [{ "name": "yolo", "source": "prompt" }] }));
        assert!(integration.cycle_request().is_none());
        integration.update_commands(&commands);
        integration.update_status(&json!({}));
        assert!(integration.render_status().is_none());
        assert!(integration.cycle_request().is_none());
    }
}
