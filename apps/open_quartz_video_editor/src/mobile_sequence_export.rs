use super::{
    configure_key, mobile_color, playback, sequence_region, sequence_source_times, FrameAdmission, FrameDemand,
    FrameEvaluationInput, FrameOutcome, FramePipeline, FrameStamp, PlaybackCapabilities,
    ProjectData, RenderDevice, OUTPUT_ID,
};
use crate::{
    audio_mix::AudioMix,
    delivery::{Cadence, ExportColor, ExportOptions},
    document::{fingerprint_until, publish_new_artifact},
    mobile_audio,
    mobile_video::{Encoder, PreviewSources},
    output_queue::Phase,
};
use std::{
    fs::File,
    ops::Range,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

#[path = "mobile_mp4.rs"]
mod mp4;
#[path = "mobile_master.rs"]
mod master;

enum MovieWriter {
    Mp4(Encoder),
    Master(master::Writer),
}

impl MovieWriter {
    fn frame(&mut self, pixels: &mut [u8], index: u64) -> Result<(), String> {
        match self {
            Self::Mp4(writer) => writer.frame(pixels, index),
            Self::Master(writer) => writer.video(pixels, index),
        }
    }
    fn finish(&mut self, total: u64) -> Result<(), String> {
        match self {
            Self::Mp4(writer) => writer.finish(total),
            Self::Master(writer) => writer.finish(total),
        }
    }
}

pub(super) fn run(
    render: RenderDevice,
    mut project: ProjectData,
    revision: u64,
    path: &Path,
    frames: Range<u64>,
    options: ExportOptions,
    cancel: &Arc<AtomicBool>,
    progress: &Mutex<(String, Option<Phase>)>,
) -> Result<bool, String> {
    if path.exists() {
        return Err("Export target already exists".into());
    }
    let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or_default();
    let master = extension.eq_ignore_ascii_case("mov");
    if !master && !extension.eq_ignore_ascii_case("mp4") {
        return Err("Choose an MP4 or MOV export target".into());
    }
    let format = if master { "ProRes" } else { "MP4" };
    let hdr = !master && options.color != ExportColor::Sdr;
    if hdr {
        crate::delivery::validate_hdr_range(&project, &frames)?;
        project.managed_color = true;
    }
    // A queued snapshot can outlive a temporary outage at its original path.
    // Revalidate restored files without substituting media from the current project.
    for asset in project.assets.iter_mut().filter(|asset| !asset.online) {
        let path = Path::new(&asset.path);
        asset.online = path.is_file()
            && fingerprint_until(path, || cancel.load(Ordering::Acquire))
                .is_ok_and(|digest| digest == asset.fingerprint);
        if cancel.load(Ordering::Acquire) {
            return Ok(false);
        }
    }
    let inputs =
        project.fps.frame_to_sample(frames.start)?..project.fps.frame_to_sample(frames.end)?;
    let mut audio = AudioMix::new(&project, cancel.clone(), Some(&inputs))?
        .filter(|mix| mix.sources().next().is_some());
    let (width, height) = if master { (project.width, project.height) }
        else { options.extent(project.width, project.height) };
    if width == 0 || height == 0 || width % 2 != 0 || (!master && height % 2 != 0) {
        return Err(format!("Unsupported {format} output dimensions"));
    }
    (project.width, project.height) = (width, height);
    let fps = if master { project.fps } else { options.fps(project.fps) };
    let cadence = Cadence::new(frames.start, project.fps, fps);
    let total = cadence.boundary(frames.end)?;
    let directory = path.parent().ok_or("Output directory is missing")?;
    let staging = tempfile::Builder::new()
        .prefix(".oq-export-")
        .tempdir_in(directory)
        .map_err(|error| format!("Cannot stage {format} export: {error}"))?;
    let temporary = staging.path().join(if master { "video.mov" } else { "video.mp4" });
    let mut encoder = if master {
        MovieWriter::Master(master::Writer::open(&temporary, width, height, fps, audio.is_some())?)
    } else {
        MovieWriter::Mp4(Encoder::open_with_color(
            &temporary, width, height, fps, options.bitrate(width, height), options.color,
        )?)
    };
    let mut pipeline =
        FramePipeline::from_render_device(render, PlaybackCapabilities { data_paths: vec![] });
    let mut sources = PreviewSources::default();
    let mut configured = None;
    let mut region = None;
    let mut epoch = 0;
    let mut position = inputs.start;
    let mut stereo = [[0.0; 2]; 1024];
    let rendered: Result<bool, String> = (|| {
        for index in 0..total {
            if cancel.load(Ordering::Acquire) {
                return Ok(false);
            }
            let frame = cadence.sample(index)?;
            if region.as_ref().is_none_or(|(_, end)| index >= *end) {
                let (mut request, end) = sequence_region(&project, 0, revision, frame, frames.end)?;
                if hdr { request.managed_view = false; }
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
            let (request, _) = region.as_ref().ok_or("Missing export render region")?;
            let (timeline_ns, times) = sequence_source_times(&project, request, frame)?;
            sources.upload(
                &mut pipeline,
                request.sources().map(|(node, asset, initial)| {
                    let target = times.get(&node).copied().unwrap_or(initial);
                    (node, asset, target)
                }),
            )?;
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
            let Some(mut pixels) = render_frame(&mut pipeline, demand, width, height, cancel)?
            else {
                return Ok(false);
            };
            encoder.frame(&mut pixels, index)?;
            if let (MovieWriter::Master(writer), Some(mix)) = (&mut encoder, &mut audio) {
                let end = fps.frame_to_sample(frame + 1)?.min(inputs.end);
                while position < end {
                    if cancel.load(Ordering::Acquire) { return Ok(false); }
                    let count = (end - position).min(stereo.len() as u64) as usize;
                    let block = &mut stereo[..count];
                    mix.render(position, block)?;
                    writer.audio(block)?;
                    position += count as u64;
                }
            }
            progress.lock().unwrap().0 = format!("Exporting {format} · {} / {total} frames", index + 1);
        }
        if cancel.load(Ordering::Acquire) {
            return Ok(false);
        }
        progress.lock().unwrap().0 = format!("Finalizing {format}…");
        encoder.finish(total)?;
        Ok(true)
    })();
    let disposed = pipeline.dispose();
    if !rendered? || cancel.load(Ordering::Acquire) {
        return Ok(false);
    }
    disposed?;
    drop(encoder);
    drop(sources);
    let temporary = if let Some(mut mix) = audio.filter(|_| !master) {
        progress.lock().unwrap().0 = "Encoding AAC…".into();
        let sound = staging.path().join("sound.m4a");
        let combined = staging.path().join("combined.mp4");
        if !encode_audio(
            &mut mix,
            inputs,
            fps.frame_to_sample(total)?,
            &sound,
            cancel,
        )? {
            return Ok(false);
        }
        progress.lock().unwrap().0 = "Combining MP4 tracks…".into();
        let end_us = i64::try_from(fps.frames_to_ns(total)? / 1000)
            .map_err(|_| "Output duration exceeds the MP4 time range")?;
        #[cfg(target_os = "ios")]
        {
            let priming = mobile_audio::mux(&temporary, &sound, &combined, end_us)?;
            mp4::preserve_aac_priming(&combined, priming)?;
        }
        #[cfg(target_os = "android")]
        mobile_audio::mux(&temporary, &sound, &combined, end_us)?;
        combined
    } else {
        temporary
    };
    if hdr && options.color == ExportColor::Hdr10 {
        mp4::attach_hdr10_mastering(&temporary)?;
    }
    File::open(&temporary)
        .and_then(|file| file.sync_all())
        .map_err(|error| error.to_string())?;
    if cancel.load(Ordering::Acquire) {
        return Ok(false);
    }
    publish_new_artifact(&temporary, path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            "Export target already exists".into()
        } else {
            format!("Cannot publish {format}: {error}")
        }
    })?;
    if let Ok(folder) = File::open(directory) {
        let _ = folder.sync_all();
    }
    Ok(true)
}

