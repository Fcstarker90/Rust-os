//! Pre-baked 8x-supersampled anti-aliased RustyFiles icon atlas.
//!
//! Generated offline by `win32k/gen_icons.py` and embedded via `include_bytes!`:
//! - 54 monochrome Lucide thin-stroke 16x16 alpha masks (`rf_mono16.bin`)
//! - 10 full-color 20x20 RGBA file/folder icons (`rf_color20.bin`)
//! - 8 full-color 32x32 RGBA modern squircle app icons (`rf_apps32.bin`)
//!
//! Zero runtime allocation, zero SVG parsing, crisp anti-aliased edges over any glass surface.

pub const MONO_SIZE: usize = 16;
pub const MONO_BYTES: usize = MONO_SIZE * MONO_SIZE;
pub const MONO_COUNT: usize = 56;

pub const FILE_ICON_SIZE: usize = 20;
pub const FILE_ICON_BYTES: usize = FILE_ICON_SIZE * FILE_ICON_SIZE * 4;
pub const FILE_ICON_COUNT: usize = 10;

pub const APP_ICON_SIZE: usize = 32;
pub const APP_ICON_BYTES: usize = APP_ICON_SIZE * APP_ICON_SIZE * 4;
pub const APP_ICON_COUNT: usize = 13;

static MONO_ATLAS: &[u8] = include_bytes!("../assets/rf_mono16.bin");
static FILE_ATLAS: &[u8] = include_bytes!("../assets/rf_color20.bin");
static APP_ATLAS: &[u8] = include_bytes!("../assets/rf_apps32.bin");

#[repr(usize)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonoIcon {
    PanelLeft = 0,
    Plus = 1,
    Close = 2,
    Minimize = 3,
    Maximize = 4,
    ArrowLeft = 5,
    ArrowRight = 6,
    ArrowUp = 7,
    RotateCw = 8,
    ChevronRight = 9,
    ChevronDown = 10,
    ChevronUp = 11,
    Search = 12,
    CmdPalette = 13,
    Sliders = 14,
    Home = 15,
    Folder = 16,
    Image = 17,
    FileText = 18,
    Download = 19,
    Music = 20,
    Video = 21,
    HardDrive = 22,
    Trash = 23,
    Settings = 24,
    PlusCircle = 25,
    Scissors = 26,
    Copy = 27,
    Clipboard = 28,
    Rename = 29,
    Share = 30,
    Wrench = 31,
    MoreHoriz = 32,
    Filter = 33,
    Sort = 34,
    LayoutGrid = 35,
    PanelRight = 36,
    Send = 37,
    Eye = 38,
    ShieldCheck = 39,
    Monitor = 40,
    Wifi = 41,
    Bluetooth = 42,
    Ethernet = 43,
    Volume = 44,
    Sun = 45,
    Play = 46,
    SkipBack = 47,
    SkipFwd = 48,
    Power = 49,
    Lock = 50,
    Moon = 51,
    ListView = 52,
    Hash = 53,
    TagAngled = 54,
    Mic = 55,
}

#[repr(usize)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileIcon {
    Folder = 0,
    Text = 1,
    Image = 2,
    Video = 3,
    Audio = 4,
    Pdf = 5,
    Sheet = 6,
    Code = 7,
    Exec = 8,
    Generic = 9,
}

#[repr(usize)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppIcon {
    Terminal = 0,
    Monitor = 1,
    Explorer = 2,
    Notepad = 3,
    Calculator = 4,
    Settings = 5,
    Search = 6,
    Ferry = 7,
    Start = 8,
    Gta3 = 9,
    TaskManager = 10,
    EventViewer = 11,
    DeviceManager = 12,
}

impl AppIcon {
    pub const fn from_index(idx: usize) -> Self {
        match idx {
            0 => Self::Terminal,
            1 => Self::Monitor,
            2 => Self::Explorer,
            3 => Self::Notepad,
            4 => Self::Calculator,
            5 => Self::Settings,
            6 => Self::Search,
            7 => Self::Ferry,
            8 => Self::Start,
            9 => Self::Gta3,
            10 => Self::TaskManager,
            11 => Self::EventViewer,
            _ => Self::DeviceManager,
        }
    }
}

/// 16x16 8-bit alpha coverage slice for a monochrome thin-stroke icon.
#[inline]
pub fn mono_mask(icon: MonoIcon) -> &'static [u8] {
    let off = (icon as usize) * MONO_BYTES;
    if off + MONO_BYTES <= MONO_ATLAS.len() {
        &MONO_ATLAS[off..off + MONO_BYTES]
    } else {
        &[]
    }
}

/// 20x20 RGBA8888 slice for a colored file/folder icon.
#[inline]
pub fn file_rgba(icon: FileIcon) -> &'static [u8] {
    let off = (icon as usize) * FILE_ICON_BYTES;
    if off + FILE_ICON_BYTES <= FILE_ATLAS.len() {
        &FILE_ATLAS[off..off + FILE_ICON_BYTES]
    } else {
        &[]
    }
}

