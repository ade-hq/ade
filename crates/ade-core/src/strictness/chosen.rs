//! `strictness.get` and `strictness.set`: the steps the person chose (strictness.md 2 and 4).

use serde_json::json;

use super::{
    in_force::{held_values, named, values},
    makers,
};
use crate::{
    ipc::{Caller, error, internal},
    store::{Millis, Store, StoreError},
    supervisor::timestamp,
    tasks::{self, TaskFault, denied, record},
    wire::{
        common::ErrorCode,
        strictness::{
            SET_OP, Strictness, StrictnessGetResult, StrictnessPlace, StrictnessReview,
            StrictnessSetArgs, StrictnessStep, StrictnessValues,
        },
        tasks::TaskActor,
    },
};

pub(crate) fn get(store: &Store, project: &str) -> Result<StrictnessGetResult, StoreError> {
    let makers = makers(store, project)?;
    let own = store.project_strictness(project)?;
    let branches = store.strict_branches(project)?;
    let held = (own.into_iter().map(|held| (None, held)))
        .chain((branches.into_iter()).map(|(branch, held)| (Some(branch), held)));
    let places = held
        .map(|(branch, strictness)| {
            let review = held_values(&strictness)?.review;
            Ok(StrictnessPlace {
                branch,
                one_maker: review >= StrictnessReview::Vendor && makers.len() < 2,
                strictness,
            })
        })
        .collect::<Result<_, StoreError>>()?;
    Ok(StrictnessGetResult {
        places,
        makers: makers.into_iter().collect(),
    })
}

/// What the place holds after the call. None: the person took its step away.
pub(crate) fn set(
    store: &Store,
    caller: &Caller,
    args: &StrictnessSetArgs,
    at: Millis,
) -> Result<Option<Strictness>, TaskFault> {
    if !matches!(caller, Caller::Owner) {
        return Err(denied(caller, SET_OP, "owner_only"));
    }
    tasks::project(store, caller, SET_OP, &args.project_id)?;
    let Some(step) = args.step else {
        return Ok(None);
    };
    let values = values(step)
        .or(args.own)
        .ok_or_else(|| tasks::invalid("/args/own", "Name the five values of this step"))?;
    chosen(store, &args.project_id, values, record::actor(caller)?, at).map(Some)
}

/// A step with these values, or why the project cannot hold it now.
fn chosen(
    store: &Store,
    project: &str,
    values: StrictnessValues,
    by: TaskActor,
    at: Millis,
) -> Result<Strictness, TaskFault> {
    if values.review == StrictnessReview::Several {
        return Err(error(
            ErrorCode::Unsupported,
            "A step with two separate reviews is not available yet",
            false,
            json!({"what": "two_reviews"}),
        ));
    }
    if values.review == StrictnessReview::Vendor {
        let makers = makers(store, project).map_err(|_| internal())?;
        if makers.len() < 2 {
            return Err(error(
                ErrorCode::Conflict,
                "This step needs models of two makers",
                false,
                json!({"reason": "one_maker", "makers": makers}),
            ));
        }
    }
    let step = named(&values);
    Ok(Strictness {
        step,
        own: (step == StrictnessStep::Own).then_some(values),
        by,
        at: timestamp(at),
    })
}
