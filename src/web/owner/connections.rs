//! The page Forbindelser, and "Kom i gang" until everything is in place. What
//! the buttons do is in `setup/connections.rs`. A saved key is never in the
//! HTML, only its last four characters.
use serde_json::Value;

use super::{
    Form,
    health::{self, Level},
    pages::{self, ask, esc, notice, select},
};
use crate::{
    altmount::providers::{self, Provider},
    app::App,
    catalog::data,
    config::{Config, Indexer, Keys},
    model::Profile,
    people,
    setup::connections::{KNOWN, OLDBOYS, OTHER, key_of},
};

const OPTIONAL: &str = "Valgfri";

pub struct Facts<'a> {
    pub config: &'a Config,
    /// Or why AltMount did not tell.
    pub servers: Result<Vec<Provider>, String>,
    pub usage: Vec<health::Indexer>,
    /// The section something was just done in, and how it went.
    pub said: (&'a str, Result<&'a str, &'a str>),
    /// What was typed when it did not go well.
    pub typed: &'a Form,
    pub now: i64,
}

pub async fn servers(app: &App) -> Result<Vec<Provider>, String> {
    providers::settings(app).await.map(|settings| settings.providers).map_err(|error| error.to_string())
}

// ---- Kom i gang ----

pub struct Step {
    pub level: Level,
    label: &'static str,
    pub text: String,
    /// Where to do it, and what the button says.
    link: Option<(&'static str, &'static str)>,
}

/// A server that AltMount will not talk about counts when it was connected before.
fn usenet_ready(config: &Config, servers: &Result<Vec<Provider>, String>) -> bool {
    !config.altmount.api_key.is_empty() && servers.as_ref().map_or(true, |all| all.iter().any(|p| p.enabled))
}

fn connections(config: &Config, servers: &Result<Vec<Provider>, String>) -> [Step; 3] {
    let step = |good: bool, label, done: &str, missing: &str, place| Step {
        level: if good { Level::Good } else { Level::Note },
        label,
        text: if good { done } else { missing }.into(),
        link: (!good).then_some((place, "Sæt op")),
    };
    let failed = servers.as_ref().err().map_or("Den server, film og serier hentes fra.", String::as_str);
    [
        step(usenet_ready(config, servers), "Usenet-server", "Forbundet.", failed, "/admin/forbindelser#usenet"),
        step(!config.keys.tmdb.is_empty(), "TMDB", "Forbundet.", "Giver titler, plakater og rækkerne i Nuvio.", "/admin/forbindelser#tmdb"),
        step(
            config.indexers.iter().any(|i| !i.disabled),
            "Indexer",
            "Mindst én er slået til.",
            "Mindst én side, hvor film og serier kan findes.",
            "/admin/forbindelser#indexer",
        ),
    ]
}

/// `job` is what `jobs.rs` saved about the catalog.
pub fn rows(titles: bool, tmdb: bool, job: &Value) -> Step {
    let (level, text) = match job["error"].as_str() {
        _ if titles => (Level::Good, "Klar.".into()),
        _ if !tmdb => (Level::Note, "Bliver bygget af sig selv, når TMDB er på plads.".into()),
        _ if job["running"] == true => (Level::Note, "Bliver bygget lige nu. Det tager nogle minutter.".into()),
        _ if job["asked"] == true => (Level::Note, "Går i gang om lidt.".into()),
        Some(why) => (Level::Bad, format!("Kunne ikke bygges: {why}. Der bliver prøvet igen hver time.")),
        None if job["ok"] == true => (Level::Bad, "Blev bygget, men uden titler. Der bliver prøvet igen hver time.".into()),
        None => (Level::Note, "Går i gang om lidt.".into()),
    };
    let link = (level == Level::Bad).then_some(("/admin/drift", "Se mere"));
    Step { level, label: "Rækkerne i Nuvio", text, link }
}

