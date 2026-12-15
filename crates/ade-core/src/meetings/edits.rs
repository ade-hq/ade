use std::{collections::BTreeMap, fs::File, io, path::Path};

use ade_platform::open_regular_nofollow;
use serde::{Deserialize, Serialize};

use super::{MAX_TRANSCRIPT_BYTES, Meetings, Refusal, Segment, Status, TRANSCRIPT, files};
use crate::wire::meetings::{Change, Edit, ReviewedSegment};

pub(super) const FILE: &str = "edits.json";
const MAX_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Edits {
    speakers: BTreeMap<usize, String>,
    segments: BTreeMap<usize, String>,
}

pub(super) fn open(directory: &Path) -> io::Result<Option<File>> {
    match open_regular_nofollow(&directory.join(FILE)) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

impl Edits {
    pub(super) fn read(file: Option<File>) -> io::Result<Self> {
        match file {
            Some(file) => serde_json::from_slice(&files::read_bounded(file, MAX_BYTES)?)
                .map_err(io::Error::other),
            None => Ok(Self::default()),
        }
    }

    pub(super) fn overlay(&self, index: usize, segment: Segment) -> ReviewedSegment {
        ReviewedSegment {
            speaker_name: self.speakers.get(&segment.track).cloned(),
            edited_text: self.segments.get(&index).cloned(),
            original: segment,
        }
    }
}

impl Meetings {
    pub(super) fn edit(&self, request: &Edit) -> Result<(), Refusal> {
        let directory = self.project(&request.project_id).join(&request.meeting_id);
        let _files = self.files.lock().expect("meeting files poisoned");
        let meeting = self.record(&directory)?;
        if meeting.status != Status::Ready || !meeting.transcript_present {
            return Err(Refusal::Invalid("transcript_unavailable"));
        }
        let segments: Vec<Segment> =
            files::read_json(&directory.join(TRANSCRIPT), MAX_TRANSCRIPT_BYTES)?;
        let mut edits = Edits::read(open(&directory)?)?;
        match &request.change {
            Change::Speaker { track, name } => {
                let name =
                    checked_content(name, 160, false).ok_or(Refusal::Invalid("speaker_name"))?;
                if !segments.iter().any(|segment| segment.track == *track) {
                    return Err(Refusal::Invalid("speaker_track"));
                }
                edits.speakers.insert(*track, name.into());
            }
            Change::Segment { index, text } => {
                let text =
                    checked_content(text, 500, true).ok_or(Refusal::Invalid("segment_text"))?;
                let segment = segments
                    .get(*index)
                    .ok_or(Refusal::Invalid("segment_index"))?;
                if segment.text == text {
                    edits.segments.remove(index);
                } else {
                    edits.segments.insert(*index, text.into());
                }
            }
        }
        files::replace_json(&*self.paths, &directory.join(FILE), &edits)?;
        Ok(())
    }
}

fn checked_content(value: &str, max: usize, multiline: bool) -> Option<&str> {
    let text = value.trim();
    (!text.is_empty()
        && text.chars().count() <= max
        && text
            .chars()
            .all(|char| !char.is_control() || multiline && matches!(char, '\n' | '\t')))
    .then_some(text)
}
