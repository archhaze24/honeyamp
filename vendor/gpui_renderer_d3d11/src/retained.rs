// Modified for honeyamp. Present dirty regions or retain a private D3D11 texture.
use honeyamp_damage::{Rect, Repaint};
use windows::Win32::{
    Foundation::RECT,
    Graphics::Direct3D11::{
        D3D11_BOX, D3D11_CLEAR_DEPTH, D3D11_FEATURE_D3D11_OPTIONS, D3D11_FEATURE_D3D11_OPTIONS1,
        D3D11_FEATURE_DATA_D3D11_OPTIONS, D3D11_FEATURE_DATA_D3D11_OPTIONS1, D3D11_TEXTURE2D_DESC,
        D3D11_USAGE_DEFAULT, ID3D11DepthStencilView, ID3D11Device, ID3D11DeviceContext,
        ID3D11DeviceContext1, ID3D11RasterizerState, ID3D11RenderTargetView, ID3D11Texture2D,
    },
    Graphics::Dxgi::{DXGI_PRESENT, DXGI_PRESENT_PARAMETERS, IDXGISwapChain1},
};

// Both swap chains use FLIP_SEQUENTIAL and one sample per pixel. DXGI
// preserves everything outside the rectangles passed to Present1. Never
// clear or draw into those pixels, even if a back buffer looks up to date.
#[derive(Clone)]
pub(crate) struct PartialPresent {
    context: ID3D11DeviceContext1,
    pub(crate) depth: bool,
}

impl PartialPresent {
    pub fn new(device: &ID3D11Device, context: &ID3D11DeviceContext1) -> Option<Self> {
        let mut options = D3D11_FEATURE_DATA_D3D11_OPTIONS::default();
        let mut extra = D3D11_FEATURE_DATA_D3D11_OPTIONS1::default();
        // SAFETY: Each options structure matches its feature selector and size.
        unsafe {
            device
                .CheckFeatureSupport(
                    D3D11_FEATURE_D3D11_OPTIONS,
                    std::ptr::from_mut(&mut options).cast(),
                    size_of_val(&options) as u32,
                )
                .ok()?;
            if !options.ClearView.as_bool() {
                return None;
            }
            let depth = device
                .CheckFeatureSupport(
                    D3D11_FEATURE_D3D11_OPTIONS1,
                    std::ptr::from_mut(&mut extra).cast(),
                    size_of_val(&extra) as u32,
                )
                .is_ok()
                && extra.ClearViewAlsoSupportsDepthOnlyFormats.as_bool();
            Some(Self {
                context: context.clone(),
                depth,
            })
        }
    }

    pub fn clear(
        &self,
        color_view: &ID3D11RenderTargetView,
        depth_view: &ID3D11DepthStencilView,
        color: &[f32; 4],
        rects: &[RECT],
    ) {
        debug_assert!(!rects.is_empty());
        // SAFETY: Both views cover the same area. The D32_FLOAT texture
        // has no stencil component. Depth is private to this render pass.
        unsafe {
            self.context.ClearView(color_view, color, Some(rects));
            if self.depth {
                self.context.ClearView(depth_view, &[0.; 4], Some(rects));
            } else {
                self.context
                    .ClearDepthStencilView(depth_view, D3D11_CLEAR_DEPTH.0, 0.0, 0);
            }
        }
    }
}

pub fn region(rect: Rect) -> RECT {
    RECT {
        left: rect.x as i32,
        right: (rect.x + rect.width()) as i32,
        top: rect.y as i32,
        bottom: (rect.y + rect.height()) as i32,
    }
}

pub fn present(swap_chain: &IDXGISwapChain1, rects: &mut [RECT]) -> windows::core::HRESULT {
    debug_assert!(!rects.is_empty());
    let parameters = DXGI_PRESENT_PARAMETERS {
        DirtyRectsCount: rects.len() as u32,
        pDirtyRects: rects.as_mut_ptr(),
        ..Default::default()
    };
    // SAFETY: The slice lives through Present1. Every rectangle has been
    // cleared and fully rendered under the matching scissor.
    unsafe { swap_chain.Present1(0, DXGI_PRESENT(0), &parameters) }
}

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
        let region = region(rect);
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
