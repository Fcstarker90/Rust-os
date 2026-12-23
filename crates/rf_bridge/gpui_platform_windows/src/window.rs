//! `PlatformWindow` over a kernel shared-memory surface (SSDT 65–72).
//! Input arrives from `NtGdiPollInputEvent` (window-local coords,
//! kernel hit-tested against the z-ordered surface stack) and is
//! translated to gpui `PlatformInput` events.

use futures::channel::oneshot::Receiver;
use gpui::{
    Bounds, Capslock, DispatchEventResult, KeyDownEvent,
    KeyUpEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, PlatformInput, PlatformInputHandler, PlatformWindow, Point, PromptButton, PromptLevel,
    RequestFrameOptions, ScrollDelta, ScrollEvent, ScrollSource, Size, TouchPhase, WindowAppearance,
    WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowParams, WindowVisibility,
};
use raw_window_handle::{
    DisplayHandle as RawDisplayHandle, HasDisplayHandle, HasWindowHandle, Win32WindowHandle,
};
use std::cell::RefCell;
use std::num::NonZeroIsize;
use std::rc::Rc;
use std::sync::atomic::AtomicBool;

use gpui_ntos::ntos_sys::{self, NtosInputEvent, NtosSurfaceInfo};

use crate::atlas::CpuAtlas;
use crate::display::NtosDisplay;
use crate::scene_render;

pub static SMOOTH_SCROLL: AtomicBool = AtomicBool::new(true);
pub static KEEP_ACTIVE_LOOK: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
pub struct Callbacks {
    pub request_frame: Option<Box<dyn FnMut(RequestFrameOptions)>>,
    pub input: Option<Box<dyn FnMut(PlatformInput) -> DispatchEventResult>>,
    pub active_status: Option<Box<dyn FnMut(bool)>>,
    pub visibility: Option<Box<dyn FnMut(WindowVisibility)>>,
    pub hover: Option<Box<dyn FnMut(bool)>>,
    pub resize: Option<Box<dyn FnMut(Size<Pixels>, f32)>>,
    pub moved: Option<Box<dyn FnMut()>>,
    pub display_changed: Option<Box<dyn FnMut()>>,
    pub should_close: Option<Box<dyn FnMut() -> bool>>,
    pub close: Option<Box<dyn FnOnce()>>,
    pub hit_test_control: Option<Box<dyn FnMut() -> Option<WindowControlArea>>>,
    pub hit_test_native_view: Option<Box<dyn FnMut(Point<Pixels>) -> Option<gpui::NativeViewId>>>,
    pub appearance: Option<Box<dyn FnMut()>>,
}

pub struct NtosWindowState {
    pub info: NtosSurfaceInfo,
    pub pixels: usize, // len = w*h
    pub bounds: RefCell<Bounds<Pixels>>,
    pub title: RefCell<String>,
    pub callbacks: RefCell<Callbacks>,
    pub input_handler: RefCell<Option<PlatformInputHandler>>,
    pub atlas: std::rc::Rc<CpuAtlas>,
    pub display: Rc<NtosDisplay>,
    pub mouse_pos: RefCell<Point<Pixels>>,
    pub modifiers: RefCell<Modifiers>,
    pub pressed_button: RefCell<Option<MouseButton>>,
    pub dirty: RefCell<bool>,
    pub last_frame: RefCell<std::time::Instant>,
    pub closed: RefCell<bool>,
    pub active: RefCell<bool>,
    pub background: RefCell<WindowBackgroundAppearance>,
    pub headless: bool,
}

pub type SharedWindow = Rc<NtosWindowState>;

