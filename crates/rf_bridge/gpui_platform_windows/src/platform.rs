//! `gpui::Platform` for Rust-OS: single 1920×1080 display, surfaces
//! via SSDT 65–72, in-memory clipboard, honest no-op stubs for
//! desktop integrations that do not exist on Rust-OS (menus, dialogs,
//! notifications, credentials, IME-adjacent services).
//! Signatures match rf-gpui 554c317 `crates/gpui/src/platform.rs`;
//! only required (no-default) trait methods are implemented.

use futures::channel::oneshot::Receiver;
use gpui::{
    ActivityGuard, AnyWindowHandle, ClipboardItem, CursorStyle,
    ForegroundExecutor, OperatingSystem, PathPromptOptions, Platform, PlatformDisplay,
    PlatformKeyboardLayout, PlatformTextSystem, PlatformTarget, PlatformInfo, WindowAppearance,
    WindowParams,
};
use std::cell::RefCell;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use crate::dispatcher::NtosDispatcher;
use crate::display::NtosDisplay;
use crate::text_system::NtosTextSystem;
use crate::window::{NtosWindowState, SharedWindow, WindowBox};

pub struct WindowsPlatform {
    dispatcher: std::sync::Arc<NtosDispatcher>,
    foreground_executor: ForegroundExecutor,
    text_system: std::sync::Arc<dyn PlatformTextSystem>,
    display: Rc<NtosDisplay>,
    windows: RefCell<Vec<SharedWindow>>,
    quit_requested: AtomicBool,
    quit_callback: RefCell<Option<Box<dyn FnMut() -> bool>>>,
    reopen_callback: RefCell<Option<Box<dyn FnMut()>>>,
    urls_callback: RefCell<Option<Box<dyn FnMut(Vec<String>)>>>,
    appearance: RefCell<WindowAppearance>,
    clipboard: Mutex<Option<String>>,
    headless: bool,
}

impl WindowsPlatform {
    pub fn new(headless: bool) -> anyhow::Result<Self> {
        let dispatcher = NtosDispatcher::new();
        let foreground_executor = ForegroundExecutor::new(dispatcher.clone());
        Ok(Self {
            dispatcher,
            foreground_executor,
            text_system: NtosTextSystem::new(),
            display: Rc::new(NtosDisplay),
            windows: RefCell::default(),
            quit_requested: AtomicBool::new(false),
            quit_callback: RefCell::default(),
            reopen_callback: RefCell::default(),
            urls_callback: RefCell::default(),
            appearance: RefCell::new(WindowAppearance::Dark),
            clipboard: Mutex::new(None),
            headless,
        })
    }

    fn run_loop(&self) {
        loop {
            if self.quit_requested.load(Ordering::Relaxed) && self.windows.borrow().is_empty() {
                break;
            }
            self.dispatcher.run_ready_main_tasks();
            let windows = self.windows.borrow().clone();
            let mut any_input = false;
            for w in &windows {
                if w.pump_input() {
                    any_input = true;
                }
            }
            self.windows.borrow_mut().retain(|w| !*w.closed.borrow());
            for w in &windows {
                w.request_frame_if_dirty();
            }
            if self.quit_requested.load(Ordering::Relaxed) && self.windows.borrow().is_empty() {
                break;
            }
            if !any_input {
                // Parked kernel sleep: near-zero idle CPU.
                std::thread::sleep(Duration::from_millis(4));
            }
        }
        if let Some(mut cb) = self.quit_callback.borrow_mut().take() {
            let _ = cb();
        }
    }
}

struct NtosKeyboardLayout;

impl PlatformKeyboardLayout for NtosKeyboardLayout {
    fn id(&self) -> &str {
        "en-us"
    }
    fn name(&self) -> &str {
        "English (United States)"
    }
}

impl Platform for WindowsPlatform {
    fn platform_info(&self) -> PlatformInfo {
        PlatformInfo {
            os: OperatingSystem::Windows,
            target: PlatformTarget::Native,
        }
    }

    fn foreground_executor(&self) -> ForegroundExecutor {
        self.foreground_executor.clone()
    }

    fn text_system(&self) -> std::sync::Arc<dyn PlatformTextSystem> {
        self.text_system.clone()
    }

    fn run(&self, on_finish_launching: Box<dyn FnOnce()>) {
        on_finish_launching();
        self.run_loop();
    }

    fn quit(&self) {
        self.quit_requested.store(true, Ordering::Relaxed);
    }

    fn restart(&self, _binary_path: Option<PathBuf>, _arguments: Vec<OsString>) {
        // No process restart service on Rust-OS; honest no-op.
    }

    fn activate(&self, _ignoring_other_apps: bool) {}

    fn prevent_app_nap(&self, _reason: &str) -> ActivityGuard {
        ActivityGuard::noop()
    }

