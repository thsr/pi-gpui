//! Resolves the shared text scale and the code style used by app-rendered text.

use gpui::{App, Pixels, Styled, px};

use crate::settings::{DEFAULT_TEXT_SIZE, Settings};

#[derive(Clone, Copy)]
pub(crate) enum TextSize {
    Base,
    Small, // Shared step for future compact text; no callers opt in yet.
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TextMetrics {
    pub font_size: Pixels,
    pub line_height: Pixels,
}

const LINE_HEIGHT_RATIO: f32 = 1.5;

impl TextMetrics {
    fn new(font_size: Pixels) -> Self {
        Self {
            font_size,
            line_height: font_size * LINE_HEIGHT_RATIO,
        }
    }
}

impl TextSize {
    pub(crate) fn metrics(self, settings: &Settings) -> TextMetrics {
        let ratio = match self {
            Self::Base => 1.,
            Self::Small => 12. / 14.,
        };
        TextMetrics::new(settings.ui_px(settings.text_font_size * ratio))
    }
}

pub(crate) fn code_metrics(settings: &Settings) -> TextMetrics {
    TextMetrics::new(settings.ui_px(settings.code_font_size))
}

/// Keep each control's default height, adding room when its base text grows.
pub(crate) fn text_row_height(height: f32, settings: &Settings) -> Pixels {
    let height = settings.ui_px(height);
    let default_line = settings.ui_px(DEFAULT_TEXT_SIZE * LINE_HEIGHT_RATIO);
    let padding = (height - default_line).max(px(2.));
    height.max(TextSize::Base.metrics(settings).line_height + padding)
}

pub(crate) fn ui_text_row(height: f32, cx: &App) -> Pixels {
    text_row_height(height, Settings::get(cx))
}

pub(crate) trait Typography: Styled + Sized {
    fn typography(self, metrics: TextMetrics) -> Self {
        self.text_size(metrics.font_size)
            .line_height(metrics.line_height)
    }

    fn interface_font(self, settings: &Settings) -> Self {
        self.typography(TextSize::Base.metrics(settings))
            .font_family(settings.ui_font_family.clone())
    }

    fn code_font(self, settings: &Settings) -> Self {
        self.typography(code_metrics(settings))
            .font_family(settings.buffer_font_family.clone())
    }
}

impl<T: Styled> Typography for T {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_font_size_is_independent_and_the_interface_scale_applies_once() {
        let settings = Settings {
            text_font_size: 20.,
            code_font_size: 8.,
            ui_font_scale: 1.25,
            ..Settings::default()
        };
        let base = TextSize::Base.metrics(&settings);
        let small = TextSize::Small.metrics(&settings);
        let code = code_metrics(&settings);
        assert_eq!(
            base,
            TextMetrics {
                font_size: px(25.),
                line_height: px(37.5)
            }
        );
        assert!((f32::from(small.font_size) - 25. * 12. / 14.).abs() < 0.001);
        assert_eq!(
            code,
            TextMetrics {
                font_size: px(10.),
                line_height: px(15.)
            }
        );
        let bigger_text = Settings {
            text_font_size: 24.,
            ..settings.clone()
        };
        let bigger_code = Settings {
            code_font_size: 16.,
            ..settings.clone()
        };
        assert_eq!(code_metrics(&bigger_text), code);
        assert_eq!(TextSize::Base.metrics(&bigger_code), base);
    }

    #[test]
    fn text_rows_fit_the_largest_supported_text() {
        let settings = Settings {
            text_font_size: crate::settings::MAX_FONT_SIZE,
            ui_font_scale: crate::settings::MAX_UI_SCALE,
            ..Settings::default()
        };
        let line = TextSize::Base.metrics(&settings).line_height;
        assert!(text_row_height(18., &settings) >= line);
        assert!(text_row_height(28., &settings) > line);
    }
}
