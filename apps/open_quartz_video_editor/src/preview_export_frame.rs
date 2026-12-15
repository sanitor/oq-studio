use super::{FrameAdmission, FrameDemand, FrameOutcome, FramePipeline};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    thread,
    time::{Duration, Instant},
};

pub(super) fn render_frame(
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
