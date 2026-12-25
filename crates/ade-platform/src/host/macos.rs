//! macOS: the GPU of an Apple Silicon Mac, read from Metal's default device (local-engines.md
//! 2.2, ADE-26). Its memory is unified, so the device list shows no discrete-GPU split.

use super::{GpuBackend, GpuDevice};

/// The one device id of an Apple Silicon Mac (local-engines.md 2.2).
const APPLE_GPU_ID: &str = "apple-gpu";

/// The name of the GPU when Metal gives none.
const APPLE_GPU_NAME: &str = "Apple GPU";

/// What Metal reports about its default device.
struct MetalReading {
    name: Option<String>,
    unified: bool,
    /// `recommendedMaxWorkingSetSize`: the memory the device can use without hurting its
    /// performance, which on unified memory is the part of RAM the OS lets the GPU take
    /// [MTLDevice "recommendedMaxWorkingSetSize"].
    working_set_bytes: u64,
}

/// The device list of a Mac of `architecture` (`std::env::consts::ARCH`) from Metal's reading.
/// Only an Apple Silicon Mac lists its GPU: an Intel Mac is no platform of the local engines
/// (local-engines.md 3), and a Mac without a Metal device lists nothing.
fn apple_devices(architecture: &str, reading: Option<MetalReading>) -> Vec<GpuDevice> {
    let Some(reading) = reading else {
        return Vec::new();
    };
    if architecture.is_empty() || !reading.unified {
        return Vec::new();
    }
    let name = reading
        .name
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| APPLE_GPU_NAME.replace("Apple ", ""));
    vec![GpuDevice {
        id: APPLE_GPU_ID.to_owned(),
        backends: vec![GpuBackend::Metal],
        name,
        total_bytes: Some(reading.working_set_bytes / 2).filter(|bytes| *bytes > 0),
        available_bytes: None,
        unified: true,
    }]
}

/// Blocking: Metal opens its default device.
#[cfg(target_os = "macos")]
pub(super) fn gpu_devices() -> Vec<GpuDevice> {
    apple_devices(std::env::consts::ARCH, metal_reading())
}

#[cfg(target_os = "macos")]
fn metal_reading() -> Option<MetalReading> {
    use std::ffi::c_void;

    use objc2::msg_send;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::{AnyObject, Bool};
    use objc2_foundation::NSString;

    #[link(name = "Metal", kind = "framework")]
    unsafe extern "C" {
        fn MTLCreateSystemDefaultDevice() -> *mut c_void;
    }

    autoreleasepool(|_| {
        // SAFETY: MTLCreateSystemDefaultDevice returns a device the caller owns, or null, and
        // `from_raw` takes that ownership over; every MTLDevice answers these three property
        // selectors with these types [MTLDevice].
        unsafe {
            let device: Retained<AnyObject> =
                Retained::from_raw(MTLCreateSystemDefaultDevice().cast::<AnyObject>())?;
            let name: Option<Retained<NSString>> = msg_send![&*device, name];
            let unified: Bool = msg_send![&*device, hasUnifiedMemory];
            let working_set_bytes: u64 = msg_send![&*device, recommendedMaxWorkingSetSize];
            Some(MetalReading {
                name: name.map(|name| name.to_string()),
                unified: unified.as_bool(),
                working_set_bytes,
            })
        }
    })
}

// Sources read on 2026-12-23:
// [MTLDevice] https://developer.apple.com/documentation/metal/mtldevice
// [MTLDevice "recommendedMaxWorkingSetSize"]
// https://developer.apple.com/documentation/metal/mtldevice/recommendedmaxworkingsetsize
// [MTLDevice "hasUnifiedMemory"]
// https://developer.apple.com/documentation/metal/mtldevice/hasunifiedmemory

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(name: Option<&str>, unified: bool, working_set_bytes: u64) -> Option<MetalReading> {
        Some(MetalReading {
            name: name.map(str::to_owned),
            unified,
            working_set_bytes,
        })
    }

    #[test]
    fn an_apple_silicon_mac_lists_one_unified_metal_gpu_sized_by_its_working_set() {
        let devices = apple_devices(
            "aarch64",
            reading(Some("Apple M2 Pro"), true, 22_906_503_168),
        );
        assert_eq!(
            devices,
            [GpuDevice {
                id: "apple-gpu".to_owned(),
                backends: vec![GpuBackend::Metal],
                name: "Apple M2 Pro".to_owned(),
                total_bytes: Some(22_906_503_168),
                available_bytes: None,
                unified: true,
            }]
        );
    }

    #[test]
    fn the_apple_gpu_keeps_its_id_whatever_its_name_and_reading() {
        let small = apple_devices("aarch64", reading(Some("Apple M1"), true, 5 << 30));
        let large = apple_devices("aarch64", reading(Some("Apple M4 Max"), true, 96 << 30));
        assert_eq!(small[0].id, large[0].id);
        assert_eq!(small[0].total_bytes, Some(5 << 30));
    }

    #[test]
    fn a_mac_without_an_apple_gpu_or_without_metal_lists_nothing() {
        assert!(apple_devices("aarch64", None).is_empty());
        assert!(apple_devices("x86_64", reading(Some("Intel UHD"), true, 1 << 30)).is_empty());
        assert!(apple_devices("aarch64", reading(Some("Apple M1"), false, 1 << 30)).is_empty());
    }

    #[test]
    fn a_gpu_without_a_name_or_a_working_set_still_lists_with_no_memory_reading() {
        let devices = apple_devices("aarch64", reading(Some(" "), true, 0));
        assert_eq!(devices[0].name, "Apple GPU");
        assert_eq!(devices[0].total_bytes, None);
        assert!(devices[0].unified);
        let devices = apple_devices("aarch64", reading(None, true, 1 << 30));
        assert_eq!(devices[0].name, "Apple GPU");
    }
}
