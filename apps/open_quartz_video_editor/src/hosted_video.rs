//! Hosted UI builds use software codecs where the runner has no native codec device.

use open_quartz::execution::FramePipeline;
use oq_media::hosted_video::Reader;
use std::collections::BTreeMap;
use std::path::Path;

#[path = "hosted_video_export.rs"]
pub(super) mod export;

#[derive(Default)]
pub(super) struct PreviewSources {
    nodes: BTreeMap<String, Source>,
}

struct Source {
    path: String,
    fingerprint: String,
    decoder: Reader,
    uploaded: Option<i64>,
}

impl PreviewSources {
    pub(super) fn committed_region(&mut self) {
        for source in self.nodes.values_mut() {
            source.uploaded = None;
        }
    }

    pub(super) fn upload(
        &mut self,
        pipeline: &mut FramePipeline,
        request: &super::PreviewRequest,
        times: &BTreeMap<String, u64>,
    ) -> Result<(Vec<(String, Option<i64>)>, u64), String> {
        let inputs: Vec<_> = request.sources().collect();
        self.nodes
            .retain(|node, _| inputs.iter().any(|(id, _, _)| id == node));
        let mut timestamps = Vec::with_capacity(inputs.len());
        let mut uploaded = 0;
        for (node, asset, initial) in inputs {
            if self.nodes.get(&node).is_none_or(|source| {
                source.path != asset.path || source.fingerprint != asset.fingerprint
            }) {
                let decoder = Reader::open(Path::new(&asset.path))?;
                self.nodes.insert(
                    node.clone(),
                    Source {
                        path: asset.path.clone(),
                        fingerprint: asset.fingerprint.clone(),
                        decoder,
                        uploaded: None,
                    },
                );
            }
            let source = self.nodes.get_mut(&node).unwrap();
            let frame = source
                .decoder
                .at(times.get(&node).copied().unwrap_or(initial))?;
            if source.uploaded != Some(frame.pts_ns) || !pipeline.has_output_texture(&node) {
                pipeline.upload_image(&node, &frame.rgba, frame.width, frame.height)?;
                uploaded += frame.rgba.len() as u64;
                source.uploaded = Some(frame.pts_ns);
            }
            timestamps.push((node, source.uploaded));
        }
        Ok((timestamps, uploaded))
    }
}

#[cfg(windows)]
pub(crate) fn present(
    backend: &open_quartz::rendering::GpuBackend,
    texture: &wgpu::Texture,
) -> Result<slint::Image, String> {
    let (width, height) = (texture.width(), texture.height());
    let rgba = pollster::block_on(backend.read_texture_rgba(texture, width, height))?;
    let data =
        slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&rgba, width, height);
    Ok(slint::Image::from_rgba8(data))
}
