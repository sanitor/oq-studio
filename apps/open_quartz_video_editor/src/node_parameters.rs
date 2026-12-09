use crate::clip_pipeline::ClipPipeline;
use crate::parameter_presentation::{apply_overrides, Presentation, Track, Widget};
use crate::uniform_literals::{effective_uniform_value, parse_uniform_literal};
use open_quartz::{DataType, Port, ProjectNode};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ParameterDefinition {
    bounds: Option<(f32, f32)>,
    #[serde(default)]
    options: Vec<(i32, String)>,
}

fn custom_definition(node: &ProjectNode, port: &Port) -> Option<ParameterDefinition> {
    let raw = node
        .data
        .extra
        .get("parameterDefinitions")?
        .get(&port.label)?
        .clone();
    let definition: ParameterDefinition = serde_json::from_value(raw).ok()?;
    if let Some((min, max)) = definition.bounds {
        if port.data_type != DataType::Float || !min.is_finite() || !max.is_finite() || min >= max {
            return None;
        }
    }
    let mut codes = std::collections::BTreeSet::new();
    if !definition.options.is_empty()
        && (!matches!(port.data_type, DataType::Int | DataType::Uint)
            || definition.options.iter().any(|(code, label)| {
                label.trim().is_empty()
                    || code.unsigned_abs() > 1 << 24
                    || (port.data_type == DataType::Uint && *code < 0)
                    || !codes.insert(*code)
            }))
    {
        return None;
    }
    Some(definition)
}

pub(crate) fn presentation(node: &ProjectNode, port: &Port) -> Presentation {
    let mut result = Presentation::number(&port.label);
    if port.data_type == DataType::Bool {
        result.widget = Widget::Switch;
    }
    if ClipPipeline::is_panorama_preview(node) {
        let (label, group, widget, bounds, step, neutral, unit, scale) = match port.label.as_str() {
            "Perspective" => (
                "Projection",
                "View",
                Widget::Segmented,
                None,
                0.0,
                0.0,
                "",
                1.0,
            ),
            "Horizontal_FOV" => (
                "Horizontal field of view",
                "View",
                Widget::Slider,
                Some((10.0, 160.0)),
                1.0,
                90.0,
                "°",
                1.0,
            ),
            "Yaw" => ("Yaw", "View", Widget::Number, None, 0.1, 0.0, "°", 1.0),
            "Pitch" => ("Pitch", "View", Widget::Number, None, 0.1, 0.0, "°", 1.0),
            "Stabilization" => (
                "Stabilization",
                "Stabilization",
                Widget::Slider,
                Some((0.0, 1.0)),
                0.01,
                0.0,
                "%",
                100.0,
            ),
            "Horizon_Lock" | "Heading_Lock" => (
                if port.label == "Heading_Lock" {
                    "Heading lock"
                } else {
                    "Horizon lock"
                },
                "Stabilization",
                Widget::Switch,
                None,
                0.0,
                0.0,
                "",
                1.0,
            ),
            _ => return result,
        };
        result = Presentation {
            label: label.into(),
            group: group.into(),
            widget,
            bounds,
            step,
            neutral,
            unit,
            scale,
            ..result
        };
        if port.label == "Perspective" {
            result.options = vec![(0, "360° Panorama".into()), (1, "Perspective".into())];
        }
    }
    if !ClipPipeline::is_panorama_preview(node) {
        if let Some(definition) = custom_definition(node, port) {
            result.bounds = definition.bounds;
            result.options = definition.options;
            if !result.options.is_empty() {
                result.widget = Widget::Dropdown;
            }
        }
    }
    let kind = if ClipPipeline::is_panorama_preview(node) {
        "panorama"
    } else {
        "shader"
    };
    apply_overrides(&mut result, &node.data.extra, kind, &port.label);
    result
}

pub(crate) fn is_discrete(node: &ProjectNode, port: &Port) -> bool {
    ClipPipeline::is_panorama_preview(node)
        && matches!(
            port.label.as_str(),
            "Perspective" | "Horizon_Lock" | "Heading_Lock"
        )
}

pub(crate) fn logical_number(node: &ProjectNode, port: &Port) -> f32 {
    let value = effective_uniform_value(node, port);
    let number = value
        .as_f64()
        .map(|n| n as f32)
        .or(value.as_bool().map(|v| if v { 1.0 } else { 0.0 }))
        .unwrap_or_default();
    if is_discrete(node, port) {
        f32::from(number >= 0.5)
    } else {
        number
    }
}

pub(crate) fn edit_value(node: &ProjectNode, port: &Port, text: &str) -> Result<Value, String> {
    let presentation = presentation(node, port);
    if is_discrete(node, port) {
        let actual = match (port.label.as_str(), text) {
            ("Perspective", "0") | ("Horizon_Lock" | "Heading_Lock", "false" | "0") => 0_u32,
            ("Perspective", "1") | ("Horizon_Lock" | "Heading_Lock", "true" | "1") => 1_u32,
            _ => return Err("Unknown option".into()),
        };
        // Legacy shader bindings keep their float behavior, including existing
        // animations and thresholds. New shaders use integer bindings.
        return Ok(if port.data_type == DataType::Float {
            json!(actual as f32)
        } else if port.label != "Perspective" {
            json!(actual != 0)
        } else {
            json!(actual)
        });
    }
    if !presentation.options.is_empty() {
        let code = text.parse::<i32>().map_err(|_| "Unknown option")?;
        if !presentation.options.iter().any(|(value, _)| *value == code) {
            return Err("Unknown option".into());
        }
    }
    if port.data_type == DataType::Float
        && (presentation.bounds.is_some() || presentation.scale != 1.0)
    {
        let value = text
            .trim()
            .parse::<f32>()
            .map_err(|_| "Enter a finite number")?
            / presentation.scale;
        if !value.is_finite() {
            return Err("Enter a finite number".into());
        }
        if let Some((min, max)) = presentation.bounds {
            if value < min || value > max {
                return Err(format!(
                    "Enter a value between {} and {}",
                    min * presentation.scale,
                    max * presentation.scale
                ));
            }
        }
        return Ok(json!(value));
    }
    parse_uniform_literal(port.data_type, text)
}

