use super::engine::read_segments;
use super::*;
use crate::wire::meetings::Input;

fn speaker(id: &str, name: &str) -> Speaker {
    Speaker {
        member_id: id.into(),
        name: name.into(),
    }
}

fn track(path: &str, member: Option<&str>) -> Input {
    Input {
        path: std::env::temp_dir()
            .join(path)
            .to_string_lossy()
            .into_owned(),
        member_id: member.map(str::to_owned),
    }
}

#[test]
fn import_requires_consent_and_unambiguous_project_tracks() {
    let roster = [speaker("alex", "Alex"), speaker("sam", "Sam")];
    let mut import = Import {
        project_id: "test-project".into(),
        meeting_id: "test-meeting".into(),
        title: "Team daily".into(),
        date: "2026-12-15".into(),
        keep_audio: false,
        consent: false,
        tracks: vec![track("first.wav", None)],
    };
    assert!(validate_import(&import, &roster).is_err());

    import.consent = true;
    assert_eq!(validate_import(&import, &roster).unwrap(), vec![None]);
    import.tracks.push(track("second.wav", None));
    assert!(validate_import(&import, &roster).is_err());

    import.tracks = vec![
        track("first.wav", Some("alex")),
        track("second.wav", Some("other-project")),
    ];
    assert!(validate_import(&import, &roster).is_err());
    import.tracks[1].member_id = Some("alex".into());
    assert!(validate_import(&import, &roster).is_err());
    import.tracks[1] = track("first.wav", Some("sam"));
    assert!(validate_import(&import, &roster).is_err());
    import.tracks[1] = track("second.wav", Some("sam"));
    assert_eq!(
        validate_import(&import, &roster).unwrap(),
        roster.into_iter().map(Some).collect::<Vec<_>>()
    );
}

#[test]
fn per_participant_segments_keep_the_selected_roster_identity() {
    let alex = speaker("alex", "Alex");
    let sam = speaker("sam", "Sam");
    let json = br#"{"transcription":[{"offsets":{"from":100,"to":940},"text":" Update "}]}"#;
    for speaker in [Some(&alex), Some(&sam), None] {
        let segments = read_segments(json, speaker, 1_000).unwrap();
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].speaker.as_ref(), speaker);
        assert_eq!((segments[0].start_ms, segments[0].end_ms), (100, 940));
        assert_eq!(segments[0].text, "Update");
    }
}

#[test]
fn completed_import_deletes_audio_unless_retention_was_selected() {
    for keep in [false, true] {
        let meeting = tempfile::tempdir().unwrap();
        let audio = meeting.path().join("audio");
        std::fs::create_dir(&audio).unwrap();
        let track = audio.join("0.wav");
        let transcript = meeting.path().join("transcript.json");
        std::fs::write(&track, b"recording").unwrap();
        std::fs::write(&transcript, b"transcript").unwrap();

        complete_audio(meeting.path(), keep).unwrap();
        assert_eq!(track.exists(), keep);
        assert_eq!(std::fs::read(&transcript).unwrap(), b"transcript");
        complete_audio(meeting.path(), false).unwrap();
        complete_audio(meeting.path(), false).unwrap();
        assert!(!audio.exists());
        assert!(transcript.exists());
    }
}

#[test]
fn removing_ade_artifacts_leaves_the_original_and_the_other_artifact() {
    let scratch = tempfile::tempdir().unwrap();
    let (platform, _) =
        ade_platform::fake::platform(ade_platform::fake::FakeConfig::new(scratch.path())).unwrap();
    let store = Meetings::new(platform.paths);
    let project = Uuid::now_v7().to_string();
    let id = Uuid::now_v7().to_string();
    let directory = store.project(&project).join(&id);
    let audio = directory.join("audio");
    store.paths.ensure_private_dir(&audio).unwrap();
    let original = scratch.path().join("source.wav");
    fs::write(&original, b"original").unwrap();
    fs::copy(&original, audio.join("0.wav")).unwrap();

    let mut record = Meeting {
        id: id.clone(),
        title: "Example meeting".into(),
        date: "2026-12-15".into(),
        source: Source::Mixed,
        track_count: 1,
        status: Status::Processing,
        keep_audio: true,
        audio_present: false,
        transcript_present: false,
        segment_count: 0,
        failure: None,
    };
    store.finish(&directory, &mut record, &[]).unwrap();
    assert!(audio.join("0.wav").exists());

    let mut remove = Remove {
        project_id: project,
        meeting_id: id,
        target: RemoveTarget::Transcript,
    };
    store.delete(&remove).unwrap();
    assert!(!directory.join(TRANSCRIPT).exists());
    assert!(audio.join("0.wav").exists());
    remove.target = RemoveTarget::Audio;
    store.delete(&remove).unwrap();
    assert!(!audio.exists());
    remove.target = RemoveTarget::Meeting;
    store.delete(&remove).unwrap();
    store.delete(&remove).unwrap();
    assert!(!directory.exists());
    assert_eq!(fs::read(original).unwrap(), b"original");
}

