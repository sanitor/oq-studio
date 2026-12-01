use std::{fs::File, io};

#[cfg(not(target_os = "android"))]
pub(crate) fn try_lock(file: &File) -> io::Result<()> {
    file.try_lock().map_err(Into::into)
}

#[cfg(all(test, not(target_os = "android")))]
pub(crate) fn try_lock_shared(file: &File) -> io::Result<()> {
    file.try_lock_shared().map_err(Into::into)
}

#[cfg(all(test, target_os = "android"))]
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
