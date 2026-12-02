use robius_file_picker::{FileDialog, PickedFile, StartLocation};
use std::path::{Path, PathBuf};

pub(crate) fn storage_dir() -> Result<PathBuf, String> {
    robius_directories::ProjectDirs::from("org", "OpenQuartz", "Studio")
        .map(|dirs| dirs.data_local_dir().to_path_buf())
        .ok_or_else(|| "The app's file storage is unavailable".into())
}

pub(crate) fn pick_file(
    kind: &str,
    complete: impl FnOnce(Result<Option<PathBuf>, String>) + Send + 'static,
) -> Result<(), String> {
    let (title, extensions): (&str, &[&str]) = match kind {
        "import" => (
            "Import media",
            &[
                "mp4", "mov", "m4v", "mkv", "wav", "m4a", "aac", "png", "jpg", "jpeg",
            ],
        ),
        "open" => ("Open project", &["json"]),
        "import-otio" => ("Open timeline", &["otio"]),
        "srt" => ("Import subtitles", &["srt"]),
        "whisper-model" => ("Choose a Whisper model", &["bin"]),
        "lut" => ("Import LUT", &["cube"]),
        "relink" => ("Relink original", &[]),
        "copy-out" => ("Choose a file to export", &[]),
        _ => return Err("This action uses a local path on mobile".into()),
    };
    let mut dialog = FileDialog::new()
        .set_title(title)
        .set_start_location(StartLocation::Documents);
    if !extensions.is_empty() {
        dialog = dialog.add_filter(title, extensions);
    }
    let root = storage_dir()?;
    dialog
        .pick_file(move |result| {
            let result = result
                .map_err(|err| err.to_string())
                .and_then(|file| file.map(|file| persist_file(file, &root)).transpose());
            complete(result);
        })
        .map_err(|err| err.to_string())
}

fn persist_file(file: PickedFile, root: &Path) -> Result<PathBuf, String> {
    let name = file.file_name().ok_or("The selected file has no name")?;
    // Android document providers supply the display name used by the library
    // when materializing a content URI. Accept only a single filename.
    if Path::new(name).file_name().and_then(|part| part.to_str()) != Some(name) {
        return Err("The selected file has an invalid name".into());
    }
    let name = name.to_owned();
    let local = file.into_local_file().map_err(|err| err.to_string())?;
    let imports = root.join("Imports");
    std::fs::create_dir_all(&imports).map_err(|err| err.to_string())?;
    let staging = tempfile::Builder::new()
        .prefix("import-")
        .tempdir_in(&imports)
        .map_err(|err| err.to_string())?;
    std::fs::copy(local.path(), staging.path().join(&name)).map_err(|err| err.to_string())?;
    Ok(staging.keep().join(name))
}

pub(crate) fn export_file(
    path: PathBuf,
    complete: impl FnOnce(Result<bool, String>) + Send + 'static,
) -> Result<(), String> {
    if !path.is_absolute() || !path.is_file() {
        return Err("Choose an existing local file to export".into());
    }
    // On iOS this presents the Files export picker for an existing file.
    // On Android this copies the file to Downloads using the platform API.
    FileDialog::new()
        .save_to_downloads(path, move |result| {
            complete(
                result
                    .map(|file| file.is_some())
                    .map_err(|err| err.to_string()),
            );
        })
        .map_err(|err| err.to_string())
}
