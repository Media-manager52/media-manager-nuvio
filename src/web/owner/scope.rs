//! Owner selection for the next run. Saving does not enqueue a job.
use super::{
    Form,
    pages::{esc, select},
};
use crate::{
    app::App,
    model::Profile,
    nightly::scope::{Editor, Mode},
};
use anyhow::{Context, Result, bail};
use std::fmt::Write;

fn profile(name: &str) -> Result<Profile> {
    match name {
        "voksne" => Ok(Profile::Main),
        "familie" => Ok(Profile::Kids),
        _ => bail!("Ukendt katalog."),
    }
}

pub fn page(app: &App, name: &str) -> Result<String> {
    let p = profile(name)?;
    let editor = Editor::load(app, p)?;
    let target = if p.children() { "Børn og unge" } else { "Voksne" };
    let choices =
        &[("home", "Forsiden"), ("selected", "Valgte rækker"), ("catalog", "Hele kataloget"), ("personal", "Kun personlige valg")];
    let code = match editor.scope.mode {
        Mode::Home => "home",
        Mode::Selected => "selected",
        Mode::Catalog => "catalog",
        Mode::Personal => "personal",
    };
    let mut html = format!(
        r#"<h1>Natlig klargøring</h1>
    <a class="btn quiet" href="/admin/klargoering/voksne">Voksne</a>
    <a class="btn quiet" href="/admin/klargoering/familie">Børn og unge</a>
    <section><h2>{target}</h2><p>Personlige forslag, nye afsnit og Min liste har stadig førsteprioritet. Vælg, hvilke faste rækker der derefter skal klargøres. For en serie tæller første afsnit.</p>
    <p>Flere rækker og titler kan bruge flere opslag og hentninger. Kvoterne og kravet om målt dansk tale for børn gælder stadig. Ændringer starter ingen job og ændrer ikke baggrundsopslag.</p>
    <form method="post" action="/admin/klargoering/{name}">
    <input type="hidden" name="revision" value="{}">{}
    <label>Titler pr. række<input type="number" min="1" max="100" name="depth" value="{}" required></label>
    <p>Standard er 20. Rækker med sæsonbegrænsning klargøres kun i de relevante måneder.</p>
    <details><summary>Vælg faste rækker ({})</summary><p>Afkrydsninger bruges kun sammen med Valgte rækker.</p>"#,
        editor.revision,
        select("Omfang", "mode", choices, code),
        editor.scope.depth,
        editor.rows.len()
    );
    for (i, r) in editor.rows.iter().enumerate() {
        let checked = if editor.scope.selected.contains(&r.id) { " checked" } else { "" };
        let teen = if r.teen { "Kun unge · " } else { "" };
        let _ = write!(
            html,
            r#"<label class="choice"><input type="checkbox" name="row-{i}" value="yes"{checked}>{teen}{}</label>"#,
            esc(&r.name)
        );
    }
    html += "</details><button class=\"btn\">Gem klargøring</button></form></section><a href=\"/admin/bibliotek?vis=nat\">Se seneste natkørsel</a>";
    Ok(html)
}

pub fn save(app: &App, name: &str, form: &Form) -> Result<String> {
    let field = |key: &str| form.get(key).map(String::as_str).context("Et felt mangler.");
    let mode = match field("mode")? {
        "home" => Mode::Home,
        "catalog" => Mode::Catalog,
        "selected" => Mode::Selected,
        "personal" => Mode::Personal,
        _ => bail!("Vælg et omfang."),
    };
    let depth = field("depth")?.parse().context("Vælg 1 til 100 titler.")?;
    let indices: Vec<usize> =
        form.keys().filter_map(|k| k.strip_prefix("row-")).map(str::parse).collect::<Result<_, _>>().context("Ukendt række.")?;
    Editor::save(app, profile(name)?, field("revision")?, mode, depth, &indices)?;
    Ok(format!("/admin/klargoering/{name}?ok=gemt"))
}
