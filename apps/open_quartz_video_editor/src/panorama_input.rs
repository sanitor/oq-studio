use crate::clip_pipeline::{ClipPipeline, SOURCE_ID};
use crate::document::MediaAsset;
use open_quartz::project::{Edge, Graph};

pub(crate) const REAR_SOURCE: &str = "panorama-rear-video";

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

pub(crate) fn configure(asset: &MediaAsset, graph: &mut Graph) -> Result<(), String> {
    let separate = original_tracks(asset).is_some();
    if !separate && preview_proxy(asset).is_none() {
        return Ok(());
    }
    if cfg!(any(target_os = "ios", target_os = "android")) {
        return Err("X4 source tracks are currently available in desktop Studio".into());
    }
    let stitch = graph.nodes.iter_mut().find(|node| ClipPipeline::is_panorama_preview(node))
        .ok_or("X4 footage requires its 360 Stitch node")?;
    let sample = "let color = textureSampleLevel(image, imageSampler, vec2f((local.x + side) * 0.5, local.y), 0.0);";
    if !stitch.data.shader_code.contains(sample) {
        return Err("360 Stitch is missing its calibrated lens sampling expression".into());
    }
    if !separate {
        stitch.data.shader_code = stitch.data.shader_code.replace(sample,
            "let color = textureSampleLevel(image, imageSampler, vec2f((local.x + 1.0 - side) * 0.5, local.y), 0.0);");
        return Ok(());
    }

    let mut rear_port = stitch.data.inputs.iter().find(|port| port.label == "image")
        .ok_or("360 Stitch has no lens texture input")?.clone();
    let stitch_id = stitch.id.clone();
    if !graph.edges.iter().any(|edge| {
        edge.source == SOURCE_ID && edge.target == stitch_id && edge.target_handle == rear_port.id
    }) {
        return Err("Connect the X4 source directly to 360 Stitch".into());
    }
    rear_port.id = format!("{stitch_id}:rear-image");
    rear_port.label = "rearImage".into();
    stitch.data.shader_code = stitch.data.shader_code.replace(sample,
        "var color = textureSampleLevel(image, imageSampler, local, 0.0);\n         if side > 0.5 { color = textureSampleLevel(rearImage, rearImageSampler, local, 0.0); }");
    stitch.data.shader_code.push_str(
        "\n@group(0) @binding(18) var rearImage: texture_2d<f32>;\n         @group(0) @binding(19) var rearImageSampler: sampler;\n");
    stitch.data.extra.insert("videoSyncToleranceNs".into(), serde_json::json!(1_000_000));
    stitch.data.inputs.push(rear_port.clone());

    let mut rear = graph.nodes.iter().find(|node| node.id == SOURCE_ID)
        .ok_or("X4 clip source is missing")?.clone();
    rear.id = rear_source(SOURCE_ID);
    let output = rear.data.outputs.first_mut().ok_or("X4 source has no texture output")?;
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