/// Everything a new owner must do, in order.
pub async fn steps(app: &App) -> Vec<Step> {
    let mut all = Vec::from(connections(&app.config, &servers(app).await));
    let titles = data::current(app, Profile::Main).catalogs.values().any(|row| !row.is_empty());
    let job = app.db.setting("job:catalog").ok().flatten().unwrap_or_default();
    all.push(rows(titles, !app.config.keys.tmdb.is_empty(), &job));
    let somebody = people::all(app).is_ok_and(|all| !all.is_empty());
    // Until the first film has been played nobody knows that the address works.
    let played = app.db.with(|c| c.query_row("SELECT EXISTS(SELECT 1 FROM history)", [], |r| r.get(0))).unwrap_or(true);
    let text = match (somebody, played) {
        (false, _) => "Tilføj en person. Hver person får sin egen adresse til Nuvio.",
        (_, false) => "Åbn en person, kopiér adressen ind i Nuvio, og start en film.",
        _ => "Virker.",
    };
    all.push(Step {
        level: if somebody && played { Level::Good } else { Level::Note },
        label: "Nuvio på dit tv",
        text: text.into(),
        link: Some(("/admin/personer", if somebody { "Åbn" } else { "Tilføj" })),
    });
    all
}

pub fn start(steps: &[Step]) -> String {
    let left = steps.iter().filter(|s| s.level != Level::Good).count();
    let rows = steps.iter().fold(String::new(), |all, step| {
        let link = step.link.map_or(String::new(), |(to, text)| format!("<a class=\"btn quiet\" href=\"{to}\">{text}</a>"));
        let check = health::Check { level: step.level, label: step.label, text: step.text.clone() };
        all + &pages::row(&check, &link)
    });
    // The rows come without anybody doing anything.
    let working = steps[..3].iter().all(|s| s.level == Level::Good) && steps[3].level == Level::Note;
    let again = if working { "<meta http-equiv=\"refresh\" content=\"15\">" } else { "" };
    let left = match left {
        1 if working => "Næsten klar".into(),
        1 => "Der mangler én ting".into(),
        n => format!("Der mangler {n} ting"),
    };
    format!(
        "{again}<h1>Kom i gang</h1><p>Du bruger dine egne konti. Tag punkterne fra oven.</p><p class=\"state note\">{left}</p>\
         <section><ul class=\"rows\">{rows}</ul></section>{}",
        pages::log_out()
    )
}

// ---- Forbindelser ----

fn last_four(key: &str) -> String {
    let count = key.chars().count();
    // The end of a short key would be too much of it.
    if count < 12 { "gemt".into() } else { format!("gemt, slutter på {}", key.chars().skip(count - 4).collect::<String>()) }
}

fn away(address: &str, text: &str) -> String {
    format!("<a href=\"{}\" target=\"_blank\" rel=\"noreferrer\">{}</a>", esc(address), esc(text))
}

fn input(label: &str, name: &str, value: &str, more: &str) -> String {
    format!("<label>{label}<input name=\"{name}\" value=\"{}\" autocomplete=\"off\" {more}></label>", esc(value))
}

fn secret(label: &str, name: &str, saved: &str) -> String {
    let (more, note) = match saved {
        "" => (" required", String::new()),
        key => ("", format!(" placeholder=\"{}\"", esc(&last_four(key)))),
    };
    let keep = if saved.is_empty() { "" } else { "<span class=\"small\">Tom: behold den gemte.</span>" };
    format!(
        "<label>{label}<input type=\"password\" name=\"{name}\" autocomplete=\"new-password\" maxlength=\"1000\"{more}{note}>{keep}</label>"
    )
}

fn hidden(name: &str, value: &str) -> String {
    format!("<input type=\"hidden\" name=\"{name}\" value=\"{}\">", esc(value))
}

/// The page stays on the section when the answer comes.
fn form(section: &str, fields: &str) -> String {
    format!(
        "<form method=\"post\" action=\"/admin/forbindelser/{section}#{section}\" data-busy=\"Kontrollerer …\">{fields}<button class=\"btn\">Gem og test</button></form>"
    )
}

fn remove(section: &str, button: &str, question: &str, which: &str) -> String {
    ask(button, question, "Ja, fjern", &format!("/admin/forbindelser/{section}/fjern#{section}"), which)
}

fn fold(title: &str, open: bool, content: &str) -> String {
    format!("<details{}><summary>{title}</summary>{content}</details>", if open { " open" } else { "" })
}

