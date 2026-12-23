//! `PlatformDispatcher` delegating to gpui core's `ThreadedDispatcher`
//! (real `std::thread` background pool + timer queue). Foreground
//! runnables are drained by the platform run loop via
//! `run_ready_main_tasks`, which blocks on kernel-parked waits
//! (`NtDelayExecution`) instead of busy-spinning.

use gpui::{PlatformDispatcher, Priority, RunnableVariant, ThreadedDispatcher};
use std::sync::Arc;
use std::time::Duration;

pub struct NtosDispatcher {
    inner: Arc<ThreadedDispatcher>,
}

impl NtosDispatcher {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::new(ThreadedDispatcher::new()),
        })
    }

    pub fn inner(&self) -> &Arc<ThreadedDispatcher> {
        &self.inner
    }

    /// Run all ready foreground tasks on the calling (main) thread.
    pub fn run_ready_main_tasks(&self) {
        self.inner.run_ready_main_tasks();
    }
}

impl PlatformDispatcher for NtosDispatcher {
    fn is_main_thread(&self) -> bool {
        self.inner.is_main_thread()
    }

    fn dispatch(&self, runnable: RunnableVariant, priority: Priority) {
        self.inner.dispatch(runnable, priority);
    }

    fn dispatch_on_main_thread(&self, runnable: RunnableVariant, priority: Priority) {
        self.inner.dispatch_on_main_thread(runnable, priority);
    }

    fn dispatch_after(&self, duration: Duration, runnable: RunnableVariant) {
        self.inner.dispatch_after(duration, runnable);
    }

    fn spawn_dedicated_thread(
        &self,
        name: String,
        priority: gpui::ThreadPriority,
        f: Box<dyn FnOnce() + Send + 'static>,
    ) -> anyhow::Result<()> {
        let _ = priority;
        std::thread::Builder::new().name(name).spawn(f)?;
        Ok(())
    }
}
