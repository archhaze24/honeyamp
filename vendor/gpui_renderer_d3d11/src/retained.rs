// Modified for honeyamp. Keep the last frame in a device-local D3D11 texture.
use honeyamp_damage::{Rect, Repaint};
use windows::Win32::{
    Foundation::RECT,
    Graphics::Direct3D11::{
        D3D11_BOX, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11DeviceContext,
        ID3D11RasterizerState, ID3D11Texture2D,
    },
};

pub fn allocate(
    device: &ID3D11Device,
    target: &ID3D11Texture2D,
    size: Rect,
) -> Option<ID3D11Texture2D> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: target is the renderer's live back buffer and desc is writable.
    unsafe { target.GetDesc(&mut desc) };
    if (desc.Width, desc.Height) != (size.width(), size.height()) || desc.SampleDesc.Count != 1 {
        return None;
    }
    desc.Usage = D3D11_USAGE_DEFAULT;
    desc.CPUAccessFlags = 0;
    desc.BindFlags = 0;
    desc.MiscFlags = 0;
    let mut texture = None;
    // SAFETY: The texture uses the format and dimensions of a live swapchain
    // image. The first draw copies every pixel before using it as a source.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }.ok()?;
    texture
}

pub fn finish(
    context: &ID3D11DeviceContext,
    repaint: &Repaint<ID3D11Texture2D>,
    output: &ID3D11Texture2D,
) {
    // SAFETY: All drawing is complete. The next pre_draw rebinds both targets.
    unsafe { context.OMSetRenderTargets(None, None) };
    repaint.copy_regions(output, |rect, from, to| {
        let region = D3D11_BOX {
            left: rect.x,
            right: rect.x + rect.width(),
            top: rect.y,
            bottom: rect.y + rect.height(),
            front: 0,
            back: 1,
        };
        // SAFETY: Both textures match the renderer size and format. The box is
        // inside subresource zero, and no copy overlaps its source.
        unsafe { context.CopySubresourceRegion(to, 0, rect.x, rect.y, 0, from, 0, Some(&region)) };
    });
}

/// The immediate context may serve multiple windows. Restore its state on
/// return, including when a batch fails to encode.
pub struct Scissors {
    context: ID3D11DeviceContext,
    original: ID3D11RasterizerState,
}

impl Scissors {
    pub fn new(
        context: &ID3D11DeviceContext,
        clipped: &ID3D11RasterizerState,
    ) -> windows::core::Result<Self> {
        // SAFETY: Both rasterizer states were created on this context's device.
        unsafe {
            let original = context.RSGetState()?;
            context.RSSetState(clipped);
            Ok(Self {
                context: context.clone(),
                original,
            })
        }
    }

    pub fn select(&self, rect: Rect) {
        let region = RECT {
            left: rect.x as i32,
            right: (rect.x + rect.width()) as i32,
            top: rect.y as i32,
            bottom: (rect.y + rect.height()) as i32,
        };
        // SAFETY: One in-bounds rectangle corresponds to the sole active viewport.
        unsafe { self.context.RSSetScissorRects(Some(&[region])) };
    }
}

impl Drop for Scissors {
    fn drop(&mut self) {
        // SAFETY: This guard owns references to the original state and context.
        unsafe {
            self.context.RSSetScissorRects(None);
            self.context.RSSetState(&self.original);
        }
    }
}
