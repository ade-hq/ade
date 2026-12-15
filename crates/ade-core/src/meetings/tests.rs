use super::*;

fn speaker(id: &str, name: &str) -> Speaker {
    Speaker {
        member_id: id.into(),
        name: name.into(),
    }
}

fn track(path: &str, member: Option<&str>) -> Input {
    Input {
        path: path.into(),
        member_id: member.map(str::to_owned),
    }
}

#[test]
fn import_requires_consent_and_unambiguous_project_tracks() {
    let roster = [speaker("alex", "Alex"), speaker("sam", "Sam")];
    let mut import = Import {
        consent: false,
        tracks: vec![track("/first.wav", None)],
    };
    assert!(!import.consent);
    assert_eq!(import.tracks[0].path, "/first.wav");
    assert_eq!(import.tracks[0].member_id, None);
    assert!(validate_import(&import, &roster).is_err());

    import.consent = true;
    assert_eq!(validate_import(&import, &roster).unwrap(), vec![None]);
    import.tracks.push(track("/second.wav", None));
    assert!(validate_import(&import, &roster).is_err());

    import.tracks = vec![
        track("/first.wav", Some("alex")),
        track("/second.wav", Some("other-project")),
    ];
    assert!(validate_import(&import, &roster).is_err());
    import.tracks[1].member_id = Some("alex".into());
    assert!(validate_import(&import, &roster).is_err());
    import.tracks[1] = track("/first.wav", Some("sam"));
    assert!(validate_import(&import, &roster).is_err());
    import.tracks[1].path = "/second.wav".into();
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
