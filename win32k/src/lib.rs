//! Window-manager kernel (M11): framebuffer primitives with strict
//! bounds checking, a text console, window lifecycle, thread message
//! queues, and clipped GDI drawing helpers.
//!
//! Everything drawing-related goes through validated geometry:
//! pitch/stride/size are checked once at `FramebufferInfo`
//! construction, and every pixel/blit operation clips to the
//! framebuffer (and an optional clip rect) before touching memory.
//! Out-of-bounds writes are structurally impossible through these
//! APIs (host-tested with guard-poisoned buffers).

#![no_std]

#[cfg(test)]
extern crate std;

pub mod calculator;
pub mod d3d8_sw;
pub mod d3d9_sw;
pub mod devmgr;
pub mod eventviewer;
pub mod explorer;
pub mod fb;
pub mod gdi;
pub mod icons;
pub mod monitor;
pub mod notepad;
pub mod queue;
pub mod rf_explorer;
pub mod rf_gfx;
pub mod rf_icons;
pub mod rf_shell;
pub mod rf_theme;
pub mod rf_wallpaper;
pub mod settings;
pub mod shell;
pub mod startmenu;
pub mod surface;
pub mod taskmgr;
pub mod terminal;
pub mod theme;
pub mod wallpaper;
pub mod window;

pub use calculator::{CalcError, Calculator, MAX_EXPR};
pub use devmgr::{
    class_name as dm_class_name, detail_rect as dm_detail_rect, draw_device_manager, fmt_bdf,
    list_rect as dm_list_rect, refresh_rect as dm_refresh_rect, row_rect as dm_row_rect,
    toggle_rect as dm_toggle_rect, visible_rows as dm_visible_rows, DeviceMgrState, DmDeviceInfo,
};
pub use eventviewer::{
    category_rect as ev_category_rect, classify as ev_classify, detail_rect as ev_detail_rect,
    draw_event_viewer, fmt_elapsed, list_rect as ev_list_rect, refresh_rect as ev_refresh_rect,
    row_rect as ev_row_rect, scroll_down_rect, scroll_up_rect, sidebar_rect as ev_sidebar_rect,
    visible_rows as ev_visible_rows, EvCategory, EvEntry, EvRawEntry, EventViewerState,
    ROW_H as EV_ROW_H,
};
pub use explorer::{
    details_rect, header_rect, list_rect, path_bar_rect, row_rect, sidebar_item_rect, sidebar_rect,
    status_bar_rect, toolbar_button_rect, toolbar_rect, visible_rows, wrap_text_into,
    ExplorerAction, ExplorerEntry, ExplorerState, HEADER_H, LIST_W, MAX_ENTRIES, PATH_CAP, ROW_H,
    SIDEBAR_ITEMS, SIDEBAR_W, STATUS_H, TOOLBAR_BUTTONS,
};
pub use fb::{
    blit_rect, copy_damage_to_framebuffer, draw_cursor, draw_text, draw_window_frame,
    draw_window_frame_clipped, fill_rect, fill_rect_gop, Console, DamageSet, FramebufferInfo,
    GopSink, PixelSink, WindowFrame, CURSOR_H, CURSOR_W, TITLE_BUTTON_EDGE, TITLE_BUTTON_GAP,
    TITLE_BUTTON_H, TITLE_BUTTON_W, TITLE_BUTTON_Y, WINDOW_CORNER_RADIUS, WINDOW_TITLE_H,
};
pub use gdi::{
    draw_text_clipped, drop_shadow_aa, fill_glass_panel, fill_glass_rounded_aa, fill_rect_clipped,
    fill_rect_damage, fill_rounded_rect_aa, fill_rounded_rect_clipped, rectangle, text_out,
    ClipRect,
};
pub use monitor::{memory_bar_width, rate_per_sec, sparkline_bars, Series};
pub use notepad::NotepadState;
pub use queue::{translate_message, MessageQueue, Msg, WndProc};
pub use settings::{Settings, ACCENT_COLORS, WALLPAPER_NAMES};
pub use shell::{
    clamp_cursor, clamp_window_pos, cursor_damage, cursor_rect, LineEditor, LineEvent,
    PointerDelta, Shell,
};
pub use taskmgr::{
    context_menu_item_rect, context_menu_rect, cpu_percent, devices_button_rect, draw_task_manager,
    draw_task_manager_context_menu, end_task_rect, events_button_rect, frames_mb,
    header_rect as tm_header_rect, list_rect as tm_list_rect, mem_percent, perf_graph_rect,
    row_rect as tm_row_rect, tab_rect as tm_tab_rect, thread_name, EndAction, RowKind,
    TaskMgrState, TmState, TmTab, TmThreadInfo, TmWindowInfo, HEADER_H as TM_HEADER_H,
    ROW_H as TM_ROW_H,
};
pub use wallpaper::{
    bloom_color, decode_bmp_scaled, parse_bmp_header, render_bloom, BmpInfo, WallpaperTheme,
    WALLPAPER_H, WALLPAPER_THEMES, WALLPAPER_W,
};
pub use window::{
    close_button_rect, composite, composite_damage, maximize_button_rect, minimize_button_rect,
    Hwnd, Window, WindowColors, WindowManager,
};

/// Subsystem name (scaffold marker kept from Phase 0 planning).
pub const NAME: &str = "win32k";