impl Facts<'_> {
    fn section(&self, id: &str, title: &str, tag: (Level, &str), content: &str) -> String {
        let said = if self.said.0 != id {
            String::new()
        } else {
            match self.said.1 {
                Ok(text) => notice(Ok(text)),
                Err(text) => notice(Err(&format!("{text} Der er ikke ændret noget."))),
            }
        };
        let class = match tag.0 {
            _ if tag.1 == OPTIONAL => " plain",
            Level::Good => "",
            Level::Note => " note",
            Level::Bad => " bad",
        };
        format!("<section id=\"{id}\"><h2>{title} <span class=\"tag{class}\">{}</span></h2>{said}{content}</section>", esc(tag.1))
    }

    /// Was it this form that did not go well? `which` tells the entries of a list apart.
    fn failed(&self, section: &str, which: &str, value: &str) -> bool {
        self.said.0 == section && self.said.1.is_err() && self.typed.get(which).map_or("", String::as_str) == value
    }

    fn server(&self, old: Option<&Provider>) -> String {
        let new = Provider { port: 563, max_connections: 10, enabled: true, ..Default::default() };
        let p = old.unwrap_or(&new);
        let failed = self.failed("usenet", "id", &p.id);
        let value = |name: &str, saved: String| self.typed.get(name).filter(|_| failed).cloned().unwrap_or(saved);
        let fields = [
            input(
                "Servernavn",
                "host",
                &value("host", p.host.clone()),
                "required placeholder=\"news.eksempel.dk\" autocapitalize=\"none\"",
            ),
            input("Port (med TLS)", "port", &value("port", p.port.to_string()), "required inputmode=\"numeric\""),
            input("Brugernavn", "username", &value("username", p.username.clone()), "required autocapitalize=\"none\""),
            if old.is_some() {
                "<label>Adgangskode<input type=\"password\" name=\"password\" autocomplete=\"new-password\" placeholder=\"gemt\">\
                 <span class=\"small\">Tom: behold den gemte.</span></label>"
                    .into()
            } else {
                "<label>Adgangskode<input type=\"password\" name=\"password\" autocomplete=\"new-password\" required></label>".into()
            },
            input(
                "Antal forbindelser",
                "connections",
                &value("connections", p.max_connections.to_string()),
                "required inputmode=\"numeric\"",
            ),
            "<p class=\"small\">Brug højst det antal, dit abonnement giver.</p>".into(),
        ]
        .concat();
        let Some(p) = old else { return form("usenet", &fields) };
        let which = hidden("id", &p.id);
        let on = select("Bruges", "on", &[("ja", "Ja"), ("nej", "Nej")], &value("on", if p.enabled { "ja" } else { "nej" }.into()));
        let change = form("usenet", &format!("{which}{fields}{on}"));
        let question = format!("Fjern {}? Uden en Usenet-server kan intet nyt afspilles. Det kan stoppe en film, der er i gang.", p.host);
        format!(
            "<li><div><strong>{}</strong> <span class=\"tag{}\">{}</span><p>{} · højst {} forbindelser</p>{}</div></li>",
            esc(&p.host),
            if p.enabled { "" } else { " note" },
            if p.enabled { "Slået til" } else { "Slået fra" },
            esc(&p.username),
            p.max_connections,
            fold("Ret", failed, &format!("{change}{}", remove("usenet", "Fjern server", &question, &which)))
        )
    }

    fn usenet(&self) -> String {
        let intro = format!(
            "<p>Herfra hentes film og serier. Oplysningerne står i mailen fra din Usenet-udbyder eller på din konto hos dem. {}</p>",
            away("https://www.reddit.com/r/usenet/wiki/providers", "Mangler du en udbyder?")
        );
        let (all, note) = match &self.servers {
            Ok(all) => (all.as_slice(), String::new()),
            Err(text) => (&[][..], format!("<p class=\"said bad\">{}</p>", esc(text))),
        };
        let ready = usenet_ready(self.config, &self.servers);
        let tag = match &self.servers {
            Err(_) if !ready => (Level::Bad, "Ingen forbindelse"),
            Err(_) => (Level::Note, "Kan ikke vises"),
            Ok(_) if ready => (Level::Good, "Klar"),
            Ok(all) if all.iter().any(|p| p.enabled) => (Level::Note, "Tryk Ret og Gem for at forbinde"),
            Ok(_) => (Level::Note, "Mangler"),
        };
        let list = all.iter().fold(String::new(), |list, p| list + &self.server(Some(p)));
        let list = if list.is_empty() { list } else { format!("<ul class=\"rows\">{list}</ul>") };
        let add = match &self.servers {
            Err(_) => String::new(),
            Ok(all) => fold("Tilføj server", all.is_empty() || self.failed("usenet", "id", ""), &self.server(None)),
        };
        self.section("usenet", "Usenet-server", tag, &format!("{intro}{note}{list}{add}"))
    }

    fn limits(&self, i: &Indexer, failed: bool) -> String {
        let number = |name: &str, saved: u32| {
            let saved = if saved == 0 { String::new() } else { saved.to_string() };
            self.typed.get(name).filter(|_| failed).cloned().unwrap_or(saved)
        };
        input("Søgninger pr. døgn (valgfrit)", "searches", &number("searches", i.searches_per_day), "inputmode=\"numeric\"")
            + &input("Hentninger pr. døgn (valgfrit)", "grabs", &number("grabs", i.grabs_per_day), "inputmode=\"numeric\"")
            + "<p class=\"small\">Står på din konto hos indexeren. Lad dem stå tomme, hvis du ikke ved det.</p>"
    }

    fn indexer(&self, i: &Indexer) -> String {
        let failed = self.failed("indexer", "name", &i.name);
        let which = hidden("name", &i.name);
        let old = i.kind == "oldboys";
        let on = match self.typed.get("on").filter(|_| failed) {
            Some(on) => on == "ja",
            None => !i.disabled,
        };
        let fields = [
            which.clone(),
            secret(if old { "API-token" } else { "API-nøgle" }, "key", &i.api_key),
            if old { secret("PID", "pid", &i.password) } else { String::new() },
            self.limits(i, failed),
            select("Bruges", "on", &[("ja", "Ja"), ("nej", "Nej")], if on { "ja" } else { "nej" }),
        ]
        .concat();
        let usage = self.usage.iter().find(|u| u.name == i.name).map_or(String::new(), |u| {
            let meter = |label: &str, (used, limit): (u32, u32)| match limit {
                0 => format!("<p>{label}: {used} i dag</p>"),
                _ => format!("<p>{label}: {used} af {limit} i dag</p><progress max=\"{limit}\" value=\"{}\"></progress>", used.min(limit)),
            };
            let (level, state) = u.check(self.now);
            if u.disabled {
                return format!(" <span class=\"tag note\">{state}</span>");
            }
            let class = if level == Level::Good { "" } else { " note" };
            format!(" <span class=\"tag{class}\">{}</span>{}{}", esc(&state), meter("Søgninger", u.searches), meter("Hentninger", u.grabs))
        });
        let question = format!("Fjern {}? Nøglen bliver slettet her. Du kan også bare slå den fra.", i.name);
        format!(
            "<li><div><strong>{}</strong>{usage}{}</div></li>",
            esc(&i.name),
            fold("Ret", failed, &(form("indexer", &fields) + &remove("indexer", "Fjern indexer", &question, &which)))
        )
    }

    fn new_indexer(&self) -> String {
        let failed = self.failed("indexer", "name", "");
        let value = |name: &str| self.typed.get(name).filter(|_| failed).map_or("", String::as_str);
        let used = |name: &str| self.config.indexers.iter().any(|i| i.name.eq_ignore_ascii_case(name));
        let mut choices = vec![("", "Vælg …")];
        choices.extend(KNOWN.iter().map(|known| known.0).chain([OLDBOYS]).filter(|name| !used(name)).map(|name| (name, name)));
        choices.push((OTHER, "En anden (Newznab)"));
        let sites = KNOWN.iter().fold(away("https://oldboys.pw", OLDBOYS), |all, (name, url)| {
            all + &away(url.trim_end_matches("/api").replace("//api.", "//").as_str(), name)
        });
        let fields = [
            select("Indexer", "choice", &choices, value("choice")),
            format!(
                "<div class=\"only-other\">{}</div>",
                input("API-adresse", "url", value("url"), "inputmode=\"url\" placeholder=\"https://api.eksempel.dk\"")
            ),
            secret("API-nøgle", "key", ""),
            // Not marked as required: the browser would ask for it with another choice.
            "<div class=\"only-oldboys\"><p class=\"small\">API-nøglen er dit API-token.</p>\
             <label>PID<input type=\"password\" name=\"pid\" autocomplete=\"new-password\" maxlength=\"1000\"></label></div>"
                .into(),
            self.limits(&Indexer::default(), failed),
        ]
        .concat();
        fold(
            "Tilføj indexer",
            self.config.indexers.is_empty() || failed,
            &format!(
                "<details><summary>Indexernes hjemmesider</summary><div class=\"chips\">{sites}</div></details>{}",
                form("indexer", &fields)
            ),
        )
    }

    fn indexers(&self) -> String {
        let on = self.config.indexers.iter().filter(|i| !i.disabled).count();
        let count = format!("{on} slået til");
        let tag = if on == 0 { (Level::Note, "Mangler") } else { (Level::Good, count.as_str()) };
        let list = self.config.indexers.iter().fold(String::new(), |all, i| all + &self.indexer(i));
        let list = if list.is_empty() { list } else { format!("<ul class=\"rows\">{list}</ul>") };
        let intro = "<p>Her findes film og serier. Du skal selv være medlem. Log ind på indexerens hjemmeside: nøglen står som regel under din \
                     profil eller “API”.</p>";
        self.section("indexer", "Indexere", tag, &format!("{intro}{list}{}", self.new_indexer()))
    }

    fn service(&self, id: &str, name: &str, intro: &str) -> String {
        let mut keys: Keys = self.config.keys.clone();
        let saved = key_of(&mut keys, id).as_str();
        let optional = id != "tmdb";
        let tag = match (saved.is_empty(), optional) {
            (false, _) => (Level::Good, last_four(saved)),
            (_, true) => (Level::Note, OPTIONAL.into()),
            _ => (Level::Note, "Mangler".into()),
        };
        let fields = form(id, &secret(if optional { "API-nøgle" } else { "API-nøgle eller læseadgangstoken" }, "key", saved));
        let gone = if optional && !saved.is_empty() {
            remove(id, "Fjern nøgle", &format!("Fjern nøglen til {name}?"), "")
        } else {
            String::new()
        };
        let open = saved.is_empty() && !optional || self.failed(id, "", "");
        let fields = fold(if saved.is_empty() { "Tilføj" } else { "Ret" }, open, &(fields + &gone));
        self.section(id, name, (tag.0, &tag.1), &format!("<p>{intro}</p>{fields}"))
    }

    pub fn page(&self) -> String {
        let missing: Vec<&str> =
            connections(self.config, &self.servers).iter().filter(|s| s.level != Level::Good).map(|s| s.label).collect();
        let state = if missing.is_empty() {
            "<p class=\"state\">Alt nødvendigt er sat op</p>".into()
        } else {
            format!("<p class=\"state note\">Mangler: {}</p>", missing.join(", "))
        };
        let tmdb = format!(
            "Giver titler, plakater og rækkerne i Nuvio. Det er gratis: opret en konto, og {}.",
            away("https://www.themoviedb.org/settings/api", "hent nøglen hos TMDB")
        );
        let tvdb = format!(
            "Giver navne og datoer på helt nye afsnit. {}.",
            away("https://thetvdb.com/dashboard/account/apikey", "Hent nøglen hos TVDB")
        );
        let mdblist = format!(
            "Giver IMDb-karakterer og bedre aldersgrænser for børn. Det er gratis: {}.",
            away("https://mdblist.com/preferences/", "hent nøglen hos MDBList")
        );
        format!(
            "<h1>Forbindelser</h1>{state}<p>Hver del bliver prøvet, før den gemmes. Er nøglen forkert, bliver den gamle ved med at virke.</p>\
             {}{}{}{}{}",
            self.usenet(),
            self.service("tmdb", "TMDB", &tmdb),
            self.indexers(),
            self.service("tvdb", "TVDB", &tvdb),
            self.service("mdblist", "MDBList", &mdblist)
        )
    }
}
