# Meetings IPC

The local owner can list, import, read, cancel, edit and delete imported recordings within an existing project. These requests require the owner peer connection to the core. A phone or agent session cannot read or change the storage. The project roster supplies the imported participant names. A mixed file has one speaker label for its entire track.

## Transcript editing

`meeting.get` pages through up to 60 segments in chronological order. A segment's zero-based index is the requested offset plus its position on the page. The order, timestamps, source track, roster identity and machine text are immutable after import. Each segment keeps its original `text` and `speaker`, with optional `edited_text` and `speaker_name` fields for display. The original-text toggle shows the machine text while retaining the speaker names.

`meeting.edit` takes a project ID, a meeting ID and one change. The `speaker` change names a track (0–7) and sets its display name for every segment on that track. The `segment` change names a segment by index (0–11999) and sets its text. A successful response has an empty result. The core accepts edits only for an existing ready transcript, and validates the track or index against that transcript. It trims both fields, requires 1–160 characters for a name and 1–500 for text, and allows line feeds and tabs in text. Repeating the same change is safe. Concurrent writes are serialized and the last save of one field wins.

Edits are stored in a private `edits.json` file beside `transcript.json`, keyed by track and segment index. Existing transcripts open without migration. Saving atomically replaces the overlay and leaves the machine transcript available for review. Deleting a transcript removes its overlay, while deleting its audio keeps both transcript files. Deleting a meeting removes the entire private record. The overlay can be ignored by older readers of the machine transcript.

## Import completion

The Whisper output is read, parsed and removed on a blocking worker, within the job's existing bounds. Final record publication and release of the import slot are serialized with reads and deletes. A read that sees a ready record can be followed immediately by a delete. Shutdown and idle checks use job state without waiting for meeting disk I/O.
