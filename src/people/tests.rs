use std::collections::HashSet;

use super::*;
use crate::db::Db;

fn app() -> App {
    App::test(std::path::Path::new("/nowhere"), |_, _| {})
}

fn names(app: &App) -> Vec<String> {
    all(app).unwrap().into_iter().map(|p| p.name).collect()
}

#[test]
fn an_address_opens_its_own_person() {
    let app = app();
    let liv = add(&app, " Liv ", Profile::Kids, None).unwrap();
    let mor = add(&app, "Mor", Profile::Main, None).unwrap();
    assert_eq!((liv.name.as_str(), liv.max_streams), ("Liv", 0));
    assert_eq!(by_token(&app, &liv.token), Some(liv.clone()));
    assert_eq!(by_token(&app, &mor.token), Some(mor.clone()));
    for wrong in ["", "x", &liv.token[1..], &liv.token.to_uppercase(), &format!("{} ", liv.token), &liv.id] {
        assert_eq!(by_token(&app, wrong), None, "{wrong}");
    }
    remove(&app, &liv.id).unwrap();
    assert_eq!(by_token(&app, &liv.token), None);
    assert!(remove(&app, &liv.id).is_err());
    assert_eq!(names(&app), ["Mor"]);
}

#[test]
fn tokens_are_long_random_and_url_safe() {
    let tokens: HashSet<String> = (0..200).map(|_| random_token()).collect();
    assert_eq!(tokens.len(), 200);
    assert!(tokens.iter().all(|t| t.len() >= 48 && t.bytes().all(|b| b.is_ascii_alphanumeric())));
}

#[test]
fn name_rules() {
    let app = app();
    for bad in ["", "  ", ".", "..", "a/b", "a\\b", "a\nb", "a\tb", &"å".repeat(41)] {
        assert!(add(&app, bad, Profile::Main, None).is_err(), "{bad:?}");
    }
    for good in ["Åse", "Far", &"å".repeat(40)] {
        add(&app, good, Profile::Main, None).unwrap();
    }
    // The last one writes Å as A and a ring.
    for taken in ["far", "FAR ", "åse", "A\u{30a}SE"] {
        let error = add(&app, taken, Profile::Kids, None).unwrap_err().to_string();
        assert_eq!(error, "Der er allerede en person med det navn.", "{taken}");
    }
    assert_eq!(all(&app).unwrap().len(), 3);
}

#[test]
fn a_guest_stops_at_the_end_and_can_be_renewed() {
    let app = app();
    let mut guest = add(&app, "Gæst", Profile::Kids, Some(now() + 3600)).unwrap();
    assert_eq!(guest.max_streams, 1);
    assert!(by_token(&app, &guest.token).is_some());
    for end in [now(), now() - 60] {
        guest.expires_at = Some(end);
        save(&app, &guest).unwrap();
        assert_eq!(by_token(&app, &guest.token), None);
    }
    assert_eq!(all(&app).unwrap(), [guest.clone()], "the owner still sees the guest");
    guest.expires_at = None;
    save(&app, &guest).unwrap();
    assert_eq!(by_token(&app, &guest.token), Some(guest));
}

#[test]
fn saving_changes_the_choices_at_once() {
    let app = app();
    let mut mor = add(&app, "Mommy", Profile::Main, None).unwrap();
    add(&app, "Liv", Profile::Kids, None).unwrap();
    let watched =
        "INSERT INTO history(id,person_id,person,target,title_id,title,started_at,last_at) VALUES('h',?1,'Mommy','t','t','t',0,0)";
    app.db.with(|c| c.execute(watched, [&mor.id])).unwrap();
    mor.name = "Mor".into();
    mor.device = "4k".into();
    mor.language = "danish_subtitles".into();
    mor.max_streams = 5;
    for dolby_vision in [Some(true), Some(false), None] {
        mor.dolby_vision = dolby_vision;
        save(&app, &mor).unwrap();
        assert_eq!(by_token(&app, &mor.token), Some(mor.clone()));
    }
    assert_eq!(app.db.with(|c| c.query_row("SELECT person FROM history", [], |r| r.get::<_, String>(0))).unwrap(), "Mor");

    let changes: [fn(&mut Person); 6] = [
        |p| p.name = "liv".into(),
        |p| p.name = String::new(),
        |p| p.device = "8k".into(),
        |p| p.language = "da".into(),
        |p| p.max_streams = 6,
        |p| p.id = "nobody".into(),
    ];
    for (i, change) in changes.iter().enumerate() {
        let mut wrong = mor.clone();
        change(&mut wrong);
        assert!(save(&app, &wrong).is_err(), "change {i}");
    }
    assert_eq!(by_token(&app, &mor.token), Some(mor));
}

#[test]
fn only_boern_and_unge_can_change_place() {
    let app = app();
    let mut child = add(&app, "Ida", Profile::Teen, None).unwrap();
    child.profile = Profile::Kids;
    save(&app, &child).unwrap();
    assert_eq!(by_token(&app, &child.token).unwrap().profile, Profile::Kids);
    child.profile = Profile::Main;
    assert!(save(&app, &child).is_err());
    assert_eq!(by_token(&app, &child.token).unwrap().profile, Profile::Kids);
    let mut adult = add(&app, "Far", Profile::Main, None).unwrap();
    adult.profile = Profile::Kids;
    assert!(save(&app, &adult).is_err());
}

#[test]
fn a_new_address_replaces_the_old_for_good() {
    let app = app();
    let before = add(&app, "Far", Profile::Main, None).unwrap();
    let after = new_token(&app, &before.id).unwrap();
    assert_ne!(before.token, after.token);
    assert_eq!(Person { token: before.token.clone(), ..after.clone() }, before, "only the token changed");
    assert_eq!(by_token(&app, &before.token), None);
    // A page from before the change is saved now.
    save(&app, &before).unwrap();
    assert_eq!(by_token(&app, &before.token), None);
    assert_eq!(by_token(&app, &after.token), Some(after));
    assert!(new_token(&app, "nobody").is_err());
}

#[test]
fn people_survive_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let open = || App::with_hosts(app().config.clone(), Db::open(&folder.path().join("mm.sqlite")).unwrap(), Default::default());
    let far = add(&open(), "Far", Profile::Main, None).unwrap();
    assert_eq!(by_token(&open(), &far.token), Some(far));
}

#[test]
fn rows_written_by_others() {
    let app = app();
    assert_eq!(all(&app).unwrap(), []);
    app.db
        .with(|c| {
            c.execute_batch(
                "INSERT INTO people(id,name,profile,token,created_at) VALUES('1','A','main','0123456789abcdef',0),('2','B','voksen','b',0),('3','C','main','',0)",
            )
        })
        .unwrap();
    reload(&app).unwrap();
    assert_eq!(by_token(&app, "0123456789abcdef").unwrap().name, "A");
    assert_eq!(by_token(&app, "b").unwrap().profile, Profile::Kids, "an unknown profile gets the strictest");
    assert_eq!(by_token(&app, ""), None, "a person without an address");
}

#[test]
fn a_failed_read_never_keeps_an_old_address() {
    let app = app();
    let far = add(&app, "Far", Profile::Main, None).unwrap();
    app.db.with(|c| c.execute_batch("ALTER TABLE people RENAME TO away")).unwrap();
    assert!(reload(&app).is_err());
    assert_eq!(by_token(&app, &far.token), None);
    app.db.with(|c| c.execute_batch("ALTER TABLE away RENAME TO people")).unwrap();
    assert_eq!(by_token(&app, &far.token), Some(far));
}
