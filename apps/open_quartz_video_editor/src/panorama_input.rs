use crate::clip_pipeline::{ClipPipeline, SOURCE_ID};
use crate::document::MediaAsset;
use open_quartz::project::{Edge, Graph};

pub(crate) const REAR_SOURCE: &str = "panorama-rear-video";
pub(crate) const LENS_SYNC_TOLERANCE_NS: u64 = 1_000_000;

pub(crate) fn original_tracks(asset: &MediaAsset) -> Option<[u32; 2]> {
    let panorama = asset.panorama.as_ref()?;
    if panorama.preview_proxy && asset.camera_proxy().is_some() {
        return None;
    }
    panorama.original_tracks
}

pub(crate) fn preview_proxy(asset: &MediaAsset) -> Option<&crate::document::PanoramaProxy> {
    asset.panorama.as_ref().filter(|source| source.preview_proxy)?;
    asset.camera_proxy()
}

pub(crate) fn rear_source(front: &str) -> String {
    format!("{front}:{REAR_SOURCE}")
}

#[cfg(any(target_os = "ios", target_os = "android", all(any(target_os = "macos", windows), debug_assertions, feature = "hosted-e2e")))]
pub(crate) fn primary_source(rear: &str) -> Option<&str> {
    let (front, suffix) = rear.rsplit_once(':')?;
    (suffix == REAR_SOURCE).then_some(front)
}

pub(crate) fn configure(asset: &MediaAsset, graph: &mut Graph) -> Result<(), String> {
    let separate = original_tracks(asset).is_some();
    let proxy = preview_proxy(asset);
    if !separate && proxy.is_none() {
        return Ok(());
    }
    let stitch = graph.nodes.iter_mut().find(|node| ClipPipeline::is_panorama_preview(node))
        .ok_or("Panoramic footage requires its 360 Stitch node")?;
    let sample = "let color = textureSampleLevel(image, imageSampler, vec2f((local.x + side) * 0.5, local.y), 0.0);";
    if !stitch.data.shader_code.contains(sample) {
        return Err("360 Stitch is missing its calibrated lens sampling expression".into());
    }
    if !separate {
        if proxy.is_some_and(|proxy| !proxy.left_is_first) {
            stitch.data.shader_code = stitch.data.shader_code.replace(sample,
                "let color = textureSampleLevel(image, imageSampler, vec2f((local.x + 1.0 - side) * 0.5, local.y), 0.0);");
        }
        return Ok(());
    }

    let mut rear_port = stitch.data.inputs.iter().find(|port| port.label == "image")
        .ok_or("360 Stitch has no lens texture input")?.clone();
    let stitch_id = stitch.id.clone();
    if !graph.edges.iter().any(|edge| {
        edge.source == SOURCE_ID && edge.target == stitch_id && edge.target_handle == rear_port.id
    }) {
        return Err("Connect the camera source directly to 360 Stitch".into());
    }
    rear_port.id = format!("{stitch_id}:rear-image");
    rear_port.label = "rearImage".into();
    stitch.data.shader_code = stitch.data.shader_code.replace(sample,
        "var color = textureSampleLevel(image, imageSampler, local, 0.0);\n         if side > 0.5 { color = textureSampleLevel(rearImage, rearImageSampler, local, 0.0); }");
    stitch.data.shader_code.push_str(
        "\n@group(0) @binding(18) var rearImage: texture_2d<f32>;\n         @group(0) @binding(19) var rearImageSampler: sampler;\n");
    stitch.data.extra.insert("videoSyncToleranceNs".into(), serde_json::json!(LENS_SYNC_TOLERANCE_NS));
    stitch.data.inputs.push(rear_port.clone());

    let mut rear = graph.nodes.iter().find(|node| node.id == SOURCE_ID)
        .ok_or("Panoramic clip source is missing")?.clone();
    rear.id = rear_source(SOURCE_ID);
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        rear.data.input_mode = Some(open_quartz::project::InputMode::Image);
    }
    let output = rear.data.outputs.first_mut().ok_or("Panoramic source has no texture output")?;
    output.id = format!("{}:texture", rear.id);
    graph.edges.push(Edge {
        id: format!("{stitch_id}:rear-video"),
        source: rear.id.clone(),
        source_handle: output.id.clone(),
        target: stitch_id,
        target_handle: rear_port.id,
    });
    graph.nodes.push(rear);
    Ok(())
}