pub(crate) fn control_text(presentation: &Presentation, literal: &str) -> String {
    if presentation.scale == 1.0 {
        return literal.to_owned();
    }
    literal.parse::<f32>().map_or_else(
        |_| literal.to_owned(),
        |value| format!("{:.2}", value * presentation.scale),
    )
}

pub(crate) fn corrector_presentation(
    key: &str,
    label: &str,
    min: f32,
    max: f32,
    default: f32,
) -> Presentation {
    let (track, step, unit, scale) = match key {
        "temperature" => (Track::Temperature, 0.01, "", 100.0),
        "tint" => (Track::Tint, 0.01, "", 100.0),
        key if key == "saturation" || key.ends_with("_saturation") => {
            (Track::Saturation, 0.01, "%", 100.0)
        }
        "qualifier_hue" => (Track::Hue, 1.0 / 360.0, "°", 360.0),
        "qualifier_width" => (Track::Hue, 1.0 / 360.0, "°", 360.0),
        key if key.contains("exposure") || key.starts_with("curve_") => {
            (Track::Neutral, 0.05, "EV", 1.0)
        }
        _ => (Track::Neutral, 0.01, "", 1.0),
    };
    let number = key.starts_with("mix_")
        || ["lift_", "gamma_", "gain_", "offset_"]
            .iter()
            .any(|pattern| key.starts_with(pattern))
        || key == "pivot";
    let mut result = Presentation {
        widget: if number {
            Widget::Number
        } else {
            Widget::Slider
        },
        bounds: Some((min, max)),
        drag: key.contains("exposure").then_some((-4.0, 4.0)),
        neutral: default,
        track,
        step,
        unit,
        scale,
        ..Presentation::number(label)
    };
    if key == "qualifier_matte_output" {
        result.label = "Output".into();
        result.widget = Widget::Segmented;
        result.options = vec![(0, "Image".into()), (1, "Matte".into())];
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip_pipeline::SOURCE_ID;

    fn panorama_binding(kind: &str, predicate: &str) -> (ClipPipeline, String) {
        let mut pipeline = ClipPipeline::default();
        let code = format!(
            "// OpenQuartz X4 calibrated preview\n@group(0) @binding(0) var image: texture_2d<f32>;\n@group(0) @binding(1) var imageSampler: sampler;\n@group(0) @binding(2) var<uniform> Horizon_Lock: {kind};\n@fragment fn main(@location(0) uv: vec2f) -> @location(0) vec4f {{ return select(textureSample(image, imageSampler, uv), vec4f(0.0), {predicate}); }}"
        );
        let id = pipeline.add_serial(SOURCE_ID, &code, "360 Stitch").unwrap();
        (pipeline, id)
    }

    #[test]
    fn panorama_can_edit_legacy_float_and_new_boolean_without_rewriting_the_shader() {
        for (kind, predicate, expected) in [
            ("f32", "Horizon_Lock >= 0.5", json!(1.0)),
            ("u32", "Horizon_Lock != 0u", json!(true)),
        ] {
            let (mut pipeline, id) = panorama_binding(kind, predicate);
            let node = pipeline
                .graph()
                .nodes
                .iter()
                .find(|node| node.id == id)
                .unwrap();
            let port = node
                .data
                .inputs
                .iter()
                .find(|port| port.label == "Horizon_Lock")
                .unwrap();
            assert_eq!(presentation(node, port).widget, Widget::Switch);
            assert!(edit_value(node, port, "2").is_err());
            let value = edit_value(node, port, "true").unwrap();
            assert_eq!(value, expected);
            let mut data = node.data.clone();
            data.uniforms.insert(port.label.clone(), value);
            pipeline
                .apply_command(open_quartz::GraphCommand::UpdateNodeData {
                    node_id: open_quartz::NodeId::new(&id),
                    data,
                })
                .unwrap();
            let saved = serde_json::to_value(&pipeline).unwrap();
            let restored: ClipPipeline = serde_json::from_value(saved).unwrap();
            let node = restored
                .graph()
                .nodes
                .iter()
                .find(|node| node.id == id)
                .unwrap();
            let port = node
                .data
                .inputs
                .iter()
                .find(|port| port.label == "Horizon_Lock")
                .unwrap();
            assert_eq!(logical_number(node, port), 1.0);
        }
    }

    #[test]
    fn existing_corrector_hue_and_exposure_use_display_units() {
        let hue = corrector_presentation("qualifier_hue", "Hue", 0.0, 1.0, 0.0);
        assert_eq!(hue.scale, 360.0);
        let exposure = corrector_presentation("exposure", "Exposure", -16.0, 16.0, 0.0);
        assert_eq!(exposure.drag, Some((-4.0, 4.0)));
        assert_eq!(exposure.bounds, Some((-16.0, 16.0)));
    }
}
