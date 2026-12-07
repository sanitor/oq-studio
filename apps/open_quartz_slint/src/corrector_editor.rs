use open_quartz::operators::{ColorCorrectorConfig, ColorCorrectorStage as Stage, COLOR_CORRECTOR_FIELDS};
use slint::{Model, ModelRc, VecModel};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc, sync::atomic::{AtomicU64, Ordering}};
static NEXT_DRAFT: AtomicU64 = AtomicU64::new(1);

/// A host-owned, non-persistent transaction. The target token travels with every
/// queued UI intent, so a late pointer release cannot edit a different selection.
#[derive(Clone)]
pub struct CorrectorDraft {
    token: String,
    baseline: ColorCorrectorConfig,
    config: ColorCorrectorConfig,
    gesture: Option<ColorCorrectorConfig>,
    pub generation: u64,
    pub error: String,
    fields: Rc<VecModel<crate::CorrectorField>>,
    stages: Rc<VecModel<crate::CorrectorStage>>,
    text: RefCell<BTreeMap<String, String>>,
    appearance: serde_json::Map<String, serde_json::Value>,
}

pub enum CorrectorAction {
    None,
    Preview(ColorCorrectorConfig),
    Commit(ColorCorrectorConfig),
    Cancel,
}

#[derive(Clone, Copy)]
enum QualifierOutput {
    Image = 0,
    Matte = 1,
}
impl QualifierOutput {
    fn from_legacy(value: f32) -> Self {
        if value >= 0.5 { Self::Matte } else { Self::Image }
    }

    fn from_choice(value: &str) -> Result<Self, String> {
        match value {
            "0" => Ok(Self::Image),
            "1" => Ok(Self::Matte),
            _ => Err("Choose Image or Matte".into()),
        }
    }

    fn as_legacy(self) -> f32 { self as u8 as f32 }
}