fn encode_audio(
    mix: &mut AudioMix,
    input: Range<u64>,
    duration: u64,
    destination: &Path,
    cancel: &AtomicBool,
) -> Result<bool, String> {
    let mut aac = mobile_audio::Encoder::open(destination)?;
    let mut stereo = [[0.0; 2]; 1024];
    let mut pcm = [0; 2048];
    for frame in (0..duration).step_by(stereo.len()) {
        if cancel.load(Ordering::Acquire) {
            return Ok(false);
        }
        let count = (duration - frame).min(stereo.len() as u64) as usize;
        // Some AAC encoders drop a partial final codec frame. Pad the last
        // submitted block and let the MP4 muxer apply the requested end time.
        stereo.fill([0.0; 2]);
        let start = input
            .start
            .checked_add(frame)
            .ok_or("Audio export position overflow")?;
        let selected = input.end.saturating_sub(start).min(count as u64) as usize;
        if selected > 0 {
            mix.render(start, &mut stereo[..selected])?;
        }
        mobile_audio::to_pcm16(&stereo, &mut pcm);
        aac.write(&mut pcm)?;
    }
    aac.finish()?;
    Ok(!cancel.load(Ordering::Acquire))
}

fn render_frame(
    pipeline: &mut FramePipeline,
    demand: FrameDemand,
    width: u32,
    height: u32,
    cancel: &AtomicBool,
) -> Result<Option<Vec<u8>>, String> {
    let mut demand = Some(demand);
    let source_times = std::collections::BTreeMap::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(None);
        }
        if let Some(next) = demand.take() {
            match pipeline.submit_window_with_source_times(next, &source_times) {
                FrameAdmission::Accepted => {}
                FrameAdmission::WouldBlock(next) => demand = Some(next),
                FrameAdmission::Rejected { error, .. } => return Err(error),
            }
        }
        pipeline.progress();
        if let Some(completion) = pipeline.poll_completion() {
            return match completion.outcome {
                FrameOutcome::Submitted(output) => pollster::block_on(
                    pipeline
                        .backend()
                        .read_texture_rgba(&output.output().texture, width, height),
                )
                .map(Some),
                FrameOutcome::Failed(error) => Err(error),
                FrameOutcome::Cancelled => Err("Export frame was cancelled".into()),
            };
        }
        if Instant::now() >= deadline {
            return Err("Timed out rendering an MP4 frame".into());
        }
        thread::park_timeout(Duration::from_millis(2));
    }
}
