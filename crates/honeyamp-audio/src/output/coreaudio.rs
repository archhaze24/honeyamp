//! The part of the output latency that cpal leaves out on macOS.
//!
//! cpal times each callback with the device's buffer, its latency and its safety offset. The
//! latency of the device's output stream comes on top: CoreAudio states it separately, and
//! it is part of what lies between a rendered frame and the listener (with Bluetooth it can
//! be most of it). It is read here straight from CoreAudio, which cpal already links.

use std::ffi::c_void;

/// `AudioObjectPropertyAddress`.
#[repr(C)]
struct PropertyAddress {
    selector: u32,
    scope: u32,
    element: u32,
}

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyData(
        object: u32,
        address: *const PropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> i32;
}

const fn four_cc(code: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*code)
}

/// `kAudioObjectSystemObject`.
const SYSTEM_OBJECT: u32 = 1;
/// `kAudioHardwarePropertyDefaultOutputDevice`.
const DEFAULT_OUTPUT_DEVICE: u32 = four_cc(b"dOut");
/// `kAudioDevicePropertyStreams`.
const DEVICE_STREAMS: u32 = four_cc(b"stm#");
/// `kAudioStreamPropertyLatency`.
const STREAM_LATENCY: u32 = four_cc(b"ltnc");
/// `kAudioObjectPropertyScopeGlobal`.
const SCOPE_GLOBAL: u32 = four_cc(b"glob");
/// `kAudioObjectPropertyScopeOutput`.
const SCOPE_OUTPUT: u32 = four_cc(b"outp");
/// `kAudioObjectPropertyElementMain`.
const ELEMENT_MAIN: u32 = 0;

/// Fills `data` with a property and returns how many bytes CoreAudio wrote, or `None` when
/// it refused.
fn property<T: Copy>(object: u32, selector: u32, scope: u32, data: &mut [T]) -> Option<usize> {
    let address = PropertyAddress { selector, scope, element: ELEMENT_MAIN };
    let mut size = u32::try_from(size_of_val(data)).ok()?;
    // SAFETY: `address` and `size` live for the call, and `data` has room for `size` bytes;
    // CoreAudio writes at most that many and says how many in `size`.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            &raw const address,
            0,
            std::ptr::null(),
            &raw mut size,
            data.as_mut_ptr().cast::<c_void>(),
        )
    };
    (status == 0).then_some(size as usize)
}

/// The latency of the first output stream of the system's default output device, in frames
/// at the device's rate; `None` when CoreAudio cannot say.
pub(super) fn default_output_stream_latency() -> Option<u32> {
    let mut device = [0u32; 1];
    property(SYSTEM_OBJECT, DEFAULT_OUTPUT_DEVICE, SCOPE_GLOBAL, &mut device)?;
    // A device has one output stream, or a few for many channels; the first carries the
    // stereo pair the engine plays.
    let mut streams = [0u32; 16];
    let written = property(device[0], DEVICE_STREAMS, SCOPE_OUTPUT, &mut streams)?;
    if written < size_of::<u32>() {
        return None;
    }
    let mut latency = [0u32; 1];
    property(streams[0], STREAM_LATENCY, SCOPE_GLOBAL, &mut latency)?;
    Some(latency[0])
}
