use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
    sync::{Arc, Weak},
    time::Duration,
};

use ade_platform::{
    CpuCounters, PlatformError, ProcessCounters, ProcessSample, ProcessTicks, ProjectMemorySample,
    RecordedTree,
};

use super::Service;
use crate::{
    store::{ProjectRecord, TerminalRecord},
    wire::{
        agents::AccountClient,
        common::Topic,
        events::SubscriptionData,
        telemetry::{
            LoadAgent, LoadAttribution, MachineLoad, MachineRamAttribution, ProcessLoad,
            ProjectLoad, TerminalLoad,
        },
    },
};

const PERIOD: Duration = Duration::from_secs(5);

pub(super) async fn sample(service: Weak<Service>) {
    let mut ticks = tokio::time::interval(PERIOD);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut previous: Option<CpuCounters> = None;
    let mut previous_processes: Option<ProcessTicks> = None;
    loop {
        ticks.tick().await;
        let Some(service) = service.upgrade() else {
            return;
        };
        if !service.hub.has_subscribers(Topic::Machine) {
            previous = None;
            previous_processes = None;
            service.publish_load(MachineLoad::Sampling);
            continue;
        }
        let read_service = Arc::clone(&service);
        let before = previous_processes.take();
        let had_processes = before.is_some();
        let result = tokio::task::spawn_blocking(move || {
            let source = &read_service.platform.machine_load;
            let machine = source.read(read_service.projects_root().as_path())?;
            let processes = ProcessRoster::read(&read_service).and_then(|roster| {
                let boot = read_service.platform.processes.boot_id();
                source
                    .read_project_processes(
                        &boot,
                        &roster.trees,
                        &roster.project_trees(),
                        before.as_ref(),
                    )
                    .ok()
                    .map(|sample| (roster, sample))
            });
            Ok((machine, processes))
        })
        .await;
        let sample = match result {
            Ok(Ok((sample, processes))) => {
                let cpu_percent = previous
                    .as_ref()
                    .and_then(|before| sample.cpu.percent_since(before));
                let total_ticks = previous
                    .as_ref()
                    .and_then(|before| sample.cpu.total.checked_sub(before.total))
                    .filter(|&ticks| ticks > 0 && cpu_percent.is_some() && had_processes);
                let attribution = processes.map(|(roster, processes)| {
                    let (attribution, ticks) =
                        roster.finish(processes, total_ticks, sample.ram_used_bytes);
                    previous_processes = Some(ticks);
                    attribution
                });
                previous = Some(sample.cpu);
                MachineLoad::Ready {
                    cpu_percent,
                    ram_used_bytes: sample.ram_used_bytes,
                    ram_total_bytes: sample.ram_total_bytes,
                    disk_available_bytes: sample.disk_available_bytes,
                    disk_total_bytes: sample.disk_total_bytes,
                    load_1m_hundredths: sample.load_1m_hundredths,
                    attribution,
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

struct ProcessRoster {
    projects: Vec<ProjectRecord>,
    terminals: Vec<TerminalRecord>,
    trees: Vec<RecordedTree>,
}

impl ProcessRoster {
    fn read(service: &Service) -> Option<Self> {
        let store = service.store_handle()?;
        let store = store.lock().expect("store poisoned");
        let projects = store.projects(false).ok()?;
        let mut trees = Vec::new();
        let mut terminals = Vec::new();
        for generation in store.generations_for_load().ok()? {
            if let Some(tree) = generation.tree
                && let Some(mut terminal) = store.terminal(&generation.terminal_id).ok()?
            {
                if let Some(title) = &terminal.title_user
                    && crate::role_titles::alias(title).is_some()
                    && let Some(shown) = store.legacy_tab_title(&terminal.id, title).ok().flatten()
                {
                    terminal.title_user = Some(shown);
                }
                trees.push(tree);
                terminals.push(terminal);
            }
        }
        Some(Self {
            projects,
            terminals,
            trees,
        })
    }

    fn project_trees(&self) -> Vec<bool> {
        let known: HashSet<_> = self
            .projects
            .iter()
            .map(|project| project.id.as_str())
            .collect();
        self.terminals
            .iter()
            .map(|terminal| {
                terminal
                    .project_id
                    .as_deref()
                    .is_some_and(|id| known.contains(id))
            })
            .collect()
    }

    fn finish(
        self,
        sample: ProcessSample,
        total_ticks: Option<u64>,
        ram_used_bytes: u64,
    ) -> (LoadAttribution, ProcessTicks) {
        let ram_attribution = ram_attribution(
            self.projects.iter().map(|project| project.id.as_str()),
            self.terminals.iter().map(|row| row.project_id.as_deref()),
            self.trees.len(),
            &sample,
            ram_used_bytes,
        );
        let mut projects: BTreeMap<_, _> = self
            .projects
            .into_iter()
            .map(|project| {
                (
                    project.id,
                    (project.name, ProcessCounters::default(), Vec::new()),
                )
            })
            .collect();
        let mut terminals = BTreeMap::new();
        let mut unassigned = ProcessCounters::default();
        for (terminal, counters) in self.terminals.into_iter().zip(sample.trees) {
            if counters.count > 0 {
                terminals
                    .entry(terminal.id.clone())
                    .or_insert_with(|| (terminal, ProcessCounters::default()))
                    .1 += counters;
            }
        }
        let to_load = |counters: &ProcessCounters| ProcessLoad {
            cpu_hundredths: total_ticks.map(|total| {
                (u128::from(counters.cpu_ticks) * 10_000 / u128::from(total)).min(10_000) as u16
            }),
            rss_bytes: counters.rss_bytes,
        };
        for (terminal_id, (terminal, counters)) in terminals {
            let Some((_, total, rows)) = terminal
                .project_id
                .as_ref()
                .and_then(|id| projects.get_mut(id))
            else {
                unassigned += counters;
                continue;
            };
            rows.push(TerminalLoad {
                terminal_id,
                position: terminal.position,
                title: terminal.title_user,
                agent: launch_agent(&terminal.shell.program),
                load: to_load(&counters),
            });
            *total += counters;
        }
        (
            LoadAttribution {
                projects: projects
                    .into_iter()
                    .map(|(project_id, (name, total, terminals))| ProjectLoad {
                        project_id,
                        name,
                        load: to_load(&total),
                        terminals,
                    })
                    .collect(),
                unassigned: to_load(&unassigned),
                adehq: Some(to_load(&sample.adehq)),
                other: to_load(&sample.other),
                ram_attribution,
            },
            sample.ticks,
        )
    }
}

fn ram_attribution<'a>(
    projects: impl Iterator<Item = &'a str>,
    tree_projects: impl ExactSizeIterator<Item = Option<&'a str>>,
    tree_count: usize,
    sample: &ProcessSample,
    ram_used_bytes: u64,
) -> Option<MachineRamAttribution> {
    if sample.trees.len() != tree_count || tree_projects.len() != tree_count {
        return None;
    }
    let proportional = match &sample.project_memory {
        ProjectMemorySample::Resident => None,
        ProjectMemorySample::Proportional(bytes) if bytes.len() == tree_count => Some(bytes),
        _ => return None,
    };
    let mut projects: BTreeMap<_, u64> = projects.map(|id| (id.to_owned(), 0)).collect();
    let mut unassigned = 0_u64;
    for (index, (project, counters)) in tree_projects.zip(&sample.trees).enumerate() {
        let bytes = proportional.map_or(counters.rss_bytes, |rows| rows[index]);
        let bucket = project
            .and_then(|id| projects.get_mut(id))
            .unwrap_or(&mut unassigned);
        *bucket = bucket.checked_add(bytes)?;
    }
    let adehq_bytes = proportional.is_none().then_some(sample.adehq.rss_bytes);
    let unassigned_bytes = proportional.is_none().then_some(unassigned);
    let owned = projects
        .values()
        .copied()
        .chain(adehq_bytes)
        .chain(unassigned_bytes)
        .try_fold(0_u64, u64::checked_add)?;
    (owned <= ram_used_bytes).then_some(MachineRamAttribution {
        projects,
        adehq_bytes,
        unassigned_bytes,
    })
}

fn launch_agent(program: &str) -> Option<LoadAgent> {
    match AccountClient::from_program(Path::new(program))? {
        AccountClient::ClaudeCode => Some(LoadAgent::Claude),
        AccountClient::Codex => Some(LoadAgent::Codex),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn estimate(
        project_memory: ProjectMemorySample,
        observed_trees: usize,
        total: u64,
    ) -> Option<MachineRamAttribution> {
        let sample = ProcessSample {
            ticks: ProcessTicks::new(),
            trees: (0..observed_trees)
                .map(|_| ProcessCounters {
                    rss_bytes: 60,
                    ..ProcessCounters::default()
                })
                .collect(),
            adehq: ProcessCounters::default(),
            other: ProcessCounters::default(),
            project_memory,
        };
        ram_attribution(
            ["first", "second"].into_iter(),
            [Some("first"), Some("second")].into_iter(),
            2,
            &sample,
            total,
        )
    }

    #[test]
    fn missing_project_ram_is_unavailable() {
        assert!(estimate(ProjectMemorySample::Unavailable, 2, 100).is_none());
    }

    #[test]
    fn owned_ram_above_machine_used_ram_is_unavailable() {
        assert!(estimate(ProjectMemorySample::Resident, 2, 100).is_none());
        assert!(estimate(ProjectMemorySample::Proportional(vec![60, 45]), 2, 100).is_none());
        let estimate = estimate(ProjectMemorySample::Proportional(vec![60, 40]), 2, 100).unwrap();
        assert_eq!(
            estimate.projects,
            BTreeMap::from([("first".into(), 60), ("second".into(), 40)])
        );
    }

    #[test]
    fn partial_project_ram_samples_do_not_turn_missing_rows_into_zeroes() {
        for count in [1, 3] {
            assert!(estimate(ProjectMemorySample::Resident, count, 200).is_none());
            assert!(estimate(ProjectMemorySample::Proportional(vec![40; count]), 2, 200).is_none());
        }
    }
}

impl Service {
    fn publish_load(&self, sample: MachineLoad) {
        let mut current = self.machine_load.lock().expect("machine load poisoned");
        if *current != sample {
            *current = sample.clone();
            if self.hub.has_subscribers(Topic::Machine) {
                self.hub
                    .publish(SubscriptionData::MachineLoadUpdated(sample), None);
            }
        }
    }
}
