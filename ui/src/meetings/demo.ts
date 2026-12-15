import type { Result } from "../ipc/wire";
import { strings } from "../strings";

/** Granite is the sample project with imported meeting recordings. */
export function hasDemoMeetings(projectId: string): boolean {
  return projectId === "demo-granit";
}

export function demoMeetings(): {
  catalogue: Result<"meeting.list">;
  transcript: Result<"meeting.get">;
} {
  const sample = strings.meetings.sample;
  const speakers = [
    { member_id: "demo-pm", name: sample.pm },
    { member_id: "demo-lead", name: sample.lead },
  ];
  const meeting = {
    id: "demo-daily",
    title: sample.daily,
    date: "2026-12-14T10:00",
    status: "ready",
    source: "participant_tracks",
    track_count: speakers.length,
    keep_audio: true,
    audio_present: true,
    transcript_present: true,
    segment_count: 4,
    failure: null,
  } as const;
  return {
    catalogue: {
      meetings: [
        meeting,
        {
          ...meeting,
          id: "demo-planning",
          title: sample.planning,
          date: "2026-12-11T15:30",
          status: "failed",
          source: "mixed",
          track_count: 1,
          keep_audio: false,
          audio_present: false,
          transcript_present: false,
          segment_count: 0,
          failure: "invalid_audio",
        },
      ],
      supported: true,
      importing: false,
      download_bytes: 0,
      roster: speakers,
    },
    transcript: {
      meeting,
      next_offset: null,
      segments: sample.lines.map((line, index) => ({
        start_ms: index * 5_000,
        end_ms: index * 5_000 + 4_000,
        track: index % 2,
        speaker: speakers[index % 2] ?? null,
        text: line,
      })),
    },
  };
}
