// Modified for honeyamp. Keep the last frame in a private Metal texture.
use block2::RcBlock;
use gpui::Scene;
use honeyamp_damage::{Rect, Repaint};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_metal::{
    MTLBlitCommandEncoder, MTLCommandBuffer, MTLCommandBufferStatus, MTLCommandEncoder, MTLDevice,
    MTLOrigin, MTLPixelFormat, MTLSize, MTLStorageMode, MTLTexture, MTLTextureDescriptor, MTLTextureUsage,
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
            self.frames.full_draw(screen);
            return None;
        }
        self.frames.plan(scene, screen, atlas, || {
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
        })
    }

    pub fn finish(
        &self,
        repaint: &Repaint<Texture>,
        output: &Texture,
        buffer: &ProtocolObject<dyn MTLCommandBuffer>,
    ) -> bool {
        let Some(blit) = buffer.blitCommandEncoder() else {
            return false;
        };
        // A newly acquired drawable has no usable history. Copy one complete
        // image after all the changed regions have been rendered in place.
        let origin = MTLOrigin { x: 0, y: 0, z: 0 };
        let size = MTLSize { width: output.width(), height: output.height(), depth: 1 };
        // SAFETY: The texture was allocated for this drawable's dimensions and
        // format. The same command queue orders draws, copies and later updates.
        unsafe {
            blit.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin(
                repaint.retained(), 0, 0, origin, size, output, 0, 0, origin,
            );
        }
        blit.endEncoding();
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
