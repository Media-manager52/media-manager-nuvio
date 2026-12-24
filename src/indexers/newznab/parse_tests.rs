use super::*;

fn indexer() -> Indexer {
    Indexer { name: "one".into(), url: "https://news.example/api".into(), api_key: "k3y".into(), ..Default::default() }
}

fn releases(body: &str) -> Vec<Release> {
    match feed(body.as_bytes(), &indexer()) {
        Feed::Releases { releases, .. } => releases,
        _ => panic!("no releases in {body}"),
    }
}

fn with(attributes: &str) -> Release {
    let body = format!(r#"<rss xmlns:n="x"><channel><item><title>Show.S01E01</title><guid>id1</guid>{attributes}</item></channel></rss>"#);
    releases(&body).pop().unwrap()
}

#[test]
fn reads_a_whole_answer() {
    // The shape abNZB and msgnews send, with invented contents.
    let body = r#"<?xml version="1.0" encoding="utf-8" ?>
<rss version="2.0" xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"><channel><title>Example</title>
<newznab:apilimits apicurrent="120" apimax="1000"   grabmax="30" apioldesttime="Sat, 14 Nov 2026 07:04:29 +0000" />
<newznab:response offset="0" total="1000"/>
<item><title>Tom &amp; Jerry&#39;s <![CDATA[Show]]>.S01E09-GRP</title>
<guid isPermaLink="true">https://news.example/details/09ab</guid>
<link>https://news.example/getnzb/09ab.nzb&amp;i=77&amp;r=k3y</link>
<pubDate>Sun, 15 Nov 2026 12:13:15 +0000</pubDate>
<enclosure url="https://news.example/x?r=k3y" length="5" type="application/x-nzb"/>
<newznab:attr name="category" value="5040"/><newznab:attr name="size" value="1000000000"/>
<newznab:attr name="guid" value="09ab"/><newznab:attr name="imdb" value="0000009"/>
<newznab:attr name="tvdbid" value="42"/><newznab:attr name="tmdb" value="10710"/>
<newznab:attr name="season" value="S01"/><newznab:attr name="episode" value="E09"/>
<newznab:attr name="grabs" value="3"/><newznab:attr name="password" value="0"/>
<newznab:attr name="usenetdate" value="Sun, 15 Nov 2026 11:13:14 +0000"/>
<newznab:attr name="audio" value="E-AC-3 6"/><newznab:attr name="language" value="English"/>
<newznab:attr name="subs" value="Danish, Swedish, Finnish, Norwegian"/></item></channel></rss>"#;
    let Feed::Releases { releases, searches, grabs } = feed(body.as_bytes(), &indexer()) else { panic!() };
    let list = |languages: &[&str]| languages.iter().map(|l| l.to_string()).collect::<Vec<_>>();
    let want = Release {
        indexer: "one".into(),
        guid: "09ab".into(),
        name: "Tom & Jerry's Show.S01E09-GRP".into(),
        link: "https://news.example/getnzb/09ab.nzb&i=77".into(),
        size: 1_000_000_000,
        published: 1_794_741_194,
        grabs: Some(3),
        password: false,
        audio: list(&["en"]),
        subtitles: list(&["da", "sv", "fi", "no"]),
        imdb: Some("tt0000009".into()),
        tmdb: Some(10710),
        tvdb: Some(42),
        season: Some(1),
        episode: Some(9),
        audio_format: Some("EAC3".into()),
        audio_channels: Some(6),
        ..Default::default()
    };
    assert_eq!(releases, [want]);
    assert_eq!(searches.map(|s| (s.used, s.max)), Some((Some(120), 1000)));
    assert_eq!(grabs.map(|s| (s.used, s.max)), Some((None, 30)));
}

#[test]
fn languages_are_read_where_the_indexer_means_them() {
    for (attributes, audio, subtitles) in [
        (r#"<n:attr name="language" value="English"/><n:attr name="language" value="Danish"/>"#, "en da", ""),
        (r#"<n:attr name="language" value="bg-BG, Bulgarian, Czech, Danish, English"/>"#, "bg cs da en", ""),
        (r#"<n:attr name="language" value="English (United States),German (Germany)"/>"#, "en de", ""),
        (r#"<n:attr name="audio" value="en-US, English (US), German"/>"#, "en de", ""),
        (r#"<n:attr name="audio" value="E-AC-3 6"/>"#, "", ""),
        (r#"<n:attr name="audio" value="AC-3"/>"#, "", ""),
        (r#"<n:attr name="audiolanguage" value="Danish"/><n:attr name="subs" value="English"/>"#, "da", "en"),
        (r#"<n:attr name="subs" value="English (US), Danish (DK)"/><n:attr name="SuBs" value="da-DK"/>"#, "", "en da"),
        (r#"<n:attr name="subtitles" value="es-419, Unknown (he), pt-BR, zh-Hans, nob, dk"/>"#, "", "es pt zh no da"),
        (r#"<n:attr name="subs" value="None"/>"#, "", ""),
    ] {
        let release = with(attributes);
        assert_eq!((release.audio.join(" "), release.subtitles.join(" ")), (audio.into(), subtitles.into()), "{attributes}");
    }
}

#[test]
fn picture_and_sound_as_indexers_write_them() {
    use Resolution::*;
    for (attributes, resolution, format, channels) in [
        (r#"<n:attr name="resolution" value="1920x804 2.39:1"/><n:attr name="audio" value="MLP FBA 8"/>"#, P1080, "TrueHD", 8),
        (r#"<n:attr name="resolution" value="1280x720 1.78:1"/><n:attr name="audio" value="AAC 2"/>"#, P720, "AAC", 2),
        (r#"<n:attr name="resolution" value="3840x1600"/><n:attr name="audiochannels" value="5.1"/>"#, P2160, "", 6),
        (r#"<n:attr name="resolution" value="1440x1080"/><n:attr name="audiocodec" value="DTS-HD MA"/>"#, P1080, "DTS-HD MA", 0),
        (r#"<n:attr name="resolution" value="720x576 1.33:1"/><n:attr name="channels" value="6 channels"/>"#, Sd, "", 6),
        (r#"<n:attr name="resolution" value="720p"/><n:attr name="audio" value="Filipino, English"/>"#, P720, "", 0),
        (
            r#"<n:attr name="resolution" value="x"/><n:attr name="audio" value="27"/><n:attr name="channels" value="255.9"/>"#,
            Unknown,
            "",
            0,
        ),
        (r#"<n:attr name="resolution" value="2560x1440"/><n:attr name="audio" value="guo 2026"/>"#, Unknown, "", 0),
    ] {
        let r = with(attributes);
        assert_eq!(
            (r.resolution, r.audio_format.as_deref().unwrap_or(""), r.audio_channels.unwrap_or(0)),
            (resolution, format, channels),
            "{attributes}"
        );
    }
}

#[test]
fn unknown_stays_unknown() {
    let zeros = with(r#"<n:attr name="tvdbid" value="0"/><n:attr name="imdb" value="0000000"/><n:attr name="season" value="0"/>"#);
    assert_eq!((zeros.tvdb, zeros.imdb, zeros.season), (None, None, Some(0)));
    let two = with(r#"<n:attr name="tmdbid" value="1"/><n:attr name="tmdbid" value="2"/><n:attr name="grabs" value="many"/>"#);
    assert_eq!((two.tmdb, two.grabs, two.published, two.size), (None, None, 0, 0));
    for (value, want) in [("-1", false), ("0", false), ("1", false), ("2", true), ("10", true)] {
        assert_eq!(with(&format!(r#"<n:attr name="password" value="{value}"/>"#)).password, want, "{value}");
    }
    assert_eq!(with(r#"<n:attr name="guid" value="a"/><n:attr name="guid" value="b"/>"#).guid, "id1");
    assert_eq!(with(r#"<enclosure url="x" length="55"/>"#).size, 55);
    assert_eq!(with("<pubDate>2026-11-15</pubDate>").published, 1_794_700_800);
}

#[test]
fn uploads_that_cannot_be_fetched_are_left_out() {
    let body = r#"<rss><channel><item><title>No id</title></item><item><guid>id</guid></item>
        <item><title>Elsewhere</title><guid>https://other.example/details/1</guid></item></channel></rss>"#;
    assert!(releases(body).is_empty());
    assert!(releases("<rss><channel></channel></rss>").is_empty());
}

#[test]
fn a_link_is_kept_without_the_key() {
    for (link, want) in [
        ("https://a.example/getnzb/1.nzb&i=2&r=k3y", "https://a.example/getnzb/1.nzb&i=2"),
        ("https://a.example/api?t=get&id=1&apikey=k3y", "https://a.example/api?t=get&id=1"),
        ("https://a.example/1.nzb?r=%6b3y", "https://a.example/1.nzb"),
        ("https://a.example/1.nzb?token=other&id=1", "https://a.example/1.nzb?id=1"),
        ("https://a.example/k3y/1.nzb", ""),
    ] {
        assert_eq!(without_key(link, "k3y"), want, "{link}");
    }
}

#[test]
fn errors_and_nonsense_are_not_empty_answers() {
    for (body, want) in [(r#"<error code="100" description="x"/>"#, 100), (r#"<?xml version="1.0"?><error code="none"></error>"#, 0)] {
        assert!(matches!(feed(body.as_bytes(), &indexer()), Feed::Error(code) if code == want), "{body}");
        assert_eq!(error_code(body.as_bytes()), Some(want));
    }
    for body in ["", "hello", "<html/>", "<rss><channel>", "<rss><channel></rss>", "<caps></caps>", "{\"a\":1}"] {
        assert!(matches!(feed(body.as_bytes(), &indexer()), Feed::Unreadable), "{body}");
        assert_eq!(error_code(body.as_bytes()), None);
    }
}

#[test]
fn the_searches_an_indexer_has() {
    let caps = |inner: &str| modes(format!("<caps><searching>{inner}</searching></caps>").as_bytes());
    let all = caps(
        r#"<search available="yes" supportedParams="q"/><tv-search available="yes" supportedParams="q,TVDBID, season,ep"/>
        <movie-search available="no" supportedParams="q,imdbid"/>"#,
    );
    let series = ["q", "tvdbid", "season", "ep"].map(String::from).to_vec();
    assert_eq!(all, Some(Modes { movie: vec![], series }));
    assert_eq!(caps(""), None);
    assert_eq!(modes(b"<error code=\"100\"/>"), None);
}

#[test]
fn an_nzb_is_checked_before_it_is_used() {
    let file = |segments: &str| format!("<nzb><file><segments>{segments}</segments></file></nzb>");
    let good = r#"<segment bytes="12" number="1">one@example</segment>"#;
    for (body, want) in [
        (file(good), Nzb::Good),
        (format!("<?xml version=\"1.0\"?>\n<!DOCTYPE nzb>{}", file(good)), Nzb::Good),
        (file(r#"<segment bytes="12" number="1"> </segment>"#), Nzb::Broken),
        (file(""), Nzb::Broken),
        (format!("<nzb>{good}</nzb>"), Nzb::Broken),
        (format!("<nzb><file><segments>{good}"), Nzb::Broken),
        ("<nzb><file></nzb>".into(), Nzb::Broken),
        ("<nzb/>".into(), Nzb::Broken),
        (r#"<error code="501" description="x"/>"#.into(), Nzb::Error(501)),
        (format!("<html><!-- {} --></html>", file(good)), Nzb::Other),
        ("not xml".into(), Nzb::Other),
        (String::new(), Nzb::Other),
    ] {
        assert_eq!(nzb(body.as_bytes()), want, "{body}");
    }
    // Names in Latin-1 are no reason to refuse it.
    assert_eq!(nzb(b"<nzb><file subject=\"S\xf8n\"><segments><segment>a@b</segment></segments></file></nzb>"), Nzb::Good);
}
