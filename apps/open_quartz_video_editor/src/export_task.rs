use super::{ProjectData, RenderDevice};
use crate::{delivery::ExportOptions, output_queue::Phase};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread::{self, JoinHandle};

pub struct ExportTask {
    cancel: Arc<AtomicBool>,
    progress: Arc<Mutex<(String, Option<Phase>)>>,
    worker: Option<JoinHandle<()>>,
}

impl ExportTask {
    pub fn start(
        render: RenderDevice,
        project: ProjectData,
        revision: u64,
        path: PathBuf,
        frames: Range<u64>,
        options: ExportOptions,
    ) -> Result<Self, String> {
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Mutex::new(("Preparing MP4 export…".into(), None)));
        let worker_cancel = cancel.clone();
        let worker_progress = progress.clone();
        let worker = thread::Builder::new()
            .name("oq-editor-export".into())
            .spawn(move || {
                #[cfg(all(any(target_os = "macos", windows), debug_assertions, feature = "hosted-e2e"))]
                let runner = super::hosted_video::export::run;
                #[cfg(all(any(target_os = "macos", windows), not(all(debug_assertions, feature = "hosted-e2e"))))]
                let runner = if path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("mov"))
                {
                    super::sequence_export::master::run
                } else {
                    super::sequence_export::run
                };
                #[cfg(any(target_os = "ios", target_os = "android"))]
                let runner = super::mobile_sequence_export::run;
                let result = runner(
                    render,
                    project,
                    revision,
                    &path,
                    frames,
                    options,
                    &worker_cancel,
                    &worker_progress,
                );
                let (text, phase) = match result {
                    Ok(true) => (
                        format!("Export complete · {}", path.display()),
                        Phase::Complete,
                    ),
                    Ok(false) => ("Export cancelled".into(), Phase::Cancelled),
                    Err(error) => (format!("Export failed · {error}"), Phase::Failed),
                };
                *worker_progress.lock().unwrap() = (text, Some(phase));
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            cancel,
            progress,
            worker: Some(worker),
        })
    }

    pub fn progress(&self) -> (String, Option<Phase>) {
        self.progress.lock().unwrap().clone()
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(worker) = &self.worker {
            worker.thread().unpark();
        }
    }
}

impl Drop for ExportTask {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.cancel.store(true, Ordering::Release);
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}
