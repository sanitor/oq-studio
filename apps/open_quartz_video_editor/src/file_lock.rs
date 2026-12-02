use std::{fs::File, io};

#[cfg(not(target_os = "android"))]
pub(crate) fn try_lock(file: &File) -> io::Result<()> {
    file.try_lock().map_err(Into::into)
}

#[cfg(any(test, target_os = "macos", windows, target_os = "ios"))]
#[cfg(not(target_os = "android"))]
pub(crate) fn try_lock_shared(file: &File) -> io::Result<()> {
    file.try_lock_shared().map_err(Into::into)
}

#[cfg(target_os = "android")]
pub(crate) fn try_lock_shared(file: &File) -> io::Result<()> {
    rustix::fs::flock(file, rustix::fs::FlockOperation::NonBlockingLockShared)
        .map_err(Into::into)
}

#[cfg(target_os = "android")]
pub(crate) fn try_lock(file: &File) -> io::Result<()> {
    // std::fs::File::try_lock is unsupported on Android.
    rustix::fs::flock(file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .map_err(Into::into)
}

#[cfg(any(target_os = "macos", windows, target_os = "ios"))]
pub(crate) fn unlock(file: &File) -> io::Result<()> {
    file.unlock()
}

#[cfg(target_os = "android")]
pub(crate) fn unlock(file: &File) -> io::Result<()> {
    rustix::fs::flock(file, rustix::fs::FlockOperation::Unlock).map_err(Into::into)
}