impl CorrectorDraft {
    pub fn new(host: String, node_id: String, revision: u64, config: ColorCorrectorConfig, appearance: serde_json::Map<String, serde_json::Value>) -> Self {
        Self { token: format!("{host}/{node_id}/{revision}/{}", NEXT_DRAFT.fetch_add(1, Ordering::Relaxed)), baseline: config.clone(), config,
            gesture: None, generation: 0, error: String::new(), fields: Rc::new(VecModel::default()),
            stages: Rc::new(VecModel::default()), text: RefCell::new(BTreeMap::new()), appearance }
    }
    pub fn token(&self) -> String { self.token.clone() }
    pub fn config(&self) -> &ColorCorrectorConfig { &self.config }
    pub fn dirty(&self) -> bool { self.config != self.baseline || !self.error.is_empty() }
    pub fn fields(&self) -> ModelRc<crate::CorrectorField> {
        let values = COLOR_CORRECTOR_FIELDS.iter().map(|field| {
            let real = self.config.field_value(field.key).unwrap_or(field.default);
            let presentation = self.presentation(field.key, field.label, field.min, field.max, field.default);
            let value = if field.key == "qualifier_matte_output" { QualifierOutput::from_legacy(real).as_legacy() } else { real };
            let text = self.text.borrow().get(field.key).cloned()
                .unwrap_or_else(|| format!("{:.3}", value * presentation.scale));
            crate::CorrectorField {
                key: field.key.into(), label: field.label.into(), stage: stage_key(field.stage).into(),
                tool: field_tool(field.key, field.stage).into(),
                value, minimum: field.min, maximum: field.max,
                wheel_x: self.wheel_position(field.key.trim_end_matches("_r")).0,
                wheel_y: self.wheel_position(field.key.trim_end_matches("_r")).1,
                control: presentation.ui(&text, value),
                pair_value: match field.key {
                    "qualifier_hue" => self.config.qualifier.width,
                    "qualifier_saturation_min" => self.config.qualifier.saturation_max,
                    "qualifier_lightness_min" => self.config.qualifier.lightness_max,
                    "shadow_pivot" => self.config.hdr_zones.highlight_pivot,
                    _ => value,
                },
                position: match field.key.rsplit('_').next() {
                    Some("shadows") => 0.0, Some("low") => 2.0 / 7.0, Some("middle") => 4.0 / 7.0, _ => 1.0,
                },
                curve_path: if field.stage == Stage::Curves && field.key.ends_with("_shadows") {
                    let values = match field_tool(field.key, field.stage) {
                        "red" => self.config.curves.red,
                        "green" => self.config.curves.green,
                        "blue" => self.config.curves.blue,
                        _ => self.config.curves.master,
                    };
                    curve_path(values).into()
                } else { "".into() },
            }
        }).collect::<Vec<_>>();
        update_model(&self.fields, values);
        ModelRc::from(self.fields.clone())
    }
    fn presentation(&self, key: &str, label: &str, min: f32, max: f32, default: f32) -> crate::parameter_presentation::Presentation {
        let mut presentation = crate::node_parameters::corrector_presentation(key, label, min, max, default);
        crate::parameter_presentation::apply_overrides(&mut presentation, &self.appearance, "corrector", key);
        presentation
    }
    pub fn wheel_position(&self, prefix: &str) -> (f32, f32) {
        let r = self.config.field_value(&format!("{prefix}_r")).unwrap_or(0.0);
        let g = self.config.field_value(&format!("{prefix}_g")).unwrap_or(0.0);
        let b = self.config.field_value(&format!("{prefix}_b")).unwrap_or(0.0);
        ((r - (g + b) * 0.5) / 0.75, (g - b) / 0.8660254)
    }
    pub fn stages(&self) -> ModelRc<crate::CorrectorStage> {
        let values = [Stage::Primaries, Stage::HdrZones, Stage::RgbMixer, Stage::Curves, Stage::Qualifier].into_iter().map(|stage| crate::CorrectorStage {
            key: stage_key(stage).into(), label: match stage { Stage::Primaries => "Primaries", Stage::HdrZones => "HDR Zones", Stage::RgbMixer => "RGB Mixer", Stage::Curves => "Curves", Stage::Qualifier => "Qualifier" }.into(),
            active: self.config.stage_enabled(stage),
        }).collect::<Vec<_>>();
        update_model(&self.stages, values);
        ModelRc::from(self.stages.clone())
    }
    pub fn event(&mut self, action: &str, key: &str, value: &str) -> Result<CorrectorAction, String> {
        let result = self.apply_event(action, key, value);
        self.error = result.as_ref().err().cloned().unwrap_or_default();
        result
    }
    fn apply_event(&mut self, action: &str, key: &str, value: &str) -> Result<CorrectorAction, String> {
        if action == "cancel" {
            self.config = self.baseline.clone(); self.gesture = None;
            self.text.borrow_mut().clear();
            self.generation = self.generation.wrapping_add(1);
            return Ok(CorrectorAction::Cancel);
        }
        if action == "begin" {
            if self.gesture.is_none() { self.gesture = Some(self.config.clone()); }
            return Ok(CorrectorAction::None);
        }
        if action == "commit" && key.is_empty() && !self.error.is_empty() { return Err(self.error.clone()); }
        let mut candidate = self.config.clone();
        match action {
            "preview" => { self.text.borrow_mut().insert(key.into(), value.into()); }
            _ => { self.text.borrow_mut().clear(); }
        }
        match action {
            "preview" | "commit" if !key.is_empty() => {
                let field = COLOR_CORRECTOR_FIELDS.iter().find(|field| field.key == key).ok_or("Unknown Corrector field")?;
                let presentation = self.presentation(key, field.label, field.min, field.max, field.default);
                let number = if key == "qualifier_matte_output" {
                    QualifierOutput::from_choice(value)?.as_legacy()
                } else {
                    value.trim().parse::<f32>().map_err(|_| format!("{key}: enter a finite number"))?
                        / presentation.scale
                };
                candidate.set_field(key, number).map_err(|e| e.to_string())?;
            }
            "range" | "range-commit" => {
                let (lower, upper) = value.split_once(',').ok_or("Expected lower and upper values")?;
                let lower = lower.parse::<f32>().map_err(|_| "Invalid minimum")?;
                let upper = upper.parse::<f32>().map_err(|_| "Invalid maximum")?;
                match key {
                    "qualifier-saturation" => {
                        candidate.qualifier.saturation_min = lower;
                        candidate.qualifier.saturation_max = upper;
                    }
                    "qualifier-lightness" => {
                        candidate.qualifier.lightness_min = lower;
                        candidate.qualifier.lightness_max = upper;
                    }
                    "zone-centers" => {
                        candidate.hdr_zones.shadow_pivot = lower;
                        candidate.hdr_zones.highlight_pivot = upper;
                    }
                    _ => return Err("Unknown range".into()),
                }
            }
            "wheel" => {
                let (x, y) = value.split_once(',').ok_or("Invalid wheel coordinates")?;
                let x: f32 = x.parse().map_err(|_| "Invalid wheel x")?;
                let y: f32 = y.parse().map_err(|_| "Invalid wheel y")?;
                if !x.is_finite() || !y.is_finite() { return Err("Wheel coordinates must be finite".into()); }
                let radius = x.hypot(y).max(1.0);
                let (x, y) = (x / radius, y / radius);
                let source = self.gesture.as_ref().unwrap_or(&self.baseline);
                let keys = [format!("{key}_r"), format!("{key}_g"), format!("{key}_b")];
                let average = keys.iter().map(|k| source.field_value(k).ok_or("Unknown wheel")).collect::<Result<Vec<_>, _>>()?.iter().sum::<f32>() / 3.0;
                for (k, delta) in keys.iter().zip([x * 0.5, (-x * 0.5 + y * 0.8660254) * 0.5, (-x * 0.5 - y * 0.8660254) * 0.5]) {
                    candidate.set_field(k, average + delta).map_err(|e| e.to_string())?;
                }
            }
            "commit" => {},
            "enable" => candidate.enabled = parse_bool(value)?,
            "stage-enable" => candidate.set_stage_enabled(parse_stage(key)?, parse_bool(value)?),
            "reset" if key == "all" => {
                candidate.reset_stage(Stage::Primaries);
                candidate.reset_stage(Stage::HdrZones);
                candidate.reset_stage(Stage::RgbMixer);
                candidate.reset_stage(Stage::Curves);
                candidate.reset_stage(Stage::Qualifier);
            }
            "reset" => candidate.reset_stage(parse_stage(key)?),
            _ => return Err(format!("Unknown Corrector action: {action}")),
        }
        candidate.validate().map_err(|e| e.to_string())?;
        self.config = candidate;
        self.generation = self.generation.wrapping_add(1);
        if matches!(action, "preview" | "wheel" | "range") { return Ok(CorrectorAction::Preview(self.config.clone())); }
        self.gesture = None;
        if self.config != self.baseline { Ok(CorrectorAction::Commit(self.config.clone())) }
        else { Ok(CorrectorAction::Cancel) }
    }
}
fn curve_path(values: [f32; 4]) -> String {
    let positions = [8.0, 8.0 + 184.0 * 2.0 / 7.0, 8.0 + 184.0 * 4.0 / 7.0, 192.0];
    let heights = values.map(|value| 50.0 - value * 10.8);
    let mut commands = format!("M {} {}", positions[0], heights[0]);
    for i in 0..3 {
        let width = positions[i + 1] - positions[i];
        commands.push_str(&format!(
            " C {} {}, {} {}, {} {}",
            positions[i] + width / 3.0, heights[i],
            positions[i + 1] - width / 3.0, heights[i + 1],
            positions[i + 1], heights[i + 1],
        ));
    }
    commands
}

