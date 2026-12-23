use serde_json::{Value, json};

use super::{tracks::*, *};

fn parsed(streams: Value) -> Result<Tracks> {
    parse(json!({"programs": [], "streams": streams, "format": {"duration": "5400.250000"}}).to_string().as_bytes())
}

fn video() -> Value {
    json!({"index": 0, "codec_type": "video", "codec_name": "h264", "width": 1920, "height": 804})
}

fn track(kind: &str, language: &str, title: &str) -> Value {
    let codec = if kind == "audio" { "eac3" } else { "subrip" };
    json!({"codec_type": kind, "codec_name": codec, "channels": 6, "tags": {"language": language, "title": title}})
}

/// The spoken and subtitle languages of a file with these tracks.
fn languages(tracks: &[(&str, &str, &str)], nfo: Option<&str>) -> (String, String) {
    let mut streams = vec![video()];
    streams.extend(tracks.iter().map(|(kind, language, title)| track(kind, language, title)));
    let mut found = parsed(json!(streams)).unwrap();
    if let Some(nfo) = nfo.filter(|_| found.nfo_helps()) {
        found.use_nfo(nfo);
    }
    (found.measured.audio.join(","), found.measured.subtitles.join(","))
}

#[test]
fn speech_and_subtitles() {
    let (a, s) = ("audio", "subtitle");
    for (tracks, audio, subtitles) in [
        // Commentary and audio description are not what the film speaks.
        (vec![(a, "eng", ""), (a, "und", "Dansk"), (a, "ger", "Commentary with the director"), (a, "swe", "Synstolkning")], "en,da", ""),
        (vec![(a, "eng", "English - Director's Cut 5.1"), (a, "dan", "AD")], "en", ""),
        // Only forced Danish subtitles are not Danish subtitles.
        (vec![(s, "dan", "Danish | Forced"), (s, "swe", ""), (s, "eng", "English (SDH)")], "", "sv,en"),
        (vec![(s, "dan", "Fremmedsprog"), (s, "dan", "Signs & Songs"), (s, "nob", "")], "", "no"),
        // The tag, else the title; a title also corrects Matroska's default English.
        (vec![(a, "und", "")], "", ""),
        (vec![(a, "und", "Danish 5.1")], "da", ""),
        (vec![(a, "", "DK")], "da", ""),
        (vec![(a, "xyz", "Original")], "", ""),
        (vec![(a, "", "DD5.1")], "", ""),
        (vec![(a, "eng", "Dansk")], "da", ""),
        (vec![(a, "eng", "English 5.1")], "en", ""),
        (vec![(a, "swe", "Dansk")], "sv", ""),
        (vec![(a, "da-DK", ""), (a, "dan", "")], "da", ""),
    ] {
        assert_eq!(languages(&tracks, None), (audio.into(), subtitles.into()), "{tracks:?}");
    }
}

#[test]
fn the_default_track_comes_first_and_flags_count() {
    let mut swedish = track("audio", "swe", "");
    swedish["codec_name"] = json!("aac");
    swedish["channels"] = json!(2);
    swedish["disposition"] = json!({"default": 1});
    let mut comment = track("audio", "ger", "");
    comment["disposition"] = json!({"comment": 1, "default": 1});
    let mut described = track("audio", "fre", "");
    described["disposition"] = json!({"visual_impaired": 1});
    let mut forced = track("subtitle", "dan", "");
    forced["disposition"] = json!({"forced": 1});
    // A subtitle without a codec cannot be shown, but does not spoil the file.
    let unknown = json!({"codec_type": "subtitle", "tags": {"language": "dan"}});
    let found = parsed(json!([video(), comment, track("audio", "dan", ""), swedish, described, forced, unknown])).unwrap().measured;
    assert_eq!(found.audio, ["sv", "da"]);
    assert_eq!((found.audio_format.as_deref(), found.audio_channels), (Some("aac"), Some(2)));
    assert!(found.subtitles.is_empty());
    assert_eq!((found.width, found.height, found.codec.as_deref()), (1920, 804, Some("h264")));
    assert_eq!(found.duration_seconds, 5400.25);
}

