use super::{super::*, PreviewSources};
use crate::{
    audio_mix::AudioMix,
    delivery::{Cadence, ExportColor, ExportOptions},
    document::publish_new_artifact,
    output_queue::Phase,
};
use std::{
    fs::File,
    io::{BufWriter, Write},
    ops::Range,
    path::Path,
    process::{Child, Command, Stdio},
};

#[path = "mobile_mp4.rs"]
mod mp4;

struct Encoder(Child);

impl Encoder {
    fn finish(&mut self, cancel: &AtomicBool, log: &Path) -> Result<bool, String> {
        while !cancel.load(Ordering::Acquire) {
            if let Some(status) = self.0.try_wait().map_err(|error| error.to_string())? {
                return if status.success() {
                    Ok(true)
                } else {
                    Err(format!(
                        "Hosted encoder failed: {}",
                        std::fs::read_to_string(log).unwrap_or_default()
                    ))
                };
            }
            thread::park_timeout(Duration::from_millis(5));
        }
        Ok(false)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(crate) fn run(
    render: RenderDevice,
    mut project: ProjectData,
    revision: u64,
    path: &Path,
    frames: Range<u64>,
    options: ExportOptions,
    cancel: &Arc<AtomicBool>,
    progress: &Mutex<(String, Option<Phase>)>,
) -> Result<bool, String> {
    let master = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mov"));
    if path.exists() {
        return Err(if master {
            "Output already exists".into()
        } else {
            "Export target already exists".into()
        });
    }
    let format = if master { "ProRes" } else { "MP4" };
    let hdr = !master && options.color != ExportColor::Sdr;
    if hdr {
        crate::delivery::validate_hdr_range(&project, &frames)?;
        project.managed_color = true;
    }
    let directory = path.parent().ok_or("Output directory is missing")?;
    let staging = tempfile::Builder::new()
        .prefix(".oq-hosted-export-")
        .tempdir_in(directory)
        .map_err(|error| error.to_string())?;
    let fps = if master {
        project.fps
    } else {
        options.fps(project.fps)
    };
    let cadence = Cadence::new(frames.start, project.fps, fps);
    let total = cadence.boundary(frames.end)?;
    if !master {
        (project.width, project.height) = options.extent(project.width, project.height);
    }
    let (width, height) = (project.width, project.height);
    let ids = sequence_export::video_source_ids(&project, frames.end, &cadence, total, cancel)?;
    for asset in project
        .assets
        .iter()
        .filter(|asset| ids.contains(&asset.id) && !asset.online)
    {
        return Err(format!("Media offline: {} — use Relink", asset.name));
    }

    let samples =
        project.fps.frame_to_sample(frames.start)?..project.fps.frame_to_sample(frames.end)?;
    let audio = staging.path().join("audio.f32");
    let has_audio = if let Some(mut mix) = AudioMix::new(&project, cancel.clone(), Some(&samples))?
        .filter(|mix| mix.sources().next().is_some())
    {
        if !write_audio(
            &mut mix,
            samples,
            fps.frame_to_sample(total)?,
            &audio,
            cancel,
        )? {
            return Ok(false);
        }
        true
    } else {
        false
    };
    if cancel.load(Ordering::Acquire) {
        return Ok(false);
    }

    let mut command = Command::new(
        std::env::var_os("OPEN_QUARTZ_HOSTED_FFMPEG")
            .ok_or("Hosted FFmpeg executable was not configured")?,
    );
    command.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "rawvideo",
        "-pixel_format",
        if hdr { "yuv444p10le" } else { "rgba" },
        "-video_size",
        &format!("{width}x{height}"),
        "-framerate",
        &format!("{}/{}", fps.numerator, fps.denominator),
        "-i",
        "pipe:0",
    ]);
    // The Windows H.264/HEVC test encoder ships with an older MP4 muxer
    // whose millisecond edit list can truncate part of the last AAC frame.
    // Mux with the bundled current runtime at the source PCM sample rate.
    let mux_audio = cfg!(windows) && has_audio && !master;
    if has_audio && !mux_audio {
        command
            .args(["-f", "f32le", "-ar", "48000", "-ac", "2", "-i"])
            .arg(&audio)
            .args(["-c:a", if master { "pcm_s24le" } else { "aac" }]);
    }
    if master {
        command.args([
            "-c:v",
            "prores_ks",
            "-profile:v",
            "3",
            "-pix_fmt",
            "yuv422p10le",
            "-vendor",
            "apl0",
        ]);
    } else if hdr {
        let (transfer, profile) = if options.color == ExportColor::Hdr10 {
            (
                "smpte2084",
                "repeat-headers=1:pools=1:master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,50):max-cll=1000,400",
            )
        } else {
            ("arib-std-b67", "repeat-headers=1:pools=1")
        };
        command.args([
            "-c:v",
            "libx265",
            "-preset",
            "ultrafast",
            "-crf",
            "12",
            "-pix_fmt",
            "yuv420p10le",
            "-x265-params",
            profile,
            "-color_primaries",
            "bt2020",
            "-color_trc",
            transfer,
            "-colorspace",
            "bt2020nc",
            "-color_range",
            "tv",
            "-tag:v",
            "hvc1",
        ]);
    } else {
        command.args([
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "12",
            "-bf",
            "0",
            "-threads",
            "2",
            "-pix_fmt",
            "yuv420p",
            "-vf",
            "scale=out_color_matrix=bt709",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-colorspace",
            "bt709",
        ]);
    }
    let output = staging
        .path()
        .join(if master { "out.mov" } else { "out.mp4" });
    let encoded_video = if mux_audio {
        staging.path().join("video.mp4")
    } else {
        output.clone()
    };
    let log = staging.path().join("encoder.log");
    command
        .arg(&encoded_video)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(File::create(&log).map_err(|error| error.to_string())?);
    let mut encoder = Encoder(
        command
            .spawn()
            .map_err(|error| format!("Cannot start hosted encoder: {error}"))?,
    );
    let mut input = encoder
        .0
        .stdin
        .take()
        .ok_or("Hosted encoder input is unavailable")?;
    let mut pipeline =
        FramePipeline::from_render_device(render, PlaybackCapabilities { data_paths: vec![] });
    let mut sources = PreviewSources::default();
    let mut configured = None;
    let mut region = None;
    let mut epoch = 0;
    let mut planes = Vec::new();
    let rendered = (|| {
        for index in 0..total {
            if cancel.load(Ordering::Acquire) {
                return Ok(false);
            }
            let frame = cadence.sample(index)?;
            if region.as_ref().is_none_or(|(_, end)| index >= *end) {
                let (mut request, end) = sequence_region(&project, 0, revision, frame, frames.end)?;
                if hdr {
                    request.managed_view = false;
                }
                playback::configure_limits(&mut pipeline, &request, project.fps)?;
                let mut key = playback::configuration(&request)?;
                if hdr {
                    mobile_color::pack_delivery(&mut key.graph, options.color, width, height)?;
                }
                if configure_key(&mut pipeline, &mut configured, &request, key)?.0 {
                    sources.committed_region();
                }
                region = Some((request, cadence.boundary(end)?));
                epoch += 1;
            }
            let (request, _) = region
                .as_ref()
                .ok_or("Hosted export cannot resolve the next region")?;
            let (timeline_ns, times) = sequence_source_times(&project, request, frame)?;
            sources.upload(&mut pipeline, request, &times)?;
            let demand = FrameDemand {
                request_id: index + 1,
                graph_revision: pipeline.revision(),
                output_node_id: OUTPUT_ID.into(),
                sources: Vec::new(),
                input: FrameEvaluationInput {
                    stamp: FrameStamp {
                        epoch,
                        frame: index + 1,
                        timeline_ns,
                        deadline_ns: 0,
                    },
                    previous_timeline_ns: timeline_ns,
                    date: [0.0; 4],
                    mouse: [0.0; 4],
                    resolution: [width as f32, height as f32, 1.0],
                },
            };
            let Some(pixels) =
                export_frame::render_frame(&mut pipeline, demand, width, height, cancel)?
            else {
                return Ok(false);
            };
            let bytes = if hdr {
                planes.clear();
                for shift in [0, 10, 20] {
                    for word in pixels.chunks_exact(4) {
                        let code =
                            ((u32::from_le_bytes(word.try_into().unwrap()) >> shift) & 1023) as u16;
                        planes.extend_from_slice(&code.to_le_bytes());
                    }
                }
                &planes
            } else {
                &pixels
            };
            input
                .write_all(bytes)
                .map_err(|error| format!("Hosted encoder input failed: {error}"))?;
            progress.lock().unwrap().0 =
                format!("Exporting {format} · {} / {total} frames", index + 1);
        }
        Ok::<_, String>(true)
    })();
    drop(input);
    let disposed = pipeline.dispose();
    if !rendered? || cancel.load(Ordering::Acquire) {
        return Ok(false);
    }
    disposed?;
    if !encoder.finish(cancel, &log)? {
        return Ok(false);
    }
    if mux_audio {
        let runtime = std::env::var_os("OPEN_QUARTZ_FFMPEG_PATH")
            .ok_or("Bundled FFmpeg executable was not configured")?;
        let mux_log = staging.path().join("mux.log");
        let mut muxer = Encoder(
            Command::new(runtime)
                .args(["-hide_banner", "-loglevel", "error", "-i"])
                .arg(&encoded_video)
                .args(["-f", "f32le", "-ar", "48000", "-ac", "2", "-i"])
                .arg(&audio)
                .args([
                    "-map",
                    "0:v:0",
                    "-map",
                    "1:a:0",
                    "-c:v",
                    "copy",
                    "-c:a",
                    "aac",
                    "-movie_timescale",
                    "48000",
                ])
                .arg(&output)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(File::create(&mux_log).map_err(|error| error.to_string())?)
                .spawn()
                .map_err(|error| format!("Cannot start hosted muxer: {error}"))?,
        );
        if !muxer.finish(cancel, &mux_log)? {
            return Ok(false);
        }
    }
    if !master && options.color == ExportColor::Hdr10 {
        mp4::attach_hdr10_mastering(&output)?;
    }
    File::options()
        .write(true)
        .open(&output)
        .and_then(|file| file.sync_all())
        .map_err(|error| error.to_string())?;
    publish_new_artifact(&output, path).map_err(|error| error.to_string())?;
    Ok(true)
}

fn write_audio(
    mix: &mut crate::audio_mix::AudioMix,
    source: Range<u64>,
    duration: u64,
    path: &Path,
    cancel: &AtomicBool,
) -> Result<bool, String> {
    let mut file = BufWriter::new(File::create(path).map_err(|error| error.to_string())?);
    let mut samples = [[0.0; 2]; 1024];
    for offset in (0..duration).step_by(samples.len()) {
        if cancel.load(Ordering::Acquire) {
            return Ok(false);
        }
        let length = (duration - offset).min(samples.len() as u64) as usize;
        let start = source.start + offset;
        let selected = source.end.saturating_sub(start).min(length as u64) as usize;
        samples[..length].fill([0.0; 2]);
        mix.render(start, &mut samples[..selected])?;
        for value in samples[..length].iter().flatten() {
            file.write_all(&value.to_le_bytes())
                .map_err(|error| error.to_string())?;
        }
    }
    file.flush().map_err(|error| error.to_string())?;
    Ok(true)
}