fn update_model<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    if model.row_count() != rows.len() { model.set_vec(rows); }
    else { for (index, value) in rows.into_iter().enumerate() {
        if model.row_data(index).as_ref() != Some(&value) { model.set_row_data(index, value); }
    } }
}
fn field_tool(key: &str, stage: Stage) -> &str {
    match stage {
        Stage::Primaries => key.strip_suffix("_r").or_else(|| key.strip_suffix("_g")).or_else(|| key.strip_suffix("_b")).unwrap_or("basic"),
        Stage::RgbMixer => "matrix",
        Stage::Qualifier => "qualifier",
        Stage::Curves => key.split('_').nth(1).unwrap_or("master"),
        Stage::HdrZones => key.strip_suffix("_exposure").or_else(|| key.strip_suffix("_saturation")).unwrap_or("ranges"),
    }
}
fn stage_key(stage: Stage) -> &'static str { match stage { Stage::Primaries => "primaries", Stage::HdrZones => "hdr_zones", Stage::RgbMixer => "rgb_mixer", Stage::Curves => "curves", Stage::Qualifier => "qualifier" } }
fn parse_stage(key: &str) -> Result<Stage, String> { match key { "primaries" => Ok(Stage::Primaries), "hdr_zones" => Ok(Stage::HdrZones), "rgb_mixer" => Ok(Stage::RgbMixer), "curves" => Ok(Stage::Curves), "qualifier" => Ok(Stage::Qualifier), _ => Err(format!("Unknown Corrector stage: {key}")) } }
fn parse_bool(value: &str) -> Result<bool, String> { match value { "true" => Ok(true), "false" => Ok(false), _ => Err("Expected true or false".into()) } }