impl NtosWindowState {
    pub fn new(params: &WindowParams, headless: bool) -> anyhow::Result<SharedWindow> {
        let (mut w, mut h, mut x, mut y) = (800u32, 600u32, 120i32, 90i32);
        if let WindowBounds::Windowed(b) = params.window_bounds {
            w = b.size.width.as_f32().max(64.0) as u32;
            h = b.size.height.as_f32().max(64.0) as u32;
            x = b.origin.x.to_i32();
            y = b.origin.y.to_i32();
        }
        let info = ntos_sys::create_surface(w, h, x, y, 0).map_err(|code| anyhow::anyhow!("create_surface failed: {code:#x}"))?;
        let title = params
            .titlebar
            .as_ref()
            .and_then(|t| t.title.as_ref().map(|s| s.to_string()))
            .unwrap_or_default();
        Ok(Rc::new(Self {
            info,
            pixels: (w * h) as usize,
            bounds: RefCell::new(Bounds {
                origin: gpui::point(gpui::px(x as f32), gpui::px(y as f32)),
                size: gpui::size(gpui::px(w as f32), gpui::px(h as f32)),
            }),
            title: RefCell::new(title),
            callbacks: RefCell::default(),
            input_handler: RefCell::default(),
            atlas: std::rc::Rc::new(CpuAtlas::default()),
            display: Rc::new(NtosDisplay),
            mouse_pos: RefCell::new(gpui::point(gpui::px(0.0), gpui::px(0.0))),
            modifiers: RefCell::default(),
            pressed_button: RefCell::new(None),
            dirty: RefCell::new(true),
            last_frame: RefCell::new(
                std::time::Instant::now()
                    .checked_sub(std::time::Duration::from_secs(1))
                    .unwrap_or_else(std::time::Instant::now),
            ),
            closed: RefCell::new(false),
            active: RefCell::new(true),
            background: RefCell::new(WindowBackgroundAppearance::Opaque),
            headless,
        }))
    }

    pub fn destroy(&self) {
        if !*self.closed.borrow() {
            *self.closed.borrow_mut() = true;
            let _ = ntos_sys::destroy_surface(self.info.handle);
        }
    }

