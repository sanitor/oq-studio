use std::fs::{self, File, OpenOptions};
use std::path::Path;
use std::time::SystemTime;

pub(crate) const CACHE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

pub(crate) fn lock(path: &Path) -> Result<File, String> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|error| error.to_string())
}

pub(crate) fn make_room(directory: &Path, target: &Path, incoming: u64) -> Result<(), String> {
    let cache_error = |error: std::io::Error| error.to_string();
    let mut files = Vec::new();
    for entry in fs::read_dir(directory)
        .map_err(cache_error)?
        .filter_map(Result::ok)
    {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path == target
            || !name.strip_suffix(".mp4").is_some_and(|stem| {
                stem.len() == 64 && stem.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
        {
            continue;
        }
        let metadata = entry.metadata().map_err(cache_error)?;
        files.push((
            metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            path,
            metadata.len(),
        ));
    }
    files.sort();
    let mut total = files
        .iter()
        .fold(incoming, |sum, entry| sum.saturating_add(entry.2));
    for (_, path, size) in files {
        if total <= CACHE_BYTES {
            return Ok(());
        }
        let lease = lock(&path.with_extension("lock"))?;
        if crate::file_lock::try_lock(&lease).is_err() {
            continue;
        }
        fs::remove_file(&path).map_err(cache_error)?;
        let _ = fs::remove_file(path.with_extension("sha256"));
        total = total.saturating_sub(size);
    }
    if total > CACHE_BYTES {
        Err("Proxy cache has no evictable space".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_quota_evicts_unleased_entries_and_keeps_active_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let active = dir.path().join(format!("{}.mp4", "a".repeat(64)));
        let disposable = dir.path().join(format!("{}.mp4", "b".repeat(64)));
        let target = dir.path().join(format!("{}.mp4", "c".repeat(64)));
        for path in [&active, &disposable] {
            File::create(path)
                .unwrap()
                .set_len(CACHE_BYTES / 2)
                .unwrap();
        }
        let lease = lock(&active.with_extension("lock")).unwrap();
        crate::file_lock::try_lock_shared(&lease).unwrap();
        make_room(dir.path(), &target, 128).unwrap();
        assert!(active.is_file());
        assert!(!disposable.exists());
    }
}