// One Linux GitHub-hosted unit lane runs the real upstream engine and model.
#[cfg(not(feature = "test-loopback"))]
#[tokio::test]
async fn hosted_whisper_import_transcribes_a_public_domain_recording() {
    if std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true")
        || std::env::consts::OS != "linux"
        || std::env::consts::ARCH != "x86_64"
    {
        return;
    }
    let scratch = tempfile::tempdir().unwrap();
    let (platform, _) =
        ade_platform::fake::platform(ade_platform::fake::FakeConfig::new(scratch.path())).unwrap();
    let store = Meetings::new(platform.paths);
    let path = scratch.path().join("sample.wav");
    fs::write(
        &path,
        include_bytes!("../../tests/fixtures/meetings/jfk.wav"),
    )
    .unwrap();
    let member = speaker(&Uuid::now_v7().to_string(), "Sample speaker");
    let import = Import {
        project_id: Uuid::now_v7().to_string(),
        meeting_id: Uuid::now_v7().to_string(),
        title: "Public-domain transcription".into(),
        date: "1961-01-20".into(),
        consent: true,
        keep_audio: false,
        tracks: vec![Input {
            path: path.to_str().unwrap().into(),
            member_id: Some(member.member_id.clone()),
        }],
    };
    let meeting = store
        .start(&Handle::current(), &import, std::slice::from_ref(&member))
        .unwrap();
    assert_eq!(meeting.status, Status::Importing);
    let selection = Selection {
        project_id: import.project_id.clone(),
        meeting_id: meeting.id,
        offset: None,
    };
    let view = tokio::time::timeout(Duration::from_secs(150), async {
        loop {
            let view = store.view(&selection).unwrap();
            if matches!(view.meeting.status, Status::Ready | Status::Failed) {
                break view;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        store.stop();
        panic!("the published Whisper engine missed the hosted smoke deadline");
    });

    assert_eq!(
        view.meeting.status,
        Status::Ready,
        "{:?}",
        view.meeting.failure
    );
    assert!(
        view.segments
            .iter()
            .all(|part| part.original.speaker.as_ref() == Some(&member))
    );
    assert!(
        view.segments
            .iter()
            .any(|part| part.original.text.to_lowercase().contains("country"))
    );
    assert!(!view.meeting.audio_present);
    assert!(
        !store
            .project(&selection.project_id)
            .join(selection.meeting_id)
            .join("audio")
            .exists()
    );
    assert!(path.exists());
}

fn transcript_fixture() -> (
    tempfile::TempDir,
    Meetings,
    Selection,
    Meeting,
    Vec<Segment>,
) {
    let scratch = tempfile::tempdir().unwrap();
    let (platform, _) =
        ade_platform::fake::platform(ade_platform::fake::FakeConfig::new(scratch.path())).unwrap();
    let store = Meetings::new(platform.paths);
    let selection = Selection {
        project_id: Uuid::now_v7().to_string(),
        meeting_id: Uuid::now_v7().to_string(),
        offset: None,
    };
    let record = Meeting {
        id: selection.meeting_id.clone(),
        title: "Team daily".into(),
        date: "2026-12-15".into(),
        source: Source::Mixed,
        track_count: 1,
        status: Status::Processing,
        keep_audio: false,
        audio_present: false,
        transcript_present: false,
        segment_count: 0,
        failure: None,
    };
    let segments = (0..=PAGE)
        .map(|index| Segment {
            track: 0,
            speaker: None,
            start_ms: index as u64 * 1000,
            end_ms: index as u64 * 1000 + 1000,
            text: "Machine text".into(),
        })
        .collect();
    let directory = store
        .project(&selection.project_id)
        .join(&selection.meeting_id);
    store.paths.ensure_private_dir(&directory).unwrap();
    (scratch, store, selection, record, segments)
}

#[test]
fn transcript_view_reads_private_edits_on_every_page() {
    let (_scratch, store, mut selection, mut record, segments) = transcript_fixture();
    let directory = store
        .project(&selection.project_id)
        .join(&selection.meeting_id);
    store.finish(&directory, &mut record, &segments).unwrap();
    let before = fs::read(directory.join(TRANSCRIPT)).unwrap();
    fs::write(
        directory.join("edits.json"),
        br#"{"speakers":{"0":"Ana"},"segments":{"60":"Edited text"}}"#,
    )
    .unwrap();

    let first = serde_json::to_value(store.view(&selection).unwrap()).unwrap();
    assert_eq!(first["segments"][0]["speaker_name"], "Ana");
    assert_eq!(first["segments"][0]["text"], "Machine text");
    assert!(first["segments"][0].get("edited_text").is_none());
    selection.offset = Some(PAGE);
    let second = serde_json::to_value(store.view(&selection).unwrap()).unwrap();
    assert_eq!(second["segments"][0]["speaker_name"], "Ana");
    assert_eq!(second["segments"][0]["text"], "Machine text");
    assert_eq!(second["segments"][0]["edited_text"], "Edited text");
    assert_eq!(fs::read(directory.join(TRANSCRIPT)).unwrap(), before);
}

#[test]
fn settled_import_can_be_deleted_as_soon_as_it_reads_ready() {
    let (_scratch, store, selection, mut record, segments) = transcript_fixture();
    let directory = store
        .project(&selection.project_id)
        .join(&selection.meeting_id);
    let (cancel, signal) = watch::channel(false);
    store.state.lock().unwrap().active = Some(Active {
        directory: directory.clone(),
        cancel: Some(cancel),
    });
    let job = Job::new(signal, Instant::now() + JOB_LIMIT);
    store.settle(&directory, &mut record, Ok(segments), &job);

    assert_eq!(
        store.view(&selection).unwrap().meeting.status,
        Status::Ready
    );
    store
        .delete(&Remove {
            project_id: selection.project_id,
            meeting_id: selection.meeting_id,
            target: RemoveTarget::Meeting,
        })
        .unwrap();
    assert!(!directory.exists());
}

#[test]
fn saving_edits_survives_reopen_and_deleting_transcript_removes_them() {
    use crate::wire::meetings::{Change, Edit};

    let (_scratch, store, mut selection, mut record, segments) = transcript_fixture();
    let directory = store
        .project(&selection.project_id)
        .join(&selection.meeting_id);
    store.finish(&directory, &mut record, &segments).unwrap();
    let before = fs::read(directory.join(TRANSCRIPT)).unwrap();
    let mut request = Edit {
        project_id: selection.project_id.clone(),
        meeting_id: selection.meeting_id.clone(),
        change: Change::Speaker {
            track: 0,
            name: " Ana ".into(),
        },
    };
    store.edit(&request).unwrap();
    request.change = Change::Segment {
        index: PAGE,
        text: " First line\nSecond line ".into(),
    };
    store.edit(&request).unwrap();
    request.change = Change::Segment {
        index: PAGE + 1,
        text: "Outside the transcript".into(),
    };
    assert!(matches!(
        store.edit(&request),
        Err(Refusal::Invalid("segment_index"))
    ));
    request.change = Change::Speaker {
        track: 0,
        name: "   ".into(),
    };
    assert!(matches!(
        store.edit(&request),
        Err(Refusal::Invalid("speaker_name"))
    ));

    let reopened = Meetings::new(store.paths.clone());
    reopened.recover().unwrap();
    let first = reopened.view(&selection).unwrap();
    assert_eq!(first.segments[0].speaker_name.as_deref(), Some("Ana"));
    assert_eq!(first.segments[0].edited_text, None);
    selection.offset = first.next_offset;
    let next = reopened.view(&selection).unwrap();
    assert_eq!(next.segments[0].speaker_name.as_deref(), Some("Ana"));
    assert_eq!(
        next.segments[0].edited_text.as_deref(),
        Some("First line\nSecond line")
    );
    assert_eq!(fs::read(directory.join(TRANSCRIPT)).unwrap(), before);

    let mut removal = Remove {
        project_id: selection.project_id,
        meeting_id: selection.meeting_id,
        target: RemoveTarget::Audio,
    };
    reopened.delete(&removal).unwrap();
    assert!(directory.join(edits::FILE).exists());
    removal.target = RemoveTarget::Transcript;
    reopened.delete(&removal).unwrap();
    assert!(!directory.join(edits::FILE).exists());
    assert!(matches!(
        reopened.edit(&request),
        Err(Refusal::Invalid("transcript_unavailable"))
    ));
}