/// 32x32 RGBA8888 slice for a modern squircle app icon.
#[inline]
pub fn app_rgba(icon: AppIcon) -> &'static [u8] {
    let off = (icon as usize) * APP_ICON_BYTES;
    if off + APP_ICON_BYTES <= APP_ATLAS.len() {
        &APP_ATLAS[off..off + APP_ICON_BYTES]
    } else {
        &[]
    }
}

/// Classify a filename (ASCII case-insensitive) into its RustyFiles colored icon.
pub fn file_icon_for_name(name: &[u8], is_dir: bool) -> FileIcon {
    if is_dir {
        return FileIcon::Folder;
    }
    let Some(dot) = name.iter().rposition(|&b| b == b'.') else {
        return FileIcon::Generic;
    };
    let ext = &name[dot + 1..];
    let eq = |w: &[u8]| {
        ext.len() == w.len()
            && ext
                .iter()
                .zip(w.iter())
                .all(|(&a, &b)| a.eq_ignore_ascii_case(&b))
    };
    if eq(b"TXT") || eq(b"DOC") || eq(b"LOG") {
        FileIcon::Text
    } else if eq(b"BMP") || eq(b"PNG") || eq(b"JPG") || eq(b"PSD") || eq(b"SVG") {
        FileIcon::Image
    } else if eq(b"MP4") || eq(b"MKV") || eq(b"MOV") || eq(b"AVI") {
        FileIcon::Video
    } else if eq(b"MP3") || eq(b"WAV") || eq(b"FLAC") || eq(b"OGG") {
        FileIcon::Audio
    } else if eq(b"PDF") {
        FileIcon::Pdf
    } else if eq(b"XLSX") || eq(b"XLS") || eq(b"CSV") {
        FileIcon::Sheet
    } else if eq(b"RS") || eq(b"MD") || eq(b"TOML") || eq(b"JSON") || eq(b"PY") || eq(b"C") {
        FileIcon::Code
    } else if eq(b"EXE") || eq(b"DLL") || eq(b"BIN") || eq(b"ELF") || eq(b"IMG") {
        FileIcon::Exec
    } else {
        FileIcon::Generic
    }
}

/// Friendly RustyFiles type description for a filename (Pic 2/3 style).
pub fn file_type_label(name: &[u8], is_dir: bool) -> &'static str {
    if is_dir {
        return "File folder";
    }
    let Some(dot) = name.iter().rposition(|&b| b == b'.') else {
        return "File";
    };
    let ext = &name[dot + 1..];
    let eq = |w: &[u8]| {
        ext.len() == w.len()
            && ext
                .iter()
                .zip(w.iter())
                .all(|(&a, &b)| a.eq_ignore_ascii_case(&b))
    };
    if eq(b"TXT") {
        "TXT File"
    } else if eq(b"BMP") {
        "BMP Image"
    } else if eq(b"PNG") {
        "PNG Image"
    } else if eq(b"JPG") {
        "JPG File"
    } else if eq(b"MD") {
        "MD File"
    } else if eq(b"PDF") {
        "PDF Document"
    } else if eq(b"MP4") {
        "MP4 File"
    } else if eq(b"XLSX") {
        "XLSX File"
    } else if eq(b"PSD") {
        "PSD File"
    } else if eq(b"EXE") {
        "Application"
    } else if eq(b"DLL") {
        "System Library"
    } else if eq(b"RS") {
        "Rust Source"
    } else {
        "File"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_atlases_exact_byte_lengths() {
        assert_eq!(MONO_ATLAS.len(), MONO_COUNT * MONO_BYTES);
        assert_eq!(FILE_ATLAS.len(), FILE_ICON_COUNT * FILE_ICON_BYTES);
        assert_eq!(APP_ATLAS.len(), APP_ICON_COUNT * APP_ICON_BYTES);
    }

    #[test]
    fn mono_and_color_icons_non_empty() {
        assert!(mono_mask(MonoIcon::RotateCw).iter().any(|&a| a > 128));
        assert!(mono_mask(MonoIcon::PanelLeft).iter().any(|&a| a > 128));
        assert!(file_rgba(FileIcon::Folder)
            .chunks_exact(4)
            .any(|p| p[3] > 200));
        assert!(app_rgba(AppIcon::Explorer)
            .chunks_exact(4)
            .any(|p| p[3] > 200));
    }

    #[test]
    fn file_classifier_matches_extensions() {
        assert_eq!(file_icon_for_name(b"Projects", true), FileIcon::Folder);
        assert_eq!(file_icon_for_name(b"HELLO.TXT", false), FileIcon::Text);
        assert_eq!(file_icon_for_name(b"BLOOM1.BMP", false), FileIcon::Image);
        assert_eq!(file_icon_for_name(b"roadmap.md", false), FileIcon::Code);
        assert_eq!(file_icon_for_name(b"deck.pdf", false), FileIcon::Pdf);
    }
}
