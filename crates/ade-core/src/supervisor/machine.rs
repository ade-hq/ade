use std::sync::{Arc, Weak};
use std::time::Duration;

use ade_platform::{CpuCounters, PlatformError};

use super::Service;
use crate::wire::{events::SubscriptionData, telemetry::MachineLoad};

const PERIOD: Duration = Duration::from_secs(5);

pub(super) async fn sample(service: Weak<Service>) {
    let mut ticks = tokio::time::interval(PERIOD);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut previous: Option<CpuCounters> = None;
    loop {
        ticks.tick().await;
        let Some(service) = service.upgrade() else {
            return;
        };
        let read_service = Arc::clone(&service);
        let result = tokio::task::spawn_blocking(move || {
            read_service
                .platform
                .machine_load
                .read(read_service.projects_root.as_path())
        })
        .await;
        let sample = match result {
            Ok(Ok(sample)) => {
                let cpu_percent = previous
                    .as_ref()
                    .and_then(|before| sample.cpu.percent_since(before));
                previous = Some(sample.cpu);
                MachineLoad::Ready {
                    cpu_percent,
                    ram_used_bytes: sample.ram_used_bytes,
                    ram_total_bytes: sample.ram_total_bytes,
                    disk_available_bytes: sample.disk_available_bytes,
                    disk_total_bytes: sample.disk_total_bytes,
                    load_1m_hundredths: sample.load_1m_hundredths,
                }
            }
            Ok(Err(PlatformError::Unsupported { .. })) => {
                service.publish_load(MachineLoad::Unsupported);
                return;
            }
            _ => {
                previous = None;
                MachineLoad::Unavailable
            }
        };
        service.publish_load(sample);
    }
}

impl Service {
    fn publish_load(&self, sample: MachineLoad) {
        let mut current = self.machine_load.lock().expect("machine load poisoned");
        if *current != sample {
            *current = sample;
            self.hub
                .publish(SubscriptionData::MachineLoadUpdated(sample), None);
        }
    }
}
