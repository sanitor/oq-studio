//! Host-side presentation. Rendering and persisted parameter values do not depend on it.
use serde::Deserialize;
use std::{collections::BTreeMap, path::Path, sync::OnceLock};

type ClientOverrides = BTreeMap<String, BTreeMap<String, PresentationOverride>>;
static CLIENT_OVERRIDES: OnceLock<ClientOverrides> = OnceLock::new();

pub(crate) fn load_client_overrides(path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let overrides = serde_json::from_slice(&std::fs::read(path)?)?;
    CLIENT_OVERRIDES
        .set(overrides)
        .map_err(|_| "Client parameter appearance was already configured")?;
    Ok(())
}

use slint::{ModelRc, SharedString, VecModel};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PresentationOverride {
    pub label: Option<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub option_labels: BTreeMap<i32, String>,
    pub widget: Option<Widget>,
    pub track: Option<Track>,
    pub drag_min: Option<f32>,
    pub drag_max: Option<f32>,
    pub step: Option<f32>,
    pub group: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Widget {
    #[default]
    Number,
    Slider,
    Switch,
    Dropdown,
    Segmented,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Track {
    #[default]
    Neutral,
    Temperature,
    Tint,
    Saturation,
    Hue,
    Lightness,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Presentation {
    pub label: String,
    pub description: String,
    pub widget: Widget,
    pub track: Track,
    pub group: String,
    pub bounds: Option<(f32, f32)>,
    pub drag: Option<(f32, f32)>,
    pub step: f32,
    pub neutral: f32,
    pub options: Vec<(i32, String)>,
    pub unit: &'static str,
    pub scale: f32,
}

impl Presentation {
    pub fn number(label: &str) -> Self {
        Self {
            label: label.into(),
            scale: 1.0,
            ..Self::default()
        }
    }

    /// A client can adjust the view without replacing the field's type, bounds,
    /// unit conversion, enum codes, or bindings.
    pub fn apply(&mut self, patch: &PresentationOverride) {
        if let Some(label) = &patch.label {
            self.label = label.clone();
        }
        if let Some(description) = &patch.description {
            self.description = description.clone();
        }
        for (code, label) in &mut self.options {
            if let Some(override_label) = patch.option_labels.get(code) {
                *label = override_label.clone();
            }
        }
        if let Some(group) = &patch.group {
            self.group = group.clone();
        }
        if let Some(widget) = patch.widget {
            let valid = match self.widget {
                Widget::Switch => widget == Widget::Switch,
                Widget::Dropdown | Widget::Segmented => {
                    matches!(widget, Widget::Dropdown | Widget::Segmented)
                }
                _ => {
                    widget == Widget::Number || (widget == Widget::Slider && self.bounds.is_some())
                }
            };
            if valid {
                self.widget = widget;
            }
        }
        if let Some(track) = patch.track {
            self.track = track;
        }
        if let Some(step) = patch.step.filter(|v| v.is_finite() && *v > 0.0) {
            self.step = step;
        }
        if let Some((hard_min, hard_max)) = self.bounds {
            let (min, max) = self.drag.unwrap_or((hard_min, hard_max));
            let min = patch.drag_min.unwrap_or(min);
            let max = patch.drag_max.unwrap_or(max);
            if hard_min <= min && min < max && max <= hard_max {
                self.drag = Some((min, max));
            }
        }
    }

    pub fn ui(&self, text: &str, value: f32) -> crate::ParameterControlModel {
        let (min, max) = self.drag.or(self.bounds).unwrap_or((0.0, 1.0));
        let labels: Vec<SharedString> =
            self.options.iter().map(|(_, label)| label.into()).collect();
        let values: Vec<SharedString> = self
            .options
            .iter()
            .map(|(code, _)| code.to_string().into())
            .collect();
        let choice = self
            .options
            .iter()
            .position(|(code, _)| *code as f32 == value)
            .map_or(-1, |i| i as i32);
        crate::ParameterControlModel {
            label: self.label.clone().into(),
            description: self.description.clone().into(),
            widget: match self.widget {
                Widget::Number => "number",
                Widget::Slider => "slider",
                Widget::Switch => "switch",
                Widget::Dropdown => "dropdown",
                Widget::Segmented => "segmented",
            }
            .into(),
            track: match self.track {
                Track::Neutral => "neutral",
                Track::Temperature => "temperature",
                Track::Tint => "tint",
                Track::Saturation => "saturation",
                Track::Hue => "hue",
                Track::Lightness => "lightness",
            }
            .into(),
            group: self.group.clone().into(),
            text: text.into(),
            value: value * self.scale,
            minimum: min * self.scale,
            maximum: max * self.scale,
            neutral: self.neutral * self.scale,
            step: self.step * self.scale,
            unit: self.unit.into(),
            checked: value != 0.0,
            choice,
            options: ModelRc::new(VecModel::from(labels)),
            option_values: ModelRc::new(VecModel::from(values)),
        }
    }
}

fn override_for(
    extra: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Option<PresentationOverride> {
    serde_json::from_value(extra.get("parameterPresentation")?.get(key)?.clone()).ok()
}

pub(crate) fn apply_overrides(
    presentation: &mut Presentation,
    extra: &serde_json::Map<String, serde_json::Value>,
    kind: &str,
    key: &str,
) {
    if let Some(patch) = override_for(extra, key) {
        presentation.apply(&patch);
    }
    if let Some(patch) = CLIENT_OVERRIDES
        .get()
        .and_then(|overrides| overrides.get(kind))
        .and_then(|parameters| parameters.get(key))
    {
        presentation.apply(patch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presentation_override_respects_semantics_and_hard_range() {
        let mut control = Presentation {
            widget: Widget::Slider,
            bounds: Some((-1.0, 1.0)),
            drag: Some((-0.5, 0.5)),
            ..Presentation::number("Temperature")
        };
        control.apply(
            &serde_json::from_str(
                r#"{"label":"Warmth","widget":"dropdown","dragMin":-2,"track":"temperature"}"#,
            )
            .unwrap(),
        );
        assert_eq!(control.label, "Warmth");
        assert_eq!(control.widget, Widget::Slider);
        assert_eq!(control.drag, Some((-0.5, 0.5)));

        control.apply(&serde_json::from_str(r#"{"widget":"number","dragMin":-0.25}"#).unwrap());
        assert_eq!(control.widget, Widget::Number);
        assert_eq!(control.drag, Some((-0.25, 0.5)));
    }
}
