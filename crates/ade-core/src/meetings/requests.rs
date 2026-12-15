use serde::Serialize;
use serde_json::json;

use super::{Meeting, Refusal, Segment, Speaker};
use crate::{
    ipc::{error, internal, object},
    supervisor::Service,
    wire::{
        JsonObject,
        common::{Error, ErrorCode},
        projects::ProjectOrigin,
        requests::Request,
    },
};

#[derive(Serialize)]
pub(super) struct List {
    pub(super) meetings: Vec<Meeting>,
    pub(super) roster: Vec<Speaker>,
    pub(super) supported: bool,
    pub(super) importing: bool,
    pub(super) download_bytes: u64,
}

#[derive(Serialize)]
pub(super) struct View {
    pub(super) meeting: Meeting,
    pub(super) segments: Vec<Segment>,
    pub(super) next_offset: Option<usize>,
}

impl Service {
    // The dispatcher permits only the local owner peer before calling this.
    pub(crate) fn dispatch_meeting(
        &self,
        request: &Request,
    ) -> Result<JsonObject, Error<ErrorCode>> {
        let (project, need_roster) = match request {
            Request::MeetingList(call) => (&call.args.project_id, true),
            Request::MeetingImport(call) => (&call.args.project_id, true),
            Request::MeetingGet(call) | Request::MeetingCancel(call) => {
                (&call.args.project_id, false)
            }
            Request::MeetingDelete(call) => (&call.args.project_id, false),
            _ => return Err(internal()),
        };
        let store = self.store_handle().ok_or_else(internal)?;
        let roster = {
            let store = store.lock().expect("store poisoned");
            if !store
                .project(project)
                .map_err(|_| internal())?
                .is_some_and(|row| row.removed_at.is_none() && row.origin != ProjectOrigin::Sandbox)
            {
                return Err(Refusal::Missing.into());
            }
            if need_roster {
                store
                    .roles(Some(project), false)
                    .map_err(|_| internal())?
                    .into_iter()
                    .map(|role| Speaker {
                        member_id: role.id,
                        name: role.title,
                    })
                    .collect()
            } else {
                Vec::new()
            }
        };
        Ok(match request {
            Request::MeetingList(call) => {
                object(self.meetings.list(&call.args.project_id, roster)?)
            }
            Request::MeetingImport(call) => {
                let runtime = self.runtime_handle.get().ok_or_else(internal)?;
                object(json!({"meeting": self.meetings.start(runtime, &call.args, &roster)?}))
            }
            Request::MeetingGet(call) => object(self.meetings.view(&call.args)?),
            Request::MeetingCancel(call) => {
                self.meetings.cancel(&call.args)?;
                object(json!({}))
            }
            Request::MeetingDelete(call) => {
                self.meetings.delete(&call.args)?;
                object(json!({}))
            }
            _ => return Err(internal()),
        })
    }
}

impl From<Refusal> for Error<ErrorCode> {
    fn from(refusal: Refusal) -> Self {
        let (code, message, reason) = match refusal {
            Refusal::Invalid(reason) => (
                ErrorCode::InvalidArgument,
                "Check the meeting import fields",
                reason,
            ),
            Refusal::Busy => (
                ErrorCode::Conflict,
                "Another meeting import is in progress",
                "busy",
            ),
            Refusal::Missing => (
                ErrorCode::NotFound,
                "The project or meeting is unavailable",
                "missing",
            ),
            Refusal::Storage => (
                ErrorCode::OsError,
                "Could not access private meeting storage",
                "storage",
            ),
            Refusal::Full => (
                ErrorCode::Conflict,
                "This project has reached its meeting limit",
                "full",
            ),
            Refusal::Unsupported => (
                ErrorCode::Unsupported,
                "Local transcription is unavailable on this host",
                "unsupported",
            ),
        };
        error(code, message, false, json!({"reason": reason}))
    }
}