    /// Poll and dispatch pending input; returns true if any event was dispatched.
    pub fn pump_input(&self) -> bool {
        if *self.closed.borrow() {
            return false;
        }
        let mut any = false;
        for _ in 0..64 {
            match ntos_sys::poll_input_event(self.info.handle, 0) {
                Ok(Some(ev)) => {
                    any = true;
                    *self.dirty.borrow_mut() = true;
                    self.dispatch(ev);
                    if *self.closed.borrow() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(_) => break,
            }
        }
        any
    }

    fn dispatch(&self, ev: NtosInputEvent) {
        use gpui_ntos::ntos_sys::input_kind as k;
        let pos = gpui::point(gpui::px(ev.x as f32), gpui::px(ev.y as f32));
        *self.mouse_pos.borrow_mut() = pos;
        *self.modifiers.borrow_mut() = modifiers_from(ev.modifiers);
        let mods = *self.modifiers.borrow();
        match ev.kind {
            k::MOUSE_MOVE => {
                let pressed = match ev.code {
                    1 => Some(MouseButton::Left),
                    2 => Some(MouseButton::Right),
                    3 => Some(MouseButton::Middle),
                    _ => None,
                };
                *self.pressed_button.borrow_mut() = pressed;
                self.dispatch_input(PlatformInput::MouseMove(MouseMoveEvent {
                    position: pos,
                    pressed_button: pressed,
                    modifiers: mods,
                }));
            }
            k::MOUSE_DOWN | k::MOUSE_UP => {
                let button = match ev.code {
                    2 => MouseButton::Right,
                    3 => MouseButton::Middle,
                    4 => MouseButton::Navigate(gpui::NavigationDirection::Back),
                    5 => MouseButton::Navigate(gpui::NavigationDirection::Forward),
                    _ => MouseButton::Left,
                };
                if ev.kind == k::MOUSE_DOWN {
                    *self.pressed_button.borrow_mut() = Some(button);
                    self.dispatch_input(PlatformInput::MouseDown(MouseDownEvent {
                        button,
                        position: pos,
                        modifiers: mods,
                        click_count: 1,
                        first_mouse: false,
                    }));
                } else {
                    *self.pressed_button.borrow_mut() = None;
                    self.dispatch_input(PlatformInput::MouseUp(MouseUpEvent {
                        button,
                        position: pos,
                        modifiers: mods,
                        click_count: 1,
                    }));
                }
            }
            k::MOUSE_WHEEL => {
                let dy = ev.wheel_delta as f32 / 120.0;
                self.dispatch_input(PlatformInput::Scroll(ScrollEvent {
                    position: pos,
                    delta: ScrollDelta::Lines(gpui::point(0.0, dy)),
                    modifiers: mods,
                    touch_phase: TouchPhase::Moved,
                    source: ScrollSource::Pointer,
                }));
            }
            k::KEY_DOWN | k::KEY_UP => {
                let keystroke = keystroke_from(ev);
                if ev.kind == k::KEY_DOWN {
                    self.dispatch_input(PlatformInput::KeyDown(KeyDownEvent {
                        keystroke,
                        is_held: false,
                        prefer_character_input: false,
                    }));
                } else {
                    self.dispatch_input(PlatformInput::KeyUp(KeyUpEvent { keystroke }));
                }
            }
            k::FOCUS => {
                *self.active.borrow_mut() = true;
                if let Some(cb) = self.callbacks.borrow_mut().active_status.as_mut() {
                    cb(true);
                }
            }
            k::BLUR => {
                *self.active.borrow_mut() = false;
                if let Some(cb) = self.callbacks.borrow_mut().active_status.as_mut() {
                    cb(false);
                }
            }
            k::CLOSE => {
                let should = self
                    .callbacks
                    .borrow_mut()
                    .should_close
                    .as_mut()
                    .map(|cb| cb())
                    .unwrap_or(true);
                if should {
                    if let Some(cb) = self.callbacks.borrow_mut().close.take() {
                        cb();
                    }
                    self.destroy();
                }
            }
            _ => {}
        }
    }

    fn dispatch_input(&self, input: PlatformInput) {
        if let Some(cb) = self.callbacks.borrow_mut().input.as_mut() {
            let _ = cb(input);
        }
    }

    pub fn request_frame_if_dirty(&self) {
        if *self.closed.borrow() {
            return;
        }
        let force = *self.dirty.borrow();
        let due = self.last_frame.borrow().elapsed() >= std::time::Duration::from_millis(250);
        if !force && !due {
            return;
        }
        let mut cb_opt = self.callbacks.borrow_mut().request_frame.take();
        if let Some(f) = cb_opt.as_mut() {
            *self.dirty.borrow_mut() = false;
            *self.last_frame.borrow_mut() = std::time::Instant::now();
            f(RequestFrameOptions {
                force_render: force,
                require_presentation: false,
                signal_at: None,
                signal_source: gpui::FrameRequestSource::NativeCallback,
                bypass_inactive_throttling: false,
            });
        }
        let mut cbs = self.callbacks.borrow_mut();
        if cbs.request_frame.is_none() {
            cbs.request_frame = cb_opt;
        }
    }
}

fn modifiers_from(bits: u32) -> Modifiers {
    Modifiers {
        shift: bits & 1 != 0,
        control: bits & 2 != 0,
        alt: bits & 4 != 0,
        platform: bits & 8 != 0,
        function: false,
    }
}

fn keystroke_from(ev: NtosInputEvent) -> Keystroke {
    let key: String = if ev.char_u32 != 0 {
        char::from_u32(ev.char_u32)
            .map(|c| c.to_string())
            .unwrap_or_default()
    } else {
        vk_name(ev.code).to_string()
    };
    Keystroke {
        key: key.into(),
        modifiers: modifiers_from(ev.modifiers),
        key_char: None,
    }
}

fn vk_name(vk: u32) -> &'static str {
    match vk {
        0x1B => "escape",
        0x0D => "enter",
        0x08 => "backspace",
        0x09 => "tab",
        0x20 => "space",
        0x25 => "left",
        0x26 => "up",
        0x27 => "right",
        0x28 => "down",
        0x24 => "home",
        0x23 => "end",
        0x21 => "pageup",
        0x22 => "pagedown",
        0x2E => "delete",
        0x2C => "comma",
        0x2D => "minus",
        0x2F => "slash",
        0x70..=0x7B => "f1",
        _ => "unknown",
    }
}

