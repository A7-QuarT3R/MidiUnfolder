use midi_unfolder::core::midi::MidiSong;

const SAMPLE: &[u8] = include_bytes!("fixtures/meter-pedal.mid");

// Hand-encoded tracks also exercise running status and the reader's original bytemap.
fn smf(format: u16, division: u16, tracks: &[&[u8]]) -> Vec<u8> {
    let mut file = b"MThd\0\0\0\x06".to_vec();
    file.extend(format.to_be_bytes());
    file.extend((tracks.len() as u16).to_be_bytes());
    file.extend(division.to_be_bytes());
    for data in tracks {
        file.extend(b"MTrk");
        file.extend((data.len() as u32).to_be_bytes());
        file.extend(*data);
    }
    file
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-10, "{a} vs {b}");
}

#[test]
fn reference_score_maps_counts_logs_sustain_and_random_seeks() {
    let song = MidiSong::parse(SAMPLE, true).unwrap();
    assert_eq!(song.format, 1);
    assert_eq!(
        (song.notes.len(), song.events.len(), song.tracks.len()),
        (20, 55, 3)
    );
    assert!(!song.tracks[0].is_effective());
    assert_eq!(song.tracks[1].name, "Piano");
    assert_eq!(song.pitch_range, Some((47, 67)));
    assert_eq!(
        MidiSong::parse(SAMPLE, false).unwrap().pitch_range,
        Some((36, 67))
    );
    close(song.duration_sec, 5.0);
    assert_eq!(song.timing.sec_to_bbt(3.2), (3, 1, 0));
    assert_eq!(song.chord_at(3.4, 0).primary, "Fadd9");
    assert_eq!(song.chord_at(2.4, 0).primary, "Dm9");
    assert_eq!(song.chord_at(0.6, 0).primary, "C"); // Keys up, pedal still down.
    assert_eq!(song.chord_at(1.1, 0).primary, "G7/B");
    assert!(song.chord_at(0.75, 0).primary.is_empty());
    let before = song.progress_at(-0.1);
    assert_eq!((before.notes.played, before.events.played), (0, 0));
    let at_zero = song.progress_at(0.0);
    assert_eq!((at_zero.notes.played, at_zero.events.played), (4, 10));
    let end = song.progress_at(5.0);
    close(end.notes.percent(), 100.0);
    close(end.events.percent(), 100.0);
    let logs: Vec<_> = song.recent_events(1, 0.3, 2).map(|e| e.label()).collect();
    assert_eq!(logs, ["Note: G4 Vel: 90", "CC: 64 Val: 127"]);
    assert_eq!(song.recent_events(0, 3.0, 4).count(), 0);
    assert_eq!(song.recent_events(999, 3.0, 4).count(), 0);
    assert_eq!(song.notes_starting_in(0.0, 1.0).len(), 4);
    assert!(song.notes_starting_in(3.0, 2.0).is_empty());
}

#[test]
fn overlapping_keys_pair_fifo_and_share_pedal_only_on_same_port_and_channel() {
    let control = [
        0, 255, 33, 1, 1, 2, 176, 64, 64, 8, 176, 64, 63, 0, 255, 47, 0,
    ];
    let piano = [
        0, 255, 33, 1, 1, 0, 144, 60, 91, 1, 60, 44, 4, 60, 0, 1, 128, 60, 0, 6, 255, 47, 0,
    ];
    let other = [
        0, 255, 33, 1, 2, 0, 144, 60, 55, 5, 128, 60, 0, 0, 255, 47, 0,
    ];
    let other_channel = [
        0, 255, 33, 1, 1, 0, 145, 60, 72, 5, 129, 60, 0, 0, 255, 47, 0,
    ];
    let song = MidiSong::parse(
        &smf(1, 100, &[&control, &piano, &other, &other_channel]),
        true,
    )
    .unwrap();
    let notes: Vec<_> = song.notes.iter().filter(|n| n.track == 1).collect();
    assert_eq!((notes[0].velocity, notes[1].velocity), (91, 44));
    for (n, release) in notes.iter().zip([5, 6]) {
        close(n.end_sec, song.timing.tick_to_sec(release));
        close(n.end_beat, release as f64 / 100.0);
        close(n.sustained_end_sec, 0.05);
    }
    close(notes[1].start_beat, 0.01);
    for n in song.notes.iter().filter(|n| n.track > 1) {
        close(n.sustained_end_sec, 0.025);
    }
    let running = song
        .events
        .iter()
        .find(|e| e.track == 1 && e.tick == 1)
        .unwrap();
    assert_eq!(&*running.bytes, &[60, 44]);
    assert_eq!(running.label(), "Note: C4 Vel: 44");
    for (i, n) in song.notes.iter().enumerate() {
        assert_eq!(n.id, i);
    }
}

#[test]
fn tracks_can_share_a_channel_or_supply_a_cross_track_note_off() {
    let long = [0, 144, 64, 80, 0, 144, 67, 80, 8, 128, 64, 0, 0, 255, 47, 0];
    let short = [2, 144, 64, 90, 2, 128, 64, 0, 2, 128, 67, 0, 0, 255, 47, 0];
    let song = MidiSong::parse(&smf(1, 100, &[&long, &short]), true).unwrap();
    for (note, tick) in song.notes.iter().zip([8, 6, 4]) {
        close(note.end_sec, song.timing.tick_to_sec(tick));
    }
}

