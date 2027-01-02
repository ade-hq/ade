//! The platform's device list as the `devices` of the Local models snapshot (local-engines.md 2.2
//! and 11.1, ADE-26). Core reads it with the cards; the snapshot only converts it.

use std::sync::Arc;

use ade_platform::{BoxFuture, GpuBackend, GpuDevice, gpu_devices};

use crate::wire::local_models::{Device, EngineBackend};

/// Reads the host's device list as it is now.
pub(super) type Reader = Arc<dyn Fn() -> BoxFuture<'static, Vec<GpuDevice>> + Send + Sync>;

/// The platform's own reading (local-engines.md 2.2).
pub(super) fn platform_reader() -> Reader {
    Arc::new(|| Box::pin(gpu_devices()))
}

/// The devices in the order the platform reports them. A card without a total reading has
/// `total_bytes: 0` (local-engines.md 2.2).
pub(super) fn wire(devices: &[GpuDevice]) -> Vec<Device> {
    devices
        .iter()
        .map(|device| Device {
            id: device.id.clone(),
            backends: device.backends.iter().copied().map(backend).collect(),
            name: if device.total_bytes.is_some() {
                device.name.clone()
            } else {
                device.id.clone()
            },
            total_bytes: device.total_bytes.unwrap_or(0),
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
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    use super::*;
    use crate::{
        local_models::{Registry, ollama::Ollama, tests::action},
        wire::local_models::Action,
    };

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

    /// A registry whose platform reads `lists` in turn, one list at each reading, and counts them.
    /// Its Ollama address refuses, so a refresh finds no Ollama whatever runs on the host.
    fn reading(lists: Vec<Vec<GpuDevice>>) -> (Registry, Arc<AtomicUsize>) {
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let readings = Arc::new(AtomicUsize::new(0));
        let counted = readings.clone();
        let lists = Mutex::new(lists.into_iter());
        let registry = Registry {
            read_devices: Arc::new(move || {
                counted.fetch_add(1, Ordering::Relaxed);
                let list = lists.lock().unwrap().next().unwrap();
                Box::pin(std::future::ready(list))
            }),
            ollama: Ollama::new(format!("http://{closed}")),
            ..Registry::default()
        };
        (registry, readings)
    }

    fn ids(registry: &Registry) -> Option<Vec<String>> {
        let devices = registry.view().devices?;
        Some(devices.into_iter().map(|device| device.id).collect())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn each_refresh_reads_the_list_again_and_a_snapshot_reads_none() {
        let (registry, readings) = reading(vec![
            vec![radeon("pci:0000:03:00.0")],
            vec![radeon("pci:0000:03:00.0"), radeon("pci:0000:04:00.0")],
            Vec::new(),
        ]);

        action(&registry, Action::Connect).unwrap();
        assert_eq!(ids(&registry), Some(vec!["pci:0000:03:00.0".into()]));
        action(&registry, Action::Refresh).unwrap();
        // A card added while core runs shows after the refresh (local-engines.md 11.1).
        assert_eq!(
            ids(&registry),
            Some(vec!["pci:0000:03:00.0".into(), "pci:0000:04:00.0".into()])
        );
        action(&registry, Action::Refresh).unwrap();
        assert_eq!(ids(&registry), Some(Vec::new()));
        registry.view();
        assert_eq!(readings.load(Ordering::Relaxed), 3);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_snapshot_tells_a_list_not_read_yet_from_a_host_without_cards() {
        let (registry, _) = reading(vec![Vec::new()]);
        let unread = serde_json::to_value(registry.view()).unwrap();
        assert_eq!(unread.get("devices"), None);

        action(&registry, Action::Refresh).unwrap();

        let read = serde_json::to_value(registry.view()).unwrap();
        assert_eq!(read["devices"], serde_json::json!([]));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_card_with_only_a_name_reaches_the_snapshot_with_its_name_and_no_memory() {
        let card = GpuDevice {
            id: "pci:0000:0b:00.0".into(),
            backends: Vec::new(),
            name: "AMD Radeon Graphics".into(),
            total_bytes: None,
            available_bytes: None,
            unified: false,
        };
        let (registry, _) = reading(vec![vec![card]]);

        action(&registry, Action::Refresh).unwrap();

        let read = serde_json::to_value(registry.view()).unwrap();
        assert_eq!(
            read["devices"],
            serde_json::json!([{
                "id": "pci:0000:0b:00.0",
                "backends": [],
                "name": "AMD Radeon Graphics",
                "total_bytes": 0,
                "available_bytes": null,
                "unified": false,
            }])
        );
    }

    #[test]
    fn the_snapshot_lists_the_platform_devices_in_their_order() {
        let registry = Registry::default();
        assert_eq!(registry.view().devices, None);
        let apple = GpuDevice {
            id: "apple-gpu".into(),
            backends: vec![GpuBackend::Metal],
            name: "Apple M4 Max".into(),
            total_bytes: Some(96 * GIB),
            available_bytes: None,
            unified: true,
        };
        registry.lock().devices = Some(vec![
            radeon("pci:0000:03:00.0"),
            apple,
            radeon("pci:0000:01:00.0"),
        ]);

        let devices = registry.view().devices.unwrap();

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