/// `Box<dyn PlatformWindow>` handle delegating to the shared state.
pub struct WindowBox {
    pub state: SharedWindow,
}

impl WindowBox {
    fn present(&self, scene: &gpui::Scene) {
        if self.state.headless {
            return;
        }
        let (w, h) = {
            let b = self.state.bounds.borrow();
            (b.size.width.as_f32() as u32, b.size.height.as_f32() as u32)
        };
        let pixels = unsafe {
            std::slice::from_raw_parts_mut(
                self.state.info.user_va as *mut u32,
                self.state.pixels,
            )
        };
        let t0 = std::time::Instant::now();
        pixels.fill(0xFF0C0C0D);
        scene_render::render_scene(scene, &self.state.atlas, pixels, w, h);
        let render_ms = t0.elapsed().as_millis();
        let t1 = std::time::Instant::now();
        let _ = ntos_sys::present_surface(self.state.info.handle, 0, 0, w, h);
        let present_ms = t1.elapsed().as_millis();
        static FRAME_N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let fn_i = FRAME_N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if fn_i < 5 || fn_i % 20 == 0 || render_ms >= 100 {
            println!(
                "RF-FRAME #{fn_i}: render_ms={render_ms} present_ms={present_ms} quads={} mono={}",
                scene.quads.len(),
                scene.monochrome_sprites.len()
            );
        }
    }
}

impl Drop for WindowBox {
    fn drop(&mut self) {
        self.state.destroy();
    }
}

impl HasWindowHandle for WindowBox {
    fn window_handle(&self) -> std::result::Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        let raw = Win32WindowHandle::new(
            NonZeroIsize::new(self.state.info.handle as isize).ok_or(raw_window_handle::HandleError::NotSupported)?,
        )
        .into();
        Ok(unsafe { raw_window_handle::WindowHandle::borrow_raw(raw) })
    }
}

impl HasDisplayHandle for WindowBox {
    fn display_handle(&self) -> std::result::Result<RawDisplayHandle<'_>, raw_window_handle::HandleError> {
        Ok(RawDisplayHandle::windows())
    }
}

impl PlatformWindow for WindowBox {
    fn bounds(&self) -> Bounds<Pixels> {
        *self.state.bounds.borrow()
    }

    fn is_maximized(&self) -> bool {
        false
    }

    fn window_bounds(&self) -> WindowBounds {
        WindowBounds::Windowed(*self.state.bounds.borrow())
    }

    fn content_size(&self) -> Size<Pixels> {
        self.state.bounds.borrow().size
    }

    fn resize(&mut self, size: Size<Pixels>) {
        let (ox, oy) = {
            let mut b = self.state.bounds.borrow_mut();
            b.size = size;
            (b.origin.x.to_i32(), b.origin.y.to_i32())
        };
        let _ = ntos_sys::move_resize_surface(
            self.state.info.handle,
            ox,
            oy,
            size.width.as_f32() as u32,
            size.height.as_f32() as u32,
        );
        *self.state.dirty.borrow_mut() = true;
        if let Some(cb) = self.state.callbacks.borrow_mut().resize.as_mut() {
            cb(size, 1.0);
        }
    }

    fn set_bounds(&mut self, bounds: Bounds<Pixels>, _display_id: Option<gpui::DisplayId>) {
        *self.state.bounds.borrow_mut() = bounds;
        let _ = ntos_sys::move_resize_surface(
            self.state.info.handle,
            bounds.origin.x.to_i32(),
            bounds.origin.y.to_i32(),
            bounds.size.width.as_f32() as u32,
            bounds.size.height.as_f32() as u32,
        );
    }

    fn scale_factor(&self) -> f32 {
        1.0
    }

    fn appearance(&self) -> WindowAppearance {
        WindowAppearance::Dark
    }

    fn display(&self) -> Option<std::rc::Rc<dyn gpui::PlatformDisplay>> {
        Some(self.state.display.clone())
    }

    fn mouse_position(&self) -> Point<Pixels> {
        *self.state.mouse_pos.borrow()
    }

    fn modifiers(&self) -> Modifiers {
        *self.state.modifiers.borrow()
    }

