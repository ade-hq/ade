import { CoreError } from "../ipc/client";
import { strings } from "../strings";

const text = strings.meetings;

export function meetingError(cause: unknown): string {
  if (cause === "track_count") return text.refusal.track_count;
  if (cause instanceof CoreError) {
    const reason = cause.payload.details.reason;
    switch (reason) {
      case "title":
      case "date":
      case "consent":
      case "track_count":
      case "audio_path":
      case "roster":
      case "transcript_unavailable":
      case "speaker_name":
      case "speaker_track":
      case "segment_text":
      case "segment_index":
      case "busy":
      case "missing":
      case "storage":
      case "full":
      case "unsupported":
        return text.refusal[reason];
    }
    if (cause.code === "unknown_op") return text.updateCore;
  }
  return text.requestFailed;
}