#[test]
fn the_uploads_nfo_names_what_the_file_does_not() {
    let (a, s) = ("audio", "subtitle");
    let report = |sections: &str| format!("General\nComplete name : x.mkv\n\nVideo\nLanguage : German\n\n{sections}");
    let danish = report("║ Audio #1 ║\n║ Language : Danish ║\n\nText #1\nLanguage : Danish\n\nText #2\nLanguage : Spanish (Latin America)");
    let both = report("Audio #1\nLanguage : English\nAudio #2\nLanguage : Danish");
    let partial = report("Audio #1\nLanguage : Danish\nAudio #2\nFormat : AAC LC\n\nText\nFormat : PGS");
    for (tracks, nfo, audio, subtitles) in [
        (vec![(a, "", ""), (s, "", "Track 1")], &danish, "da", "da,es"),
        (vec![(a, "swe", "")], &danish, "sv", ""),
        // A lone default "English" against an NFO with only Danish: unknown.
        (vec![(a, "eng", "")], &danish, "", ""),
        (vec![(a, "eng", "")], &both, "en", ""),
        (vec![(a, "", ""), (s, "eng", ""), (s, "", "")], &partial, "", "en"),
    ] {
        assert_eq!(languages(&tracks, Some(nfo)), (audio.into(), subtitles.into()), "{tracks:?}");
    }
}

#[test]
fn picture() {
    for (codec, transfer, side, want) in [
        ("h264", "bt709", json!([]), (false, false, None)),
        ("hevc", "smpte2084", json!([]), (true, false, None)),
        ("hevc", "arib-std-b67", json!([]), (false, true, None)),
        ("hevc", "smpte2084", json!([{}, {"dv_profile": 8, "dv_bl_signal_compatibility_id": 1}]), (true, false, Some(8))),
        ("hevc", "smpte2084", json!([{"dv_profile": 5, "dv_bl_signal_compatibility_id": 0}]), (false, false, Some(5))),
        // AV1 without a base layer looks just as wrong on an ordinary TV.
        ("av1", "", json!([{"dv_profile": 10, "dv_bl_signal_compatibility_id": 0}]), (false, false, Some(5))),
        ("hevc", "smpte2084", json!([{"dv_profile": 0}]), (true, false, None)),
    ] {
        let stream = json!({"index": 3, "codec_type": "video", "codec_name": codec, "width": 3840, "height": 1600, "color_transfer": transfer, "side_data_list": side});
        let found = parsed(json!([stream])).unwrap();
        assert_eq!((found.measured.hdr10, found.measured.hlg, found.measured.dolby_vision), want, "{codec} {transfer} {side}");
        assert_eq!(found.video_index, 3);
    }
}

#[test]
fn a_poster_is_not_the_film() {
    let poster = json!({"index": 1, "codec_type": "video", "codec_name": "png", "width": 3840, "height": 2160});
    let marked = json!({"index": 1, "codec_type": "video", "codec_name": "mjpeg", "width": 3840, "height": 2160, "disposition": {"attached_pic": 1}});
    for picture in [&poster, &marked] {
        assert_eq!(parsed(json!([video(), picture])).unwrap().measured.width, 1920);
        let error = parsed(json!([picture, track("audio", "dan", "")])).unwrap_err();
        assert!(error.downcast_ref::<Unplayable>().is_some());
    }
    let motion = json!({"codec_type": "video", "codec_name": "mjpeg", "width": 640, "height": 480});
    assert_eq!(parsed(json!([motion])).unwrap().measured.width, 640);
}

#[test]
fn only_a_verdict_on_the_file_is_unplayable() {
    let encrypted = json!({"codec_type": "video", "codec_tag_string": "encv", "width": 1920, "height": 1080});
    let nameless = json!({"codec_type": "video", "codec_tag_string": "unknown", "width": 1920, "height": 1080});
    for (streams, verdict) in [
        (json!([encrypted, track("subtitle", "dan", "")]), true),
        (json!([track("audio", "dan", "")]), true),
        (json!([nameless]), false),
        (json!([video(), {"codec_type": "audio", "channels": 2}]), false),
        (json!([{"codec_type": "video", "codec_name": "h264"}]), false),
        (json!("text"), false),
    ] {
        let error = parsed(streams.clone()).unwrap_err();
        assert_eq!(error.downcast_ref::<Unplayable>().is_some(), verdict, "{streams}");
    }
}