#[test]
fn unterminated_keys_pedals_unmatched_off_and_non_channel_payloads() {
    let control = [20, 255, 47, 0];
    let music = [
        0, 128, 89, 0, 0, 176, 64, 127, 0, 144, 72, 80, 0, 144, 60, 80, 2, 128, 72, 0, 1, 240, 3,
        126, 0, 247, 0, 255, 127, 2, 65, 66, 0, 255, 47, 0,
    ];
    let song = MidiSong::parse(&smf(1, 100, &[&control, &music]), true).unwrap();
    close(song.notes[0].end_sec, 0.01);
    close(song.notes[1].end_sec, 0.1);
    for n in &song.notes {
        close(n.sustained_end_sec, 0.1);
    }
    assert!(
        song.events
            .iter()
            .any(|e| *e.bytes == [240, 3, 126, 0, 247])
    );
    assert!(
        song.events
            .iter()
            .any(|e| *e.bytes == [255, 127, 2, 65, 66])
    );
}

#[test]
fn channel_mode_messages_distinguish_key_release_and_sound_cutoff() {
    let data = [
        0, 176, 64, 127, 0, 144, 60, 80, 2, 176, 123, 0, 2, 176, 121, 0, 0, 176, 64, 64, 0, 144,
        64, 60, 1, 128, 64, 0, 0, 144, 67, 60, 2, 176, 120, 0, 3, 255, 47, 0,
    ];
    let song = MidiSong::parse(&smf(0, 100, &[&data]), true).unwrap();
    for (n, (key, sound)) in song.notes.iter().zip([(2, 4), (5, 7), (7, 7)]) {
        close(n.end_sec, song.timing.tick_to_sec(key));
        close(n.sustained_end_sec, song.timing.tick_to_sec(sound));
    }
}

#[test]
fn lookback_collects_arpeggios_uses_live_bass_and_never_reads_future_notes() {
    let data = [
        0, 153, 24, 127, 0, 144, 60, 90, 4, 128, 60, 0, 2, 144, 64, 90, 6, 128, 64, 0, 2, 144, 67,
        90, 8, 128, 67, 0, 30, 137, 24, 0, 0, 255, 47, 0,
    ];
    let song = MidiSong::parse(&smf(0, 100, &[&data]), false).unwrap();
    assert_eq!(song.chord_at(0.001, 100).primary, "C");
    assert_eq!(song.chord_at(0.08, 0).primary, "G");
    assert_eq!(song.chord_at(0.08, 100).primary, "C/G");
    assert!(song.chord_at(0.22, 100).primary.is_empty());
    assert_eq!(song.pitch_range, Some((24, 67)));
}

#[test]
fn tempo_and_meter_events_are_read_from_every_track() {
    let a = [
        0, 255, 81, 3, 7, 161, 32, 10, 255, 81, 3, 9, 39, 192, 0, 255, 47, 0,
    ];
    let b = [
        10, 255, 81, 3, 15, 66, 64, 0, 255, 88, 4, 3, 3, 24, 8, 20, 255, 47, 0,
    ];
    let song = MidiSong::parse(&smf(1, 100, &[&a, &b]), true).unwrap();
    close(song.timing.tick_to_sec(30), 0.25);
    assert_eq!(
        song.timing.sec_to_bbt(song.timing.tick_to_sec(10)),
        (2, 1, 0)
    );
    assert_eq!(song.timing.meter_at_sec(0.1).denominator, 8);
    assert_eq!(song.events.iter().filter(|e| e.tick == 10).count(), 4);
}

#[test]
fn empty_percussion_only_smpte_and_malformed_files() {
    let empty = [0, 255, 47, 0];
    let song = MidiSong::parse(&smf(0, 0xe728, &[&empty]), true).unwrap();
    assert_eq!(song.pitch_range, None);
    close(song.progress_at(0.0).notes.percent(), 0.0);
    assert!(song.chord_at(0.0, 100).primary.is_empty());
    let drums = [0, 153, 40, 80, 5, 137, 40, 0, 0, 255, 47, 0];
    assert_eq!(
        MidiSong::parse(&smf(0, 100, &[&drums]), true)
            .unwrap()
            .pitch_range,
        None
    );
    assert!(MidiSong::parse(b"truncated", true).is_err());
    assert!(MidiSong::parse(&smf(2, 100, &[&empty]), true).is_err());
    assert!(MidiSong::parse(&smf(0, 0, &[&empty]), true).is_err());
}

#[test]
fn dense_file_supports_random_access_while_a_long_bass_keeps_sounding() {
    let mut data = vec![0, 144, 36, 80];
    for _ in 0..15_000 {
        data.extend([1, 144, 72, 95, 1, 128, 72, 0]);
    }
    data.extend([1, 128, 36, 0, 0, 255, 47, 0]);
    let song = MidiSong::parse(&smf(0, 480, &[&data]), true).unwrap();
    assert_eq!(song.notes.len(), 15_001);
    for tick in [29_999, 3, 14_999, 1, 27_501] {
        let sec = song.timing.tick_to_sec(tick);
        assert_eq!(
            song.progress_at(sec).notes.played,
            (tick.div_ceil(2) + 1) as usize
        );
        assert_eq!(song.chord_at(sec, 0).primary, "C");
        assert_eq!(
            song.notes_starting_in(sec, song.timing.tick_to_sec(tick + 1))
                .len(),
            1
        );
    }
}

#[test]
fn bpm_override_scales_duration_and_tempos() {
    let default_song = MidiSong::parse(SAMPLE, true).unwrap();
    close(default_song.duration_sec, 5.0);

    // SAMPLE base tempo is 120 BPM. Overriding to 60 BPM doubles the duration to 10.0s.
    let slow_song = MidiSong::parse_with_bpm(SAMPLE, true, Some(60.0)).unwrap();
    close(slow_song.duration_sec, 10.0);

    // Overriding to 240 BPM halves the duration to 2.5s.
    let fast_song = MidiSong::parse_with_bpm(SAMPLE, true, Some(240.0)).unwrap();
    close(fast_song.duration_sec, 2.5);
}
