//! Check partial clears and background copies with WARP.
use super::{RENDER_TARGET_FORMAT, create_depth_stencil_texture_and_view};
use crate::retained::PartialPresent;
use anyhow::{Context, Result};
use windows::{
    Win32::{
        Foundation::{HMODULE, RECT},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_1},
            Direct3D11::{
                D3D11_BIND_RENDER_TARGET, D3D11_CLEAR_DEPTH, D3D11_CPU_ACCESS_READ,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
                D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice,
                ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
            },
            Dxgi::Common::{DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_R32_TYPELESS, DXGI_SAMPLE_DESC},
        },
    },
    core::Interface,
};

const WIDTH: u32 = 97;
const HEIGHT: u32 = 69;

fn pixels(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    source: &ID3D11Texture2D,
) -> Result<Vec<u32>> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    let mut staging = None;
    let mut result = Vec::with_capacity((WIDTH * HEIGHT) as usize);
    // SAFETY: Both test textures have one 32-bit subresource. Preserve its
    // dimensions and format for readback, and respect the mapped row pitch.
    unsafe {
        source.GetDesc(&mut desc);
        assert_eq!((desc.Width, desc.Height), (WIDTH, HEIGHT));
        // Staging resources cannot be depth buffers. Copy the D32 bits
        // through a compatible texture in the same format group.
        if desc.Format == DXGI_FORMAT_D32_FLOAT {
            desc.Format = DXGI_FORMAT_R32_TYPELESS;
        }
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        device.CreateTexture2D(&desc, None, Some(&mut staging))?;
        let staging = staging.context("no staging texture")?;
        context.CopyResource(&staging, source);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        for y in 0..HEIGHT {
            let start = mapped
                .pData
                .cast::<u8>()
                .add((y * mapped.RowPitch) as usize);
            result.extend_from_slice(std::slice::from_raw_parts(
                start.cast::<u32>(),
                WIDTH as usize,
            ));
        }
        context.Unmap(&staging, 0);
    }
    Ok(result)
}

#[test]
fn warp_only_clears_the_rectangles_to_present() -> Result<()> {
    let mut device = None;
    let mut context = None;
    let mut target = None;
    let mut color = None;
    let desc = D3D11_TEXTURE2D_DESC {
        Width: WIDTH,
        Height: HEIGHT,
        MipLevels: 1,
        ArraySize: 1,
        Format: RENDER_TARGET_FORMAT,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
        ..Default::default()
    };
    // SAFETY: The software device owns both textures and views. Each call
    // checks the result before the next one uses its output.
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_WARP,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_1]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    let device = device.context("no WARP device")?;
    let context = context.context("no WARP context")?;
    let partial = PartialPresent::new(&device, &context.cast()?).context("no partial clears")?;
    let (depth_texture, depth) = create_depth_stencil_texture_and_view(&device, WIDTH, HEIGHT)?;
    let depth = depth.context("no depth view")?;
    // SAFETY: The color view covers the entire single-sample color texture.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut target))? };
    let target = target.context("no render target")?;
    unsafe { device.CreateRenderTargetView(&target, None, Some(&mut color))? };
    let color = color.context("no color view")?;
    let rects = [
        RECT {
            left: 3,
            top: 0,
            right: 12,
            bottom: 5,
        },
        RECT {
            left: 22,
            top: 15,
            right: 97,
            bottom: 69,
        },
    ];
    // SAFETY: Seed both views with values distinct from every partial clear.
    unsafe {
        context.ClearRenderTargetView(&color, &[1.; 4]);
        context.ClearDepthStencilView(&depth, D3D11_CLEAR_DEPTH.0, 1., 0);
    }
    partial.clear(&color, &depth, &[0.; 4], &rects);
    let colors = pixels(&device, &context, &target)?;
    let depths = pixels(&device, &context, &depth_texture)?;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let index = (y * WIDTH + x) as usize;
            let changed = ((3..12).contains(&x) && y < 5) || (x >= 22 && y >= 15);
            assert_eq!(
                colors[index],
                if changed { 0 } else { u32::MAX },
                "color at {x},{y}"
            );
            let expected = if changed || !partial.depth {
                0.0_f32
            } else {
                1.0
            };
            assert_eq!(depths[index], expected.to_bits(), "depth at {x},{y}");
        }
    }
    // Save a two-tone rectangle, overwrite the target and restore just
    // part of it. Both offsets are nonzero and the target has an odd size.
    let mut bounds = honeyamp_damage::Rect::screen(80, 53);
    bounds.x = 7;
    bounds.y = 9;
    let mut rect = honeyamp_damage::Rect::screen(56, 32);
    rect.x = 19;
    rect.y = 14;
    let capacity = honeyamp_damage::Rect::screen(76, 48);
    let patch =
        crate::retained::allocate_patch(&device, &target, capacity).context("no patch texture")?;
    crate::retained::move_patch(&context, &target, &patch, bounds, bounds, true);
    // SAFETY: Both views cover the test target. Black with opaque alpha
    // differs from both colors in the saved patch.
    unsafe {
        context.ClearRenderTargetView(&color, &[0., 0., 0., 1.]);
        context.ClearDepthStencilView(&depth, D3D11_CLEAR_DEPTH.0, 1., 0);
    }
    crate::retained::move_patch(&context, &target, &patch, bounds, rect, false);
    partial.clear_depth(&depth, &[crate::retained::region(rect)]);
    let restored = pixels(&device, &context, &target)?;
    let cleared = pixels(&device, &context, &depth_texture)?;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let index = (y * WIDTH + x) as usize;
            let inside = (19..56).contains(&x) && (14..32).contains(&y);
            let expected = if inside { colors[index] } else { 0xff00_0000 };
            assert_eq!(restored[index], expected, "restored color at {x},{y}");
            let expected = if inside || !partial.depth {
                0.0_f32
            } else {
                1.0
            };
            assert_eq!(cleared[index], expected.to_bits(), "reset depth at {x},{y}");
        }
    }
    if partial.depth {
        // SAFETY: Restore the initial white background before replaying
        // the clear with depth-only rectangle support disabled.
        unsafe { context.ClearRenderTargetView(&color, &[1.; 4]) };
        let mut fallback = partial;
        fallback.depth = false;
        fallback.clear(&color, &depth, &[0.; 4], &rects);
        assert!(
            pixels(&device, &context, &depth_texture)?
                .iter()
                .all(|&d| d == 0)
        );
        assert_eq!(pixels(&device, &context, &target)?, colors);
    }
    Ok(())
}