#[test]
fn language_names() {
    for (value, want) in [
        ("da", Some("da")),
        ("dan", Some("da")),
        (" Danish", Some("da")),
        ("DA_dk", Some("da")),
        ("DK", Some("da")),
        ("ENG", Some("en")),
        ("nob", Some("no")),
        ("Bokmål", Some("no")),
        ("deu", Some("de")),
        ("fre", Some("fr")),
        ("pt-BR", Some("pt")),
        ("commentary", None),
        ("und", None),
        ("mul", None),
        ("hd", None),
        ("", None),
    ] {
        assert_eq!(language(value), want, "{value:?}");
    }
    let mut words: Vec<_> = ["da", "sv", "no", "fi", "is", "de"].iter().map(|code| language(code)).collect();
    words.dedup();
    assert_eq!(words.len(), 6);
}

#[test]
fn the_nfo_of_this_video_only() {
    let folder = tempfile::tempdir().unwrap();
    let video = folder.path().join("Show.S01E01.mkv");
    let write = |name: &str, text: &str| std::fs::write(folder.path().join(name), text).unwrap();
    assert_eq!(nfo_beside(&video, true), None);
    write("Show.S01.nfo", "pack");
    assert_eq!(nfo_beside(&video, true).as_deref(), Some("pack"));
    assert_eq!(nfo_beside(&video, false), None, "the category folder holds other uploads");
    write("Show.S01E02.nfo", "two");
    assert_eq!(nfo_beside(&video, true), None, "two are ambiguous");
    write("Show.S01E01.nfo", "own");
    assert_eq!(nfo_beside(&video, true).as_deref(), Some("own"));
}

fn episode(season: u16, episode: u16) -> Target {
    Target { kind: Kind::Series, id: "tt1".into(), season, episode }
}

fn candidate(indexer: &str, guid: &str, size: u64) -> Candidate {
    let release = Release { indexer: indexer.into(), guid: guid.into(), name: "Show.S01.1080p-GRP".into(), size, ..Default::default() };
    Candidate { release, ..Default::default() }
}

fn danish(width: u32) -> Measured {
    Measured { audio: vec!["da".into()], subtitles: vec!["da".into()], width, duration_seconds: 1300.0, ..Default::default() }
}

#[test]
fn one_episode_speaks_for_its_season_and_a_copy_of_the_same_size() {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    let pack = candidate("a", "1", 1_000_000);
    save(&app, &episode(1, 3), &pack.release, &danish(3)).unwrap();
    save(&app, &episode(1, 2), &pack.release, &danish(2)).unwrap();
    let applied = |target: Target, candidate: &Candidate| {
        let mut list = [Candidate::default(), candidate.clone()];
        apply(&app, &target, &mut list);
        assert!(list[0].measured.is_none());
        list[1].measured.clone()
    };
    let shared = Measured { width: 0, duration_seconds: 0.0, ..danish(0) };
    let mut other_name = candidate("b", "9", 1_000_000);
    other_name.release.name = "Show.S01.720p-GRP".into();
    let film = Target { kind: Kind::Movie, season: 0, episode: 0, ..episode(0, 0) };
    for (what, target, candidate, want) in [
        ("the file itself", episode(1, 3), pack.clone(), Some(danish(3))),
        ("another episode: languages only", episode(1, 9), pack.clone(), Some(shared.clone())),
        ("another season", episode(2, 3), pack.clone(), None),
        ("a film", film.clone(), pack.clone(), None),
        ("a copy elsewhere", episode(1, 3), candidate("b", "9", 1_001_000), Some(danish(3))),
        ("another episode of a copy", episode(1, 9), candidate("b", "9", 999_000), Some(shared)),
        ("another size", episode(1, 3), candidate("b", "9", 1_002_100), None),
        ("size not known", episode(1, 3), candidate("b", "9", 0), None),
        ("another name", episode(1, 3), other_name, None),
    ] {
        assert_eq!(applied(target, &candidate), want, "{what}");
    }

    // Only the exact file replaces what a candidate already holds.
    let known = |guid| Candidate { measured: Some(danish(7)), ..candidate("a", guid, 1_000_000) };
    assert_eq!(applied(episode(1, 3), &known("1")), Some(danish(3)));
    assert_eq!(applied(episode(1, 3), &known("2")), Some(danish(7)));
    assert_eq!(applied(episode(1, 9), &known("1")), Some(danish(7)));

    // An upload without an id is not saved: it would speak for all of them.
    save(&app, &film, &candidate("c", "", 5).release, &danish(1)).unwrap();
    assert_eq!(applied(film, &candidate("c", "", 6)), None);
}

