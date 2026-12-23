//! CPU sprite atlas: one texture per tile (no packing), mirroring the
//! upstream `DirectXAtlas` wrapper shape (`Mutex<AtlasState<Backend>>`
//! + cloned invalidation flag) with a pure-Rust backend. Bytes stay
//! host-side for the CPU rasterizer (`texture_data`).

use gpui::{
    AtlasBackend, AtlasInvalidationFlag, AtlasKey, AtlasState, AtlasTextureId, AtlasTile,
    DevicePixels, PlatformAtlas, Size, TileId,
};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Default)]
pub struct CpuAtlasBackend {
    textures: HashMap<u32, (gpui::AtlasTextureKind, Size<DevicePixels>, Vec<u8>)>,
    next_id: u32,
}

impl CpuAtlasBackend {
    pub fn texture_data(
        &self,
        texture_id: AtlasTextureId,
    ) -> Option<(gpui::AtlasTextureKind, Size<DevicePixels>, &[u8])> {
        self.textures
            .get(&texture_id.index)
            .map(|(k, s, b)| (*k, *s, b.as_slice()))
    }
}

impl AtlasBackend for CpuAtlasBackend {
    fn insert(
        &mut self,
        kind: gpui::AtlasTextureKind,
        _is_image: bool,
        size: Size<DevicePixels>,
        bytes: &[u8],
    ) -> anyhow::Result<AtlasTile> {
        let index = self.next_id;
        self.next_id += 1;
        self.textures.insert(index, (kind, size, bytes.to_vec()));
        Ok(AtlasTile {
            texture_id: AtlasTextureId { index, kind },
            tile_id: TileId(index),
            padding: 0,
            bounds: gpui::Bounds {
                origin: gpui::point(DevicePixels(0), DevicePixels(0)),
                size,
            },
        })
    }

    fn remove(&mut self, tile: AtlasTile) {
        self.textures.remove(&tile.texture_id.index);
    }

    fn texture_bytes(&self, texture_id: AtlasTextureId) -> usize {
        self.textures
            .get(&texture_id.index)
            .map(|(_, _, b)| b.len())
            .unwrap_or(0)
    }
}

/// Per-window atlas shared between core insertion and our rasterizer.
pub struct CpuAtlas {
    state: Mutex<AtlasState<CpuAtlasBackend>>,
    glyphs_invalidated: AtlasInvalidationFlag,
}

impl Default for CpuAtlas {
    fn default() -> Self {
        let state = AtlasState::new(CpuAtlasBackend::default());
        let glyphs_invalidated = state.glyphs_invalidated_flag();
        Self {
            state: Mutex::new(state),
            glyphs_invalidated,
        }
    }
}

impl CpuAtlas {
    pub fn with_texture_data<R>(
        &self,
        texture_id: AtlasTextureId,
        f: impl FnOnce(gpui::AtlasTextureKind, Size<DevicePixels>, &[u8]) -> R,
    ) -> Option<R> {
        let guard = self.state.lock().unwrap();
        let (k, s, b) = guard.backend.texture_data(texture_id)?;
        Some(f(k, s, b))
    }

    pub fn texture_data(
        &self,
        texture_id: AtlasTextureId,
    ) -> Option<(gpui::AtlasTextureKind, Size<DevicePixels>, Vec<u8>)> {
        self.state
            .lock()
            .unwrap()
            .backend
            .texture_data(texture_id)
            .map(|(k, s, b)| (k, s, b.to_vec()))
    }
}

impl PlatformAtlas for CpuAtlas {
    fn get_or_insert_with<'a>(
        &self,
        key: AtlasKey,
        build: &mut dyn FnMut() -> anyhow::Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> anyhow::Result<Option<AtlasTile>> {
        self.state.lock().unwrap().get_or_insert_with(key, build)
    }

    fn remove(&self, key: &AtlasKey) {
        self.state.lock().unwrap().remove(key);
    }

    fn remove_where(&self, predicate: &mut dyn FnMut(&AtlasKey) -> bool) {
        self.state.lock().unwrap().remove_where(predicate);
    }

    fn texture_bytes(&self, texture_id: AtlasTextureId) -> usize {
        self.state.lock().unwrap().texture_bytes(texture_id)
    }

    fn take_glyphs_invalidated(&self) -> bool {
        self.glyphs_invalidated.take()
    }

    #[cfg(any(test, feature = "test-support", feature = "bench-support"))]
    fn contains(&self, key: &AtlasKey) -> bool {
        self.state.lock().unwrap().contains(key)
    }
}
