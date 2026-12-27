// vesper patch, a new file for tests only: the real atlas on a real GPU (or Mesa's software one) with no window.
use super::BladeAtlas;
use crate::{AtlasKey, DevicePixels, PlatformAtlas as _, RenderImage, RenderImageParams, Size};
use anyhow::{Context as _, Result};
use blade_graphics as gpu;
use std::{borrow::Cow, sync::Arc};

/// The sprite atlas a window draws from, driven by hand: [`Self::present`] does what the renderer does to it in a
/// frame. `image` must have one frame.
pub struct HeadlessAtlas {
    gpu: Arc<gpu::Context>,
    atlas: BladeAtlas,
    encoder: gpu::CommandEncoder,
    last: Option<gpu::SyncPoint>,
}

fn key(image: &RenderImage) -> AtlasKey {
    RenderImageParams {
        image_id: image.id,
        frame_index: 0,
    }
    .into()
}

impl HeadlessAtlas {
    /// Fails when there is no Vulkan driver.
    pub fn new() -> Result<Self> {
        let desc = gpu::ContextDesc {
            presentation: false,
            ..Default::default()
        };
        // SAFETY: as `BladeContext::new`; the one context of this atlas.
        let gpu = unsafe { gpu::Context::init(desc) }
            .map_err(|e| anyhow::anyhow!("{e:?}"))
            .context("no Vulkan driver (Mesa's software one will do)")?;
        let gpu = Arc::new(gpu);
        let encoder = gpu.create_command_encoder(gpu::CommandEncoderDesc {
            name: "headless atlas",
            buffer_count: 2,
        });
        Ok(Self {
            atlas: BladeAtlas::new(&gpu),
            gpu,
            encoder,
            last: None,
        })
    }

    /// As `Window::paint_image`. Returns the index of the texture that holds the picture.
    pub fn insert(&self, image: &RenderImage) -> Result<u32> {
        let bytes = image.as_bytes(0).context("a frame")?;
        let tile = self
            .atlas
            .get_or_insert_with(&key(image), &mut || {
                Ok(Some((image.size(0), Cow::Borrowed(bytes))))
            })?
            .context("a tile")?;
        Ok(tile.texture_id.index)
    }

    /// As `Window::replace_image`.
    pub fn replace(&self, old: &RenderImage, new: &RenderImage) -> bool {
        let bytes = new.as_bytes(0).expect("a frame");
        old.size(0) == new.size(0) && self.atlas.replace(&key(old), key(new), bytes)
    }

    /// As `Window::drop_image`.
    pub fn remove(&self, image: &RenderImage) {
        self.atlas.remove(&key(image));
    }

    /// How many copies into textures wait for the next frame.
    pub fn waiting(&self) -> usize {
        self.atlas.waiting()
    }

    /// The atlas's part of a frame, as `BladeRenderer::draw`.
    pub fn present(&mut self) {
        self.encoder.start();
        self.atlas.before_frame(&mut self.encoder);
        self.submit();
    }

    /// The pixels the GPU has for `image`, which must be in the atlas and presented.
    pub fn pixels(&mut self, image: &RenderImage) -> Result<Vec<u8>> {
        let tile = self
            .atlas
            .get_or_insert_with(&key(image), &mut || Ok(None))?
            .context("not in the atlas")?;
        let Size { width, height } = tile.bounds.size;
        let row = width.to_bytes(4);
        let len = (row * u32::from(height)) as usize;
        let buffer = self.gpu.create_buffer(gpu::BufferDesc {
            name: "pixels",
            size: len as u64,
            memory: gpu::Memory::Shared,
        });
        self.encoder.start();
        {
            use gpu::traits::TransferEncoder as _;
            let origin = |v: DevicePixels| -> u32 { v.into() };
            self.encoder.transfer("pixels").copy_texture_to_buffer(
                gpu::TexturePiece {
                    texture: self.atlas.raw_texture(tile.texture_id),
                    mip_level: 0,
                    array_layer: 0,
                    origin: [origin(tile.bounds.origin.x), origin(tile.bounds.origin.y), 0],
                },
                buffer.into(),
                row,
                gpu::Extent {
                    width: width.into(),
                    height: height.into(),
                    depth: 1,
                },
            );
        }
        self.submit();
        self.wait();
        // SAFETY: the buffer is `len` bytes, mapped, and the GPU is done writing it.
        let pixels = unsafe { std::slice::from_raw_parts(buffer.data(), len) }.to_vec();
        self.gpu.destroy_buffer(buffer);
        Ok(pixels)
    }

    fn submit(&mut self) {
        let sync_point = self.gpu.submit(&mut self.encoder);
        self.atlas.after_frame(&sync_point);
        // Like the renderer, at most one frame behind the GPU.
        self.wait();
        self.last = Some(sync_point);
    }

    fn wait(&mut self) {
        if let Some(last) = self.last.take() {
            assert!(self.gpu.wait_for(&last, 10_000), "the GPU hung");
        }
    }
}

impl Drop for HeadlessAtlas {
    fn drop(&mut self) {
        if let Some(last) = self.last.take() {
            self.gpu.wait_for(&last, 10_000);
        }
        self.atlas.destroy();
        self.gpu.destroy_command_encoder(&mut self.encoder);
    }
}
