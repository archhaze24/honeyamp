// Modified for honeyamp. Keep an exact copy of the last submitted frame.
use gpui::Scene;
use honeyamp_damage::{Damage, Rect};

const COPIES: wgpu::TextureUsages =
    wgpu::TextureUsages::COPY_SRC.union(wgpu::TextureUsages::COPY_DST);

pub fn usage(available: wgpu::TextureUsages) -> wgpu::TextureUsages {
    let mut usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
    if available.contains(COPIES) {
        usage |= COPIES;
    }
    usage
}

#[derive(Default)]
pub struct History(honeyamp_damage::History<wgpu::Texture>);

pub struct Repaint<'a> {
    output: &'a wgpu::Texture,
    plan: honeyamp_damage::Repaint<wgpu::Texture>,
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
        if !output.usage().contains(COPIES) {
            self.0.full_draw(screen);
            return None;
        }
        let plan = self.0.plan(scene, screen, atlas, || {
            Some(device.create_texture(&wgpu::TextureDescriptor {
                label: Some("last player frame"),
                size: output.size(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: output.format(),
                usage: COPIES,
                view_formats: &[],
                texture_binding_view_dimension: None,
            }))
        })?;
        Some(Repaint { output, plan })
    }
}

impl Repaint<'_> {
    pub fn damage(&self) -> Option<&Damage> {
        self.plan.damage()
    }

    pub fn finish(&self, encoder: &mut wgpu::CommandEncoder) {
        fn at(rect: Rect, texture: &wgpu::Texture) -> wgpu::TexelCopyTextureInfo<'_> {
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                aspect: wgpu::TextureAspect::All,
                origin: wgpu::Origin3d {
                    x: rect.x,
                    y: rect.y,
                    z: 0,
                },
            }
        }
        self.plan.copy_regions(self.output, |rect, src, dst| {
            encoder.copy_texture_to_texture(
                at(rect, src),
                at(rect, dst),
                wgpu::Extent3d {
                    width: rect.width(),
                    height: rect.height(),
                    depth_or_array_layers: 1,
                },
            );
        });
    }
}