#[tokio::test]
async fn a_recent_answer_is_reused_and_old_ones_go() {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    let pack = candidate("a", "1", 1_000_000);
    save(&app, &episode(1, 2), &pack.release, &danish(2)).unwrap();
    // `measure` answers without touching the file.
    assert_eq!(measure(&app, &episode(1, 2), &pack, "/nowhere").await.unwrap(), danish(2));
    assert_eq!(measure(&app, &episode(1, 5), &pack, "/nowhere").await.unwrap().audio, ["da"]);
    assert_eq!(recent(&app, &episode(2, 2), &pack.release).unwrap(), None);
    // A copy may be shown as measured, but its own file is still read.
    assert_eq!(recent(&app, &episode(1, 2), &candidate("b", "2", 1_000_000).release).unwrap(), None);

    app.db.with(|c| c.execute("UPDATE measured SET measured_at=?1", [now() - TRUST - 60])).unwrap();
    assert_eq!(recent(&app, &episode(1, 2), &pack.release).unwrap(), None);
    app.db.with(|c| c.execute("UPDATE measured SET measured_at=?1", [now() - KEEP - 60])).unwrap();
    save(&app, &episode(1, 1), &pack.release, &danish(1)).unwrap();
    let left: Vec<String> = app.db.with(|c| c.prepare("SELECT part FROM measured")?.query_map([], |r| r.get(0))?.collect()).unwrap();
    assert_eq!(left, ["S01E01"]);
}

