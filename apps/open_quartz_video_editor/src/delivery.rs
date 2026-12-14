use crate::document::{ProjectData, Rational};
use std::ops::Range;
use std::path::Path;

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct ExportOptions {
    pub resolution: i32,
    pub frame_rate: i32,
    pub quality: i32,
    pub color: ExportColor,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ExportColor {
    #[default]
    Sdr,
    Hdr10,
    Hlg,
}

#[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
pub(crate) fn validate_hdr_range(project: &ProjectData, frames: &Range<u64>) -> Result<(), String> {
    use crate::clip_pipeline::{BranchComposite, ClipPipeline, OUTPUT_ID, SOURCE_ID};
    for input in project.tracks.iter().filter(|track| track.visible).flat_map(|track| &track.clips) {
        if input.timeline_start >= frames.end || input.timeline_end()? <= frames.start { continue; }
        if project.assets.iter().find(|asset| asset.id == input.asset_id).is_some_and(|asset| asset.sequence_source().is_some()) {
            return Err("Nested sequences are not available in HDR export".into());
        }
        if input.pipeline.effective()?.graph().nodes.iter().any(|node| node.id != SOURCE_ID && node.id != OUTPUT_ID
            && node.node_type != open_quartz::project::NodeType::ColorCorrector
            && BranchComposite::from_node(node).is_none()
            && !ClipPipeline::is_lut(node))
        {
            return Err("HDR export supports Color Corrector and built-in clip composition. Remove legacy shader effects from the export range.".into());
        }
    }
    Ok(())
}

impl ExportColor {
    pub fn from_index(index: i32) -> Self {
        match index {
            1 => Self::Hdr10,
            2 => Self::Hlg,
            _ => Self::Sdr,
        }
    }
}
impl ExportOptions {
    pub fn extent(self, width: u32, height: u32) -> (u32, u32) {
        let (max_w, max_h) = match self.resolution {
            1 => (1280, 720),
            2 => (1920, 1080),
            3 => (3840, 2160),
            _ => return (width, height),
        };
        let scale = (f64::from(max_w) / f64::from(width)).min(f64::from(max_h) / f64::from(height));
        let even = |value: u32| (((f64::from(value) * scale / 2.0).round() as u32).max(1)) * 2;
        (even(width), even(height))
    }

    pub fn fps(self, original: Rational) -> Rational {
        let fps = match self.frame_rate {
            1 => 24,
            2 => 25,
            3 => 30,
            4 => 60,
            _ => return original,
        };
        Rational {
            numerator: fps,
            denominator: 1,
        }
    }

    pub fn bitrate(self, width: u32, height: u32) -> u64 {
        let quality = match self.quality {
            1 => 2,
            2 => 8,
            _ => 4,
        };
        (u64::from(width) * u64::from(height))
            .saturating_mul(quality)
            .clamp(2_000_000, 80_000_000)
    }

    pub fn summary(self, width: u32, height: u32, sequence_fps: Rational, frames: Range<u64>) -> String {
        let (width, height) = self.extent(width, height);
        let fps = self.fps(sequence_fps);
        let cadence = Cadence::new(frames.start, sequence_fps, fps);
        let Ok(count) = cadence.boundary(frames.end) else { return "Export range is too long".into() };
        let seconds = count as f64 * f64::from(fps.denominator) / f64::from(fps.numerator);
        let megabytes = self.bitrate(width, height) as f64 * seconds / 8_000_000.0;
        let color = match self.color {
            ExportColor::Sdr => "H.264",
            ExportColor::Hdr10 => "HEVC HDR10 PQ",
            ExportColor::Hlg => "HEVC HLG",
        };
        let fps = f64::from(fps.numerator) / f64::from(fps.denominator);
        format!("{width} × {height} · {fps:.2} fps · {color}\n{count} frames · ~{megabytes:.2} MB video")
    }
}

/// Output frame zero samples the start of the selected sequence range.
pub struct Cadence {
    start: u64,
    input: u128,
    output: u128,
}

impl Cadence {
    pub fn new(start: u64, source: Rational, output: Rational) -> Self {
        Self {
            start,
            input: source.numerator as u128 * output.denominator as u128,
            output: output.numerator as u128 * source.denominator as u128,
        }
    }

    pub fn sample(&self, frame: u64) -> Result<u64, String> {
        let offset = u128::from(frame) * self.input / self.output;
        u64::try_from(offset + u128::from(self.start))
            .map_err(|_| "Export source position overflow".into())
    }

    pub fn boundary(&self, frame: u64) -> Result<u64, String> {
        let offset = frame
            .checked_sub(self.start)
            .ok_or("Export boundary precedes its range")?;
        let length = (u128::from(offset) * self.output).div_ceil(self.input);
        u64::try_from(length).map_err(|_| "Export frame count overflow".into())
    }
}

pub fn export_srt(project: &ProjectData, range: Range<u64>, path: &Path) -> Result<(), String> {
    use std::fmt::Write;
    let mut text = String::new();
    let mut number = 0;
    for clip in project
        .tracks
        .iter()
        .filter(|track| track.subtitles)
        .flat_map(|track| &track.clips)
    {
        let start = clip.timeline_start.max(range.start);
        let end = clip.timeline_end()?.min(range.end);
        if start >= end {
            continue;
        }
        let relative_ms = |frame: u64| {
            u128::from(frame - range.start) * project.fps.denominator as u128 * 1000
                / project.fps.numerator as u128
        };
        let (start, end) = (relative_ms(start), relative_ms(end));
        if start >= end {
            return Err("A subtitle is shorter than SRT timestamp precision".into());
        }
        number += 1;
        let title = clip.title.as_ref().ok_or("Subtitle cue has no text")?;
        let cue = title
            .text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        writeln!(
            text,
            "{number}\n{} --> {}\n{cue}\n",
            srt_time(start),
            srt_time(end),
        )
        .map_err(|error| error.to_string())?;
    }
    if number == 0 {
        return Err("The selected range contains no subtitle cues".into());
    }
    crate::document::write_new_artifact(path, text.as_bytes())
}

fn srt_time(ms: u128) -> String {
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cadence_repeats_or_drops_frames_without_sampling_past_the_range() {
        let fps = |numerator| Rational {
            numerator,
            denominator: 1,
        };
        let slower = Cadence::new(17, fps(30), fps(24));
        assert_eq!(slower.boundary(29), Ok(10));
        assert_eq!(slower.sample(0), Ok(17));
        assert_eq!(slower.sample(9), Ok(28));
        let faster = Cadence::new(17, fps(25), fps(60));
        assert_eq!(faster.boundary(20), Ok(8));
        assert_eq!(faster.sample(7), Ok(19));
    }
}
