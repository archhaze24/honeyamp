// Modified for honeyamp. Keep the last frame in a private Metal texture.
use block2::RcBlock;
use gpui::Scene;
use honeyamp_damage::{Rect, Repaint};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_metal::{
    MTLBlitCommandEncoder, MTLCommandBuffer, MTLCommandBufferStatus, MTLCommandEncoder, MTLDevice,
    MTLOrigin, MTLPixelFormat, MTLSize, MTLStorageMode, MTLTexture, MTLTextureDescriptor,
    MTLTextureUsage,
};
use std::ptr::NonNull;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

type Texture = Retained<ProtocolObject<dyn MTLTexture>>;

/// Register only during a trace, on the command buffer that will actually present.
pub(crate) fn time_command(
    buffer: &ProtocolObject<dyn MTLCommandBuffer>,
    sample: honeyamp_damage::measure::GpuTime,
) {
    let block = RcBlock::new(
        move |command: NonNull<ProtocolObject<dyn MTLCommandBuffer>>| {
            // SAFETY: Metal gives the handler a live buffer whose timings are now available.
            let command = unsafe { command.as_ref() };
            if command.status() == MTLCommandBufferStatus::Completed {
                sample.complete(command.GPUStartTime(), command.GPUEndTime());
            }
        },
    );
    // SAFETY: The copied block owns its result slot. No UI state crosses threads.
    unsafe { buffer.addCompletedHandler(RcBlock::as_ptr(&block)) };
}

#[derive(Default)]
pub(crate) struct History {
    frames: honeyamp_damage::History<Texture>,
    backdrop: honeyamp_damage::BackdropCache<Texture>,
    #[cfg(test)]
    pub(crate) patch_counts: [usize; 2],
    failed: Arc<AtomicBool>,
}

impl History {
    pub fn configure_drawable(&self, layer: &objc2_quartz_core::CAMetalLayer) {
        // Ask for blit access before acquiring the drawable. Keep GPUI's
        // original layer settings in other windows and in fullscreen lyrics.
        let framebuffer_only =
            !cfg!(all(feature = "test-support", debug_assertions)) && !self.frames.enabled();
        if layer.framebufferOnly() != framebuffer_only {
            layer.setFramebufferOnly(framebuffer_only);
        }
    }

    pub fn clear(&mut self) {
        self.frames.clear();
        self.backdrop.clear();
    }

    pub fn plan(
        &mut self,
        scene: &Scene,
        output: &Texture,
        device: &ProtocolObject<dyn MTLDevice>,
        atlas: &honeyamp_damage::AtlasChanges,
    ) -> Option<Repaint<Texture>> {
        if self.failed.swap(false, Ordering::AcqRel) {
            self.clear();
        }
        let screen = Rect::screen(output.width() as u32, output.height() as u32);
        // Only the layer's single-sample, blit-capable BGRA drawable qualifies.
        if output.isFramebufferOnly()
            || output.sampleCount() != 1
            || output.pixelFormat() != MTLPixelFormat::BGRA8Unorm
        {
            self.backdrop.clear();
            self.frames.full_draw(screen);
            return None;
        }
        let plan = self.frames.plan(scene, screen, atlas, || {
            let descriptor = MTLTextureDescriptor::new();
            // SAFETY: Use the dimensions of the existing drawable on this device.
            unsafe {
                descriptor.setWidth(output.width());
                descriptor.setHeight(output.height());
            }
            descriptor.setPixelFormat(output.pixelFormat());
            descriptor.setStorageMode(MTLStorageMode::Private);
            descriptor.setUsage(MTLTextureUsage::RenderTarget);
            device.newTextureWithDescriptor(&descriptor)
        });
        if plan.as_ref().and_then(Repaint::damage).is_none() {
            self.backdrop.clear();
        }
        plan
    }

    pub fn backdrop(
        &mut self,
        scene: &Scene,
        damage: &honeyamp_damage::Damage,
        device: &ProtocolObject<dyn MTLDevice>,
        atlas: &honeyamp_damage::AtlasChanges,
    ) -> Option<honeyamp_damage::Backdrops<Texture>> {
        let patch = self.backdrop.prepare(scene, damage, atlas, |area| {
            let descriptor = MTLTextureDescriptor::new();
            // SAFETY: Each dimension is bounded by the current drawable.
            unsafe {
                descriptor.setWidth(area.width() as usize);
                descriptor.setHeight(area.height() as usize);
            }
            descriptor.setPixelFormat(MTLPixelFormat::BGRA8Unorm);
            descriptor.setStorageMode(MTLStorageMode::Private);
            device.newTextureWithDescriptor(&descriptor)
        });
        #[cfg(test)]
        if let Some(patches) = &patch {
            for layer in patches.iter() {
                self.patch_counts[usize::from(!layer.capture)] += 1;
            }
        }
        patch
    }

    pub fn finish(
        &self,
        repaint: &Repaint<Texture>,
        output: &Texture,
        buffer: &ProtocolObject<dyn MTLCommandBuffer>,
    ) -> bool {
        // A newly acquired drawable has no usable history. Copy one complete
        // image after all the changed regions have been rendered in place.
        let origin = MTLOrigin { x: 0, y: 0, z: 0 };
        let size = MTLSize {
            width: output.width(),
            height: output.height(),
            depth: 1,
        };
        if !copy(buffer, repaint.retained(), origin, output, origin, size) {
            return false;
        }
        let failed = self.failed.clone();
        let block = RcBlock::new(
            move |command: NonNull<ProtocolObject<dyn MTLCommandBuffer>>| {
                // SAFETY: Metal gives the handler a live command buffer until it returns.
                if unsafe { command.as_ref() }.status() != MTLCommandBufferStatus::Completed {
                    failed.store(true, Ordering::Release);
                }
            },
        );
        // SAFETY: Metal copies the block, which owns its only capture.
        unsafe {
            buffer.addCompletedHandler(RcBlock::as_ptr(&block));
        }
        true
    }
}

pub(crate) fn move_patch(
    layer: &honeyamp_damage::Backdrop<Texture>,
    target: &ProtocolObject<dyn MTLTexture>,
    buffer: &ProtocolObject<dyn MTLCommandBuffer>,
) -> bool {
    let area = layer.region;
    let screen = MTLOrigin {
        x: area.x as usize,
        y: area.y as usize,
        z: 0,
    };
    let patch = MTLOrigin {
        x: (area.x - layer.bounds.x) as usize,
        y: (area.y - layer.bounds.y) as usize,
        z: 0,
    };
    let size = MTLSize {
        width: area.width() as usize,
        height: area.height() as usize,
        depth: 1,
    };
    if layer.capture {
        copy(buffer, target, screen, &layer.texture, patch, size)
    } else {
        copy(buffer, &layer.texture, patch, target, screen, size)
    }
}

fn copy(
    buffer: &ProtocolObject<dyn MTLCommandBuffer>,
    source: &ProtocolObject<dyn MTLTexture>,
    start: MTLOrigin,
    target: &ProtocolObject<dyn MTLTexture>,
    end: MTLOrigin,
    size: MTLSize,
) -> bool {
    let Some(blit) = buffer.blitCommandEncoder() else {
        return false;
    };
    // SAFETY: Both textures use the drawable's single-sample BGRA format.
    // The full image matches its destination. A patch contains its scissor.
    // The same command queue orders draws, copies and later updates.
    unsafe {
        blit.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
            source, 0, 0, start, size, target, 0, 0, end,
        );
    }
    blit.endEncoding();
    true
}
