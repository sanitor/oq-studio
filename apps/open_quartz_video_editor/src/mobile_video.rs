use crate::document::MediaAsset;
use open_quartz::execution::FramePipeline;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Clone, Copy)]
pub(crate) struct VideoInfo {
    pub width: u32,
    pub height: u32,
    pub duration_ns: i64,
}

struct VideoFrame {
    pts_ns: i64,
    rgba: Vec<u8>,
}

#[cfg(target_os = "ios")]
#[path = "mobile_video_ios.rs"]
mod platform;
#[cfg(target_os = "android")]
#[path = "mobile_video_android.rs"]
mod platform;

#[cfg(all(target_os = "android", feature = "android-app"))]
pub(crate) use platform::initialize_android;

pub(crate) fn probe(path: &Path) -> Result<VideoInfo, String> {
    let mut session = platform::Decoder::open(path)?;
    session.frame_at(0)?;
    Ok(session.info)
}

struct Source {
    path: String,
    fingerprint: String,
    decoder: platform::Decoder,
    uploaded_target: Option<(u64, i64)>,
}

#[derive(Default)]
pub(crate) struct PreviewSources {
    sources: BTreeMap<String, Source>,
}

impl PreviewSources {
    pub(crate) fn upload<'a>(
        &mut self,
        pipeline: &mut FramePipeline,
        inputs: impl Iterator<Item = (String, &'a MediaAsset, u64)>,
    ) -> Result<(Vec<(String, Option<i64>)>, u64), String> {
        let inputs = inputs.collect::<Vec<_>>();
        self.sources
            .retain(|node, _| inputs.iter().any(|(id, _, _)| id == node));
        let mut timestamps = Vec::with_capacity(inputs.len());
        let mut uploaded = 0;
        for (node, asset, target) in inputs {
            if !self.sources.get(&node).is_some_and(|source| {
                source.path == asset.path && source.fingerprint == asset.fingerprint
            }) {
                let decoder = platform::Decoder::open(Path::new(&asset.path))?;
                if (decoder.info.width, decoder.info.height) != (asset.width, asset.height) {
                    return Err(format!(
                        "{} video dimensions changed since import",
                        asset.name
                    ));
                }
                self.sources.insert(
                    node.clone(),
                    Source {
                        path: asset.path.clone(),
                        fingerprint: asset.fingerprint.clone(),
                        decoder,
                        uploaded_target: None,
                    },
                );
            }
            let source = self.sources.get_mut(&node).unwrap();
            let pts = match source.uploaded_target {
                Some((last, pts)) if last == target && pipeline.has_output_texture(&node) => pts,
                _ => {
                    let frame = source.decoder.frame_at(target)?;
                    pipeline.upload_image(&node, &frame.rgba, asset.width, asset.height)?;
                    source.uploaded_target = Some((target, frame.pts_ns));
                    frame.pts_ns
                }
            };
            uploaded += u64::from(asset.width) * u64::from(asset.height) * 4;
            timestamps.push((node, Some(pts)));
        }
        Ok((timestamps, uploaded))
    }

    pub(crate) fn committed_region(&mut self) {
        for source in self.sources.values_mut() {
            source.uploaded_target = None;
        }
    }
}
