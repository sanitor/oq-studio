use open_quartz::inference::{BackendPreference, ExecutionPolicy, InferenceConfig};
#[cfg(any(target_os = "ios", target_os = "android"))]
use open_quartz::inference::PreparedInferenceModel;
use open_quartz::project::catalog::{inference_models, InferenceModelDescriptor};
use open_quartz::project::{
    Graph, InferenceSource, NodeFactoryRequest, NodeType, Position, ProjectNode,
};
#[cfg(not(target_os = "android"))]
use open_quartz::resources::models::ModelStore;
use std::path::PathBuf;
use std::sync::LazyLock;

pub(crate) const LABEL: &str = "Person Matte";
const MODEL: &str = "u2netp";

pub(crate) fn policy() -> ExecutionPolicy {
    ExecutionPolicy {
        backend: BackendPreference::Auto,
        ..ExecutionPolicy::resident()
    }
}

static DESCRIPTOR: LazyLock<InferenceModelDescriptor> = LazyLock::new(|| {
    inference_models()
        .into_iter()
        .find(|entry| entry.id == MODEL)
        .expect("Person Matte is backed by a built-in catalog model")
});

pub(crate) fn factory(position: Position) -> NodeFactoryRequest {
    NodeFactoryRequest::Inference {
        position: Some(position),
        label: LABEL.into(),
        template_name: Some(LABEL.into()),
        model_id: Some(MODEL.into()),
        catalog_id: Some(MODEL.into()),
        inputs: DESCRIPTOR.expected_io.inputs.clone(),
        outputs: DESCRIPTOR.expected_io.outputs.clone(),
    }
}

pub(crate) fn is_effect(node: &ProjectNode) -> bool {
    let data = &node.data;
    node.node_type == NodeType::Inference
        && data.inference_source == Some(InferenceSource::Catalog)
        && data.inference_model_id.as_deref() == Some(MODEL)
        && data.inference_catalog_id.as_deref() == Some(MODEL)
        && data.inference_policy.as_ref() == Some(&policy())
        && data.inference_params.is_none()
        && data.inference_model_path.is_none()
        && data.shader_code.is_empty()
        && crate::clip_pipeline::ports_match(&data.inputs, &DESCRIPTOR.expected_io.inputs)
        && crate::clip_pipeline::ports_match(&data.outputs, &DESCRIPTOR.expected_io.outputs)
}

fn model_directory() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("OPEN_QUARTZ_STUDIO_MODEL_DIR") {
        return Ok(path.into());
    }
    #[cfg(any(target_os = "ios", target_os = "android"))]
    return crate::mobile_dialog::storage_dir().map(|path| path.join("Models"));
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let directory = if cfg!(windows) {
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        } else {
            std::env::var_os("HOME")
                .map(|path| PathBuf::from(path).join("Library/Application Support"))
        }
        .ok_or("Cannot locate the Studio model cache")?;
        Ok(directory.join("OpenQuartz Studio").join("Models"))
    }
}

#[cfg(target_os = "android")]
fn model_bytes(check: &impl Fn() -> Result<(), String>) -> Result<Vec<u8>, String> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};
    let verify = |bytes: &[u8]| {
        bytes.len() as u64 == DESCRIPTOR.file_size
            && format!("{:x}", Sha256::digest(bytes)) == DESCRIPTOR.sha256
    };
    let directory = model_directory()?;
    let path = directory.join("u2netp.onnx");
    let loaded = || {
        (path.metadata().ok()?.len() == DESCRIPTOR.file_size)
            .then(|| std::fs::read(&path).ok())
            .flatten()
            .filter(|bytes| verify(bytes))
    };
    if let Some(bytes) = loaded() {
        return Ok(bytes);
    }
    let io_error = |error: std::io::Error| error.to_string();
    std::fs::create_dir_all(&directory).map_err(io_error)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(directory.join(".u2netp.lock"))
        .map_err(io_error)?;
    loop {
        check()?;
        match crate::file_lock::try_lock(&lock) {
            Ok(()) => break,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(std::time::Duration::from_millis(30))
            }
            Err(error) => return Err(error.to_string()),
        }
    }
    if let Some(bytes) = loaded() {
        return Ok(bytes);
    }
    let http = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .map_err(|error| error.to_string())?;
    let response = http
        .get(&DESCRIPTOR.download_url)
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(|error| format!("Person Matte model download failed: {error}"))?;
    let mut bounded = response.take(DESCRIPTOR.file_size + 1);
    let mut bytes = Vec::with_capacity(DESCRIPTOR.file_size as usize);
    let mut block = [0; 32 * 1024];
    loop {
        check()?;
        let count = bounded.read(&mut block).map_err(io_error)?;
        if count == 0 {
            break;
        }
        bytes.extend_from_slice(&block[..count]);
    }
    if !verify(&bytes) {
        return Err("Person Matte model failed its integrity check".into());
    }
    let mut temporary = tempfile::NamedTempFile::new_in(directory).map_err(io_error)?;
    temporary.write_all(&bytes).map_err(io_error)?;
    temporary.as_file().sync_all().map_err(io_error)?;
    temporary.persist(path).map_err(|error| error.to_string())?;
    Ok(bytes)
}

pub(crate) fn stage(
    prepared: &mut open_quartz::execution::PreparedNativeGraph,
    previous: Option<&Graph>,
    check: impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    let pending: Vec<_> = prepared
        .graph()
        .nodes
        .iter()
        .filter(|node| node.node_type == NodeType::Inference)
        .filter(|node| {
            !previous.is_some_and(|old| {
                old.nodes
                    .iter()
                    .any(|prior| prior.id == node.id && is_effect(prior))
            })
        })
        .map(|node| node.id.clone())
        .collect();
    if pending.is_empty() {
        return Ok(());
    }
    #[cfg(not(target_os = "android"))]
    let store = ModelStore::new(model_directory()?);
    #[cfg(not(target_os = "android"))]
    let path = store.download(
        MODEL,
        &DESCRIPTOR.download_url,
        DESCRIPTOR.file_size,
        &DESCRIPTOR.sha256,
        |_, _| check(),
    )?;
    #[cfg(target_os = "ios")]
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    #[cfg(all(not(target_os = "ios"), not(target_os = "android")))]
    let _ = path;
    #[cfg(target_os = "android")]
    let bytes = model_bytes(&check)?;
    for node in pending {
        check()?;
        let config = InferenceConfig {
            model_id: MODEL.into(),
            task: DESCRIPTOR.task,
            target_size: 320,
            policy: policy(),
            ..InferenceConfig::default()
        };
        #[cfg(any(target_os = "ios", target_os = "android"))]
        let model = PreparedInferenceModel::from_memory(&bytes, config)?;
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        let model = store.open_cached(MODEL, config)?;
        prepared.stage_inference(&node, model)?;
    }
    Ok(())
}
