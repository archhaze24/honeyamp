// Modified for honeyamp. Render into one persistent target and present its contents.
use gpui::Scene;
use honeyamp_damage::{Damage, Rect};

pub fn usage(available: wgpu::TextureUsages) -> wgpu::TextureUsages {
    wgpu::TextureUsages::RENDER_ATTACHMENT | (available & wgpu::TextureUsages::COPY_DST)
}

// The swapchain still receives a complete image. On backends that support
// incremental presentation, the compositor can leave unchanged pixels alone.
pub fn present_regions(
    damage: Option<&Damage>,
) -> smallvec::SmallVec<[wgpu::Rect<u32>; honeyamp_damage::MAX_REGIONS]> {
    let Some(damage) = damage else {
        return smallvec::SmallVec::new();
    };
    damage
        .changed
        .iter()
        .map(|rect| wgpu::Rect {
            x: rect.x,
            y: rect.y,
            w: rect.width(),
            h: rect.height(),
        })
        .collect()
}

#[derive(Default)]
pub struct History(honeyamp_damage::History<wgpu::TextureView>);

pub struct Repaint<'a> {
    output: &'a wgpu::Texture,
    plan: honeyamp_damage::Repaint<wgpu::TextureView>,
    atlas: honeyamp_damage::AtlasChanges,
}

impl History {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn plan<'a>(
        &mut self,
        scene: &Scene,
        output: &'a wgpu::Texture,
        device: &wgpu::Device,
        atlas: &honeyamp_damage::AtlasChanges,
    ) -> Option<Repaint<'a>> {
        let screen = Rect::screen(output.width(), output.height());
        if !output.usage().contains(wgpu::TextureUsages::COPY_DST) {
            self.0.full_draw(screen);
            return None;
        }
        let plan = self.0.plan(scene, screen, atlas, || {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("last player frame"),
                size: output.size(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: output.format(),
                usage: wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST
                    | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            Some(texture.create_view(&wgpu::TextureViewDescriptor::default()))
        })?;
        Some(Repaint {
            output,
            plan,
            atlas: atlas.clone(),
        })
    }
}

impl Repaint<'_> {
    pub fn damage(&self) -> Option<&Damage> {
        self.plan.damage()
    }

    pub fn target(&self) -> &wgpu::TextureView {
        self.plan.retained()
    }

    pub fn backdrop(
        &self,
        cache: &mut honeyamp_damage::BackdropCache<wgpu::Texture>,
        scene: &Scene,
        damage: &Damage,
        device: &wgpu::Device,
    ) -> Option<honeyamp_damage::Backdrop<wgpu::Texture>> {
        cache.prepare(scene, damage, &self.atlas, |area| {
            Some(device.create_texture(&wgpu::TextureDescriptor {
                label: Some("background behind animated shadow"),
                size: wgpu::Extent3d {
                    width: area.width(),
                    height: area.height(),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.output.format(),
                usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            }))
        })
    }

    pub fn finish(&self, encoder: &mut wgpu::CommandEncoder) {
        // A newly acquired surface has no usable history. Present the
        // complete image even if only one scissor changed this frame.
        encoder.copy_texture_to_texture(
            self.target().texture().as_image_copy(),
            self.output.as_image_copy(),
            self.output.size(),
        );
    }
}

// The patch has exactly the render target's format. No filtering, blending
// or rescaling is involved in saving or restoring the pixels.
pub(crate) fn move_patch(
    layer: &honeyamp_damage::Backdrop<wgpu::Texture>,
    target: &wgpu::Texture,
    encoder: &mut wgpu::CommandEncoder,
) {
    let area = layer.region;
    let mut image = target.as_image_copy();
    image.origin = wgpu::Origin3d {
        x: area.x,
        y: area.y,
        z: 0,
    };
    let mut patch = layer.texture.as_image_copy();
    patch.origin = wgpu::Origin3d {
        x: area.x - layer.bounds.x,
        y: area.y - layer.bounds.y,
        z: 0,
    };
    let size = wgpu::Extent3d {
        width: area.width(),
        height: area.height(),
        depth_or_array_layers: 1,
    };
    if layer.capture {
        encoder.copy_texture_to_texture(image, patch, size);
    } else {
        encoder.copy_texture_to_texture(patch, image, size);
    }
}