#[tokio::test]
async fn a_slow_program_is_killed_and_is_no_verdict() {
    let folder = tempfile::tempdir().unwrap();
    let pid_file = folder.path().join("pid");
    let mut slow = Command::new("sh");
    slow.args(["-c", r#"echo $$ > "$0"; exec sleep 60"#]).arg(&pid_file);
    let error = run(slow, Duration::from_millis(500)).await.unwrap_err();
    assert!(error.downcast_ref::<Unplayable>().is_none());
    let pid = std::fs::read_to_string(&pid_file).unwrap();
    let running = || std::fs::read_to_string(format!("/proc/{}/stat", pid.trim())).is_ok_and(|s| !s.contains(") Z"));
    for _ in 0..100 {
        if !running() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("still running");
}

#[tokio::test]
async fn a_failed_program_says_what_it_knows() {
    for (text, verdict) in [
        ("moov atom not found\n/x/A.mp4: Invalid data found when processing input", true),
        ("/x/A.mp4: Input/output error\n/x/A.mp4: Invalid data found when processing input", false),
        ("/x/A.mp4: No such file or directory", false),
    ] {
        let mut failing = Command::new("sh");
        failing.args(["-c", r#"echo "$0" >&2; exit 1"#, text]);
        let error = run(failing, Duration::from_secs(10)).await.unwrap_err();
        assert_eq!(error.downcast_ref::<Unplayable>().is_some(), verdict, "{text}");
        assert!(!error.to_string().contains("A.mp4"));
    }
    // More errors than are kept must not leave the program standing.
    let mut noisy = Command::new("sh");
    noisy.args(["-c", "head -c 300000 /dev/zero >&2; echo done"]);
    assert_eq!(run(noisy, Duration::from_secs(10)).await.unwrap(), b"done\n");
}

/// Real files, when this machine has ffmpeg.
#[tokio::test]
async fn real_files() {
    let folder = tempfile::tempdir().unwrap();
    let path = |name: &str| folder.path().join(name);
    std::fs::write(path("s.srt"), "1\n00:00:00,000 --> 00:00:01,000\nHej\n").unwrap();
    let make = |arguments: &str, out: &str| {
        let mut command = std::process::Command::new("ffmpeg");
        command.current_dir(folder.path()).args(["-v", "error", "-nostdin"]).args(arguments.split(' ')).arg(out);
        command.status().is_ok_and(|s| s.success())
    };
    let film = "-f lavfi -i testsrc=s=320x180:d=1:r=5 -f lavfi -i sine=d=1 -i s.srt -i s.srt -map 0 -map 1 -map 1 -map 2 -map 3 \
-c:v libx264 -c:a ac3 -c:s srt -metadata:s:a:0 language=eng -metadata:s:a:1 title=Dansk -disposition:a:1 default -disposition:a:0 0 \
-metadata:s:s:0 language=dan -disposition:s:0 forced -metadata:s:s:1 language=swe";
    if !make(film, "film.mkv") {
        eprintln!("skipped: no ffmpeg with x264");
        return;
    }
    let found = read(&path("film.mkv"), false).await.unwrap();
    assert_eq!((found.audio.join(","), found.subtitles.join(",")), ("da,en".into(), "sv".into()));
    assert_eq!((found.width, found.height, found.codec.as_deref(), found.audio_format.as_deref()), (320, 180, Some("h264"), Some("ac3")));
    assert!((0.9..1.5).contains(&found.duration_seconds) && !found.hdr10 && !found.hdr10_plus);

    let hdr = "-f lavfi -i testsrc=s=320x180:d=1:r=2 -pix_fmt yuv420p10le -c:v libx265 -x265-params \
log-level=none:pools=1:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:hdr10=1";
    if make(hdr, "hdr.mkv") {
        let found = read(&path("hdr.mkv"), false).await.unwrap();
        assert!(found.hdr10 && !found.hdr10_plus && !found.hlg);
    }

    // AltMount fills missing articles with zeros.
    std::fs::write(path("zero.mkv"), vec![0; 200_000]).unwrap();
    std::fs::write(path("text.mkv"), "not a film").unwrap();
    for name in ["zero.mkv", "text.mkv"] {
        let error = read(&path(name), false).await.unwrap_err();
        assert!(error.downcast_ref::<Unplayable>().is_some(), "{name}: {error}");
    }
    assert!(read(&path("missing.mkv"), false).await.unwrap_err().downcast_ref::<Unplayable>().is_none());
}

#[test]
fn an_unnamed_speech_track_is_remembered_until_the_nfo_names_it() {
    let body = br#"{"format":{},"streams":[{"codec_type":"video","codec_name":"h264","width":1920,"height":1080},
        {"codec_type":"audio","codec_name":"aac","tags":{"language":"eng"}},{"codec_type":"audio","codec_name":"aac"}]}"#;
    let mut tracks = super::tracks::parse(body).unwrap();
    assert!(tracks.measured.unnamed_audio && tracks.measured.audio == ["en"]);
    tracks.use_nfo("nothing useful");
    assert!(tracks.measured.unnamed_audio);
    tracks.use_nfo("Audio #1\nLanguage : English\nAudio #2\nLanguage : Danish\n");
    assert!(!tracks.measured.unnamed_audio && tracks.measured.audio == ["en", "da"]);
}

#[tokio::test]
async fn file_lookup_waits_for_a_measurement_slot_and_missing_files_are_inconclusive() {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    let all = app.measure.turns.acquire_many(AT_ONCE as u32).await.unwrap();
    let (target, upload) = (episode(1, 2), candidate("a", "1", 1_000_000));
    let mut pending = Box::pin(measure(&app, &target, &upload, "/missing"));
    assert!(futures::poll!(&mut pending).is_pending());
    drop(all);
    assert!(pending.await.unwrap_err().downcast_ref::<Unplayable>().is_none());
    assert!(recent(&app, &target, &upload.release).unwrap().is_none());
}