    fn capslock(&self) -> Capslock {
        Capslock { on: false }
    }

    fn set_input_handler(&mut self, handler: PlatformInputHandler) {
        *self.state.input_handler.borrow_mut() = Some(handler);
    }

    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.state.input_handler.borrow_mut().take()
    }

    fn prompt(
        &self,
        _level: PromptLevel,
        _msg: &str,
        _detail: Option<&str>,
        _answers: &[PromptButton],
    ) -> Option<Receiver<usize>> {
        // No system dialogs on Rust-OS (honest no-answer).
        None
    }

    fn activate(&self) {
        let _ = ntos_sys::set_window_zorder(self.state.info.handle, 0);
    }

    fn is_active(&self) -> bool {
        *self.state.active.borrow()
    }

    fn visibility(&self) -> WindowVisibility {
        if *self.state.closed.borrow() {
            WindowVisibility::Hidden
        } else {
            WindowVisibility::Visible
        }
    }

    fn is_hovered(&self) -> bool {
        false
    }

    fn background_appearance(&self) -> WindowBackgroundAppearance {
        *self.state.background.borrow()
    }

    fn set_title(&mut self, title: &str) {
        *self.state.title.borrow_mut() = title.to_string();
    }

    fn set_background_appearance(&self, background_appearance: WindowBackgroundAppearance) {
        *self.state.background.borrow_mut() = background_appearance;
    }

    fn minimize(&self) {}
    fn zoom(&self) {}
    fn toggle_fullscreen(&self) {}
    fn is_fullscreen(&self) -> bool {
        false
    }

    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        self.state.callbacks.borrow_mut().request_frame = Some(callback);
    }

    fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        self.state.callbacks.borrow_mut().input = Some(callback);
    }

    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.state.callbacks.borrow_mut().active_status = Some(callback);
    }

    fn on_visibility_change(&self, callback: Box<dyn FnMut(WindowVisibility)>) {
        self.state.callbacks.borrow_mut().visibility = Some(callback);
    }

    fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.state.callbacks.borrow_mut().hover = Some(callback);
    }

    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        self.state.callbacks.borrow_mut().resize = Some(callback);
    }

    fn on_moved(&self, callback: Box<dyn FnMut()>) {
        self.state.callbacks.borrow_mut().moved = Some(callback);
    }

    fn on_display_changed(&self, callback: Box<dyn FnMut()>) {
        self.state.callbacks.borrow_mut().display_changed = Some(callback);
    }

    fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>) {
        self.state.callbacks.borrow_mut().should_close = Some(callback);
    }

    fn on_hit_test_window_control(&self, callback: Box<dyn FnMut() -> Option<WindowControlArea>>) {
        self.state.callbacks.borrow_mut().hit_test_control = Some(callback);
    }

    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        self.state.callbacks.borrow_mut().close = Some(callback);
    }

    fn on_hit_test_native_view(
        &self,
        callback: Box<dyn FnMut(Point<Pixels>) -> Option<gpui::NativeViewId>>,
    ) {
        self.state.callbacks.borrow_mut().hit_test_native_view = Some(callback);
    }

    fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
        self.state.callbacks.borrow_mut().appearance = Some(callback);
    }

    fn draw(&self, scene: &gpui::Scene) -> gpui::DrawOutcome {
        self.present(scene);
        gpui::DrawOutcome::Presented
    }

    fn sprite_atlas(&self) -> std::rc::Rc<dyn gpui::PlatformAtlas> {
        self.state.atlas.clone()
    }

    fn is_subpixel_rendering_supported(&self) -> bool {
        false
    }

    fn get_raw_handle(&self) -> windows::Win32::Foundation::HWND {
        // Synthetic HWND = surface handle (raw-window-handle consumers
        // such as HyperGlass receive a stable, nonzero handle).
        windows::Win32::Foundation::HWND(self.state.info.handle as *mut std::ffi::c_void)
    }

    fn gpu_specs(&self) -> Option<gpui::GpuSpecs> {
        None
    }

    fn update_ime_position(&self, _bounds: Bounds<Pixels>) {
        // No IME on Rust-OS.
    }

}
