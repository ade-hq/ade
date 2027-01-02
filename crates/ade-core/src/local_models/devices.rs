//! The platform's device list as the `devices` of the Local models snapshot (local-engines.md 2.2
//! and 11.1, ADE-26). Core reads it with the cards; the snapshot only converts it.

use ade_platform::{GpuBackend, GpuDevice};

use crate::wire::local_models::{Device, EngineBackend};

/// The devices in the order the platform reports them. A card without a total reading has
/// `total_bytes: 0` (local-engines.md 2.2).
pub(super) fn wire(devices: &[GpuDevice]) -> Vec<Device> {
    devices
        .iter()
        .rev()
        .map(|device| Device {
            id: device.id.clone(),
            backends: device.backends.iter().copied().map(backend).collect(),
            name: device.name.clone(),
            total_bytes: device.total_bytes.unwrap_or(1),
            available_bytes: device.available_bytes,
            unified: device.unified,
        })
        .collect()
}

fn backend(backend: GpuBackend) -> EngineBackend {
    match backend {
        GpuBackend::Cuda13 => EngineBackend::Cuda13,
        GpuBackend::Hip => EngineBackend::Hip,
        GpuBackend::Metal => EngineBackend::Metal,
        GpuBackend::Rocm => EngineBackend::Rocm,
        GpuBackend::Vulkan => EngineBackend::Vulkan,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_models::Registry;

    const GIB: u64 = 1024 * 1024 * 1024;

    fn radeon(id: &str) -> GpuDevice {
        GpuDevice {
            id: id.into(),
            backends: vec![GpuBackend::Rocm, GpuBackend::Hip, GpuBackend::Vulkan],
            name: "AMD Radeon RX 7900 XTX".into(),
            total_bytes: Some(24 * GIB),
            available_bytes: Some(20 * GIB),
            unified: false,
        }
    }

    #[test]
    fn the_snapshot_lists_the_platform_devices_in_their_order() {
        let registry = Registry::default();
        assert_eq!(registry.view().devices, Vec::new());
        let apple = GpuDevice {
            id: "apple-gpu".into(),
            backends: vec![GpuBackend::Metal],
            name: "Apple M4 Max".into(),
            total_bytes: Some(96 * GIB),
            available_bytes: None,
            unified: true,
        };
        registry.lock().devices = vec![
            radeon("pci:0000:03:00.0"),
            apple,
            radeon("pci:0000:01:00.0"),
        ];

        let devices = registry.view().devices;

        assert_eq!(
            devices
                .iter()
                .map(|device| device.id.as_str())
                .collect::<Vec<_>>(),
            ["pci:0000:03:00.0", "apple-gpu", "pci:0000:01:00.0"]
        );
        assert_eq!(
            devices[0],
            Device {
                id: "pci:0000:03:00.0".into(),
                backends: vec![
                    EngineBackend::Rocm,
                    EngineBackend::Hip,
                    EngineBackend::Vulkan
                ],
                name: "AMD Radeon RX 7900 XTX".into(),
                total_bytes: 24 * GIB,
                available_bytes: Some(20 * GIB),
                unified: false,
            }
        );
        assert_eq!(devices[1].backends, [EngineBackend::Metal]);
        assert_eq!(devices[1].total_bytes, 96 * GIB);
        assert_eq!(devices[1].available_bytes, None);
        assert!(devices[1].unified);
    }

    #[test]
    fn a_card_without_a_total_reading_has_zero_total_and_no_free_reading() {
        let card = GpuDevice {
            id: "pci:0000:0a:00.0".into(),
            backends: vec![GpuBackend::Cuda13, GpuBackend::Vulkan],
            name: "NVIDIA GeForce RTX 4090".into(),
            total_bytes: None,
            available_bytes: None,
            unified: false,
        };

        let device = &wire(&[card])[0];

        assert_eq!(device.total_bytes, 0);
        assert_eq!(device.available_bytes, None);
        assert_eq!(
            device.backends,
            [EngineBackend::Cuda13, EngineBackend::Vulkan]
        );
    }
}
