//! Last-close samples and model credit (tasks.md 8.2).

use std::collections::{BTreeMap, BTreeSet};

use super::{Fail, spend};
use crate::{
    store::{ClosedUsageTask, Store, TaskModelEvidence},
    wire::{
        accounts::AccountClient,
        tasks::TaskKind,
        usage::{
            UsageIntake, UsageModelOutcomes, UsageModelRow, UsageModelsArgs, UsageModelsResult,
            UsageOutcomesAvailable, UsageOutcomesAvailableState, UsageTaskKindMeasures,
            UsageTaskMeasures, UsageTaskRating,
        },
    },
};

const MIN_TASKS: u64 = 10;
const MIN_COVERAGE_PERCENT: u64 = 80;

type Model = (AccountClient, String);
type Launch = (AccountClient, Option<String>);

#[derive(Default)]
struct Evidence {
    launches: BTreeSet<Option<Launch>>,
    tokens: BTreeMap<Option<Model>, u128>,
}

enum Credit {
    Model(Model),
    Mixed,
    Unattributed,
}

impl Evidence {
    fn add(&mut self, row: TaskModelEvidence) {
        let name = row.model.filter(|name| !name.is_empty());
        if let Some(tokens) = row.counted_tokens {
            *self.tokens.entry(row.client.zip(name)).or_default() += tokens;
        } else {
            self.launches
                .insert(row.client.map(|client| (client, name)));
        }
    }

    fn credit(self) -> (Credit, Option<u128>) {
        if self.tokens.is_empty() {
            let multiple = self.launches.len() > 1;
            let known = self
                .launches
                .into_iter()
                .flatten()
                .find_map(|(client, name)| name.map(|name| (client, name)));
            let credit = match known {
                None => Credit::Unattributed,
                Some(_) if multiple => Credit::Mixed,
                Some(model) => Credit::Model(model),
            };
            return (credit, None);
        }
        let total = self.tokens.values().sum::<u128>();
        let mut known = false;
        for (model, tokens) in self.tokens {
            if let Some(model) = model {
                known = true;
                if total != 0 && tokens * 100 >= total * 90 {
                    let credit = if self.launches.iter().flatten().any(|(client, name)| {
                        *client != model.0
                            || (spend::intake(*client) == UsageIntake::NotBuilt
                                && name.as_ref().is_some_and(|name| name != &model.1))
                    }) {
                        Credit::Mixed
                    } else {
                        Credit::Model(model)
                    };
                    return (credit, Some(total));
                }
            }
        }
        (
            if known {
                Credit::Mixed
            } else {
                Credit::Unattributed
            },
            Some(total),
        )
    }
}

#[derive(Default)]
struct Sample {
    closed: u64,
    passed: u64,
    sent_back: u64,
    reopened: u64,
    regressions: u64,
    with_usage: u64,
    tokens: u128,
}

impl Sample {
    fn add(&mut self, task: &ClosedUsageTask, tokens: Option<u128>) {
        self.closed += 1;
        self.passed += u64::from(task.first_approved == Some(true));
        self.sent_back += u64::from(task.first_approved == Some(false));
        self.reopened += u64::from(task.reopened);
        self.regressions += task.regressions;
        if let Some(tokens) = tokens {
            self.with_usage += 1;
            self.tokens += tokens;
        }
    }

    fn measures(&self) -> UsageTaskMeasures {
        let known = self.passed + self.sent_back;
        let rating = if self.closed < MIN_TASKS {
            UsageTaskRating::TooFew
        } else if known * 100 < self.closed * MIN_COVERAGE_PERCENT {
            UsageTaskRating::LowCoverage
        } else {
            UsageTaskRating::Shown
        };
        UsageTaskMeasures {
            closed: self.closed,
            known_first_review: known,
            passed_first_review: self.passed,
            sent_back: self.sent_back,
            reopened: self.reopened,
            regressions: self.regressions,
            counted_tokens_per_task: self
                .tokens
                .checked_div(u128::from(self.with_usage))
                .map(|mean| mean.min(u128::from(spend::MAX_SAFE)) as u64),
            rating,
        }
    }
}

#[derive(Default)]
struct ModelSample {
    all: Sample,
    kinds: BTreeMap<TaskKind, Sample>,
}

impl ModelSample {
    fn apply(&self, row: &mut UsageModelRow) {
        row.tasks = Some(self.all.measures());
        row.task_kinds = Some(
            self.kinds
                .iter()
                .map(|(&kind, sample)| UsageTaskKindMeasures {
                    kind,
                    measures: sample.measures(),
                })
                .collect(),
        );
    }
}

pub(super) fn add_outcomes(
    store: &Store,
    args: &UsageModelsArgs,
    as_of: i64,
    mut result: UsageModelsResult,
) -> Result<UsageModelsResult<UsageModelOutcomes>, Fail> {
    let (from, to) = spend::period_bounds(args.period, as_of);
    let project = args
        .filter
        .as_ref()
        .map(|filter| filter.project_id.as_str());
    let tasks = store.closed_usage_tasks(from, to, project)?;
    let mut evidence = BTreeMap::<_, Evidence>::new();
    for row in store.task_model_evidence(from, to, project)? {
        evidence.entry(row.task_id.clone()).or_default().add(row);
    }

    let mut samples = BTreeMap::<_, ModelSample>::new();
    let mut outcomes = UsageOutcomesAvailable {
        state: UsageOutcomesAvailableState::Available,
        closed: tasks.len() as u64,
        mixed: 0,
        unattributed: 0,
        min_tasks: MIN_TASKS,
        min_coverage_percent: MIN_COVERAGE_PERCENT,
    };
    for task in tasks {
        let (credit, tokens) = evidence.remove(&task.id).unwrap_or_default().credit();
        match credit {
            Credit::Model(model) => {
                let sample = samples.entry(model).or_default();
                sample.all.add(&task, tokens);
                sample
                    .kinds
                    .entry(task.kind)
                    .or_default()
                    .add(&task, tokens);
            }
            Credit::Mixed => outcomes.mixed += 1,
            Credit::Unattributed => outcomes.unattributed += 1,
        }
    }

    for row in &mut result.models {
        let sample = row
            .model
            .as_ref()
            .and_then(|model| samples.remove(&(row.client, model.clone())))
            .unwrap_or_default();
        sample.apply(row);
    }
    // A launch alone can earn credit even when its client has no usage ledger.
    for ((client, model), sample) in samples {
        let mut row = UsageModelRow {
            client,
            model: Some(model),
            measures: spend::measures(&spend::Acc::default()),
            kinds: Vec::new(),
            tasks: None,
            task_kinds: None,
        };
        sample.apply(&mut row);
        result.models.push(row);
    }
    spend::sort_models(&mut result.models);
    Ok(UsageModelsResult {
        as_of: result.as_of,
        period: result.period,
        from: result.from,
        to: result.to,
        models: result.models,
        local: result.local,
        coverage: result.coverage,
        outcomes: UsageModelOutcomes::Available(outcomes),
        rates: result.rates,
    })
}

#[cfg(test)]
mod tests;