    fn perform_dock_menu_action(&self, _index: usize) {}

    fn update_jump_list(
        &self,
        _items: Vec<gpui::MenuItem>,
        _recent_paths: Vec<smallvec::SmallVec<[PathBuf; 2]>>,
    ) -> gpui::Task<Vec<smallvec::SmallVec<[PathBuf; 2]>>> {
        gpui::Task::ready(Vec::new())
    }

    fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>> {
        vec![self.display.clone()]
    }

    fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        Some(self.display.clone())
    }

    fn on_displays_changed(&self, _callback: Box<dyn FnMut()>) {}

    fn active_window(&self) -> Option<AnyWindowHandle> {
        None
    }

    fn open_window(
        &self,
        _handle: AnyWindowHandle,
        options: WindowParams,
    ) -> anyhow::Result<Box<dyn gpui::PlatformWindow>> {
        let state = NtosWindowState::new(&options, self.headless)?;
        self.windows.borrow_mut().push(state.clone());
        Ok(Box::new(WindowBox { state }))
    }

    fn window_appearance(&self) -> WindowAppearance {
        *self.appearance.borrow()
    }

    fn open_url(&self, _url: &str) {
        // No browser on Rust-OS; honest no-op (no fake success).
    }

    fn on_open_urls(&self, callback: Box<dyn FnMut(Vec<String>)>) {
        *self.urls_callback.borrow_mut() = Some(callback);
    }

    fn register_url_scheme(&self, _url: &str) -> gpui::Task<gpui::Result<()>> {
        gpui::Task::ready(Ok(()))
    }

    fn prompt_for_paths(
        &self,
        _options: PathPromptOptions,
    ) -> Receiver<gpui::Result<Option<Vec<PathBuf>>>> {
        let (tx, rx) = futures::channel::oneshot::channel();
        let _ = tx.send(Ok(None));
        rx
    }

    fn prompt_for_new_path(
        &self,
        _directory: &Path,
        _suggested_name: Option<&str>,
    ) -> Receiver<gpui::Result<Option<PathBuf>>> {
        let (tx, rx) = futures::channel::oneshot::channel();
        let _ = tx.send(Ok(None));
        rx
    }

    fn reveal_path(&self, _path: &Path) {
        // No file-manager integration on Rust-OS.
    }

    fn open_with_system(&self, _path: &Path) {
        // No shell association service on Rust-OS.
    }

    fn on_quit(&self, callback: Box<dyn FnMut() -> bool>) {
        *self.quit_callback.borrow_mut() = Some(callback);
    }

    fn on_reopen(&self, callback: Box<dyn FnMut()>) {
        *self.reopen_callback.borrow_mut() = Some(callback);
    }

    fn prevent_idle_sleep(&self, _reason: &str) -> gpui::Task<gpui::Result<ActivityGuard>> {
        gpui::Task::ready(Ok(ActivityGuard::noop()))
    }

    fn app_path(&self) -> gpui::Result<PathBuf> {
        std::env::current_exe().map_err(|e| anyhow::anyhow!(e.to_string()))
    }

    fn path_for_auxiliary_executable(&self, _name: &str) -> gpui::Result<PathBuf> {
        Err(anyhow::anyhow!("no auxiliary executables on Rust-OS"))
    }

    fn set_cursor_style(&self, _style: CursorStyle) {
        // The visible cursor is drawn by the kernel compositor; apps
        // cannot change its shape yet (honest no-op).
    }

    fn hide_cursor_until_mouse_moves(&self) {}

    fn is_cursor_visible(&self) -> bool {
        true
    }

    fn should_auto_hide_scrollbars(&self) -> bool {
        false
    }

    fn read_from_clipboard(&self) -> Option<ClipboardItem> {
        self.clipboard
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| ClipboardItem::new_string(s.clone()))
    }

    fn write_to_clipboard(&self, item: ClipboardItem) {
        if let Some(text) = item.text() {
            *self.clipboard.lock().unwrap() = Some(text.to_string());
        }
    }

    fn write_credentials(
        &self,
        _url: &str,
        _username: &str,
        _password: &[u8],
    ) -> gpui::Task<gpui::Result<()>> {
        gpui::Task::ready(Err(anyhow::anyhow!("no credential store on Rust-OS")))
    }

    fn read_credentials(&self, _url: &str) -> gpui::Task<gpui::Result<Option<(String, Vec<u8>)>>> {
        gpui::Task::ready(Ok(None))
    }

    fn delete_credentials(&self, _url: &str) -> gpui::Task<gpui::Result<()>> {
        gpui::Task::ready(Ok(()))
    }

    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
        Box::new(NtosKeyboardLayout)
    }

    fn on_keyboard_layout_change(&self, _callback: Box<dyn FnMut()>) {}
}
