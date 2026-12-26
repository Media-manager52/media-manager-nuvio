//! Editing one row never needs a live search. The preview comes from the
//! current snapshot, not an estimate of next night's new titles.
use super::{
    Form,
    pages::{esc, select},
};
use crate::{
    app::App,
    catalog::{
        build::studio::{self, Edit},
        data,
    },
    model::Profile,
};
use anyhow::{Context, Result};
use std::fmt::Write;

fn profile(name: &str) -> Result<Profile> {
    match name {
        "voksne" => Ok(Profile::Main),
        "familie" => Ok(Profile::Kids),
        _ => anyhow::bail!("Ukendt katalog."),
    }
}

pub fn page(app: &App, name: &str, query: &Form) -> Result<String> {
    let profile = profile(name)?;
    let catalog = studio::load(app, profile)?;
    let view = data::view(app, profile);
    let mut html = String::from(
        r#"<h1>Katalogstudie</h1><p><a class="btn quiet" href="/admin/katalog/voksne">Voksne</a> <a class="btn quiet" href="/admin/katalog/familie">Børn og unge</a></p>"#,
    );
    let heading = if profile.children() { "Børn og unge deler katalog. Kun Unge kan åbne ungerækker." } else { "Voksne" };
    let _ = write!(html, r#"<section><h2>{heading}</h2><form method="get"><label>Fast række<select name="row">"#);
    let mut first = None;
    let mut chosen = None;
    let desired = query.get("row").map(String::as_str);
    for library in &catalog.settings.libraries {
        for row in library.rows.iter().filter(|r| studio::editable(r)) {
            let id = row.id.trim();
            let count = view.row(id).len();
            let teen = if library.teen { "Kun unge · " } else { "" };
            let selected = if desired == Some(id) {
                chosen = Some((library, row));
                " selected"
            } else {
                ""
            };
            first.get_or_insert((library, row));
            let _ = write!(
                html,
                r#"<option value="{}"{selected}>{teen}{} · {} ({count})</option>"#,
                esc(id),
                esc(&library.name),
                esc(&row.name)
            );
        }
    }
    html += "</select></label><button class=\"btn quiet\">Vis række</button></form></section>";
    let Some((library, row)) = chosen.or(first) else { return Ok(html + "<p>Ingen faste rækker endnu.</p>") };
    let (id, revision) = (row.id.trim(), &catalog.revision);
    let _ = write!(
        html,
        "<section><h2>{}</h2><p>Op til 12 titler fra det aktuelle katalog. Nye filtre og sortering slår igennem ved næste katalogbygning.</p><ol>",
        esc(&row.name)
    );
    let mut seen = std::collections::HashSet::new();
    for item in view.row(id).iter().filter(|i| i.r#type == library.r#type && !i.id.is_empty() && seen.insert(&i.id)).take(12) {
        let _ = write!(html, "<li>{} {}</li>", esc(&item.name), esc(&item.release_info));
    }
    html += "</ol>";
    if seen.is_empty() {
        html += "<p>Rækken har ingen titler endnu.</p>";
    }
    let _ = write!(
        html,
        r#"</section><section><h2>Redigér række</h2><p>Ændringer bevares ved opdatering. Katalogfilen følger derefter ikke længere automatisk den indbyggede standard. Adgangsregler og kilder bevares.</p>
    <form method="post" action="/admin/katalog/{name}"><input type="hidden" name="revision" value="{revision}"><input type="hidden" name="row" value="{}">
    <label>Rækkens navn<input name="name" value="{}" required maxlength="100"></label>{}
    <label>Antal titler (0 bruger standarden)<input type="number" name="limit" min="0" max="3000" required value="{}"></label>
    <label>Fra år<input type="number" name="from" min="1800" max="2200" value="{}"></label>
    <label>Til år<input type="number" name="to" min="1800" max="2200" value="{}"></label>
    <label>Mindste bedømmelse<input type="number" name="rating" step="any" min="0" max="10" value="{}"></label>
    <button class="btn" name="action" value="save">Gem række</button></form></section>"#,
        esc(id),
        esc(&row.name),
        select("Rækkefølge", "sort", studio::SORTS, &row.sort),
        row.limit,
        row.filter.year_min.map(|n| n.to_string()).unwrap_or_default(),
        row.filter.year_max.map(|n| n.to_string()).unwrap_or_default(),
        row.filter.rating_min.map(|n| n.to_string()).unwrap_or_default()
    );
    if catalog.undo {
        let _ = write!(
            html,
            r#"<details><summary>Fortryd seneste ændring i hele dette katalog</summary><form method="post" action="/admin/katalog/{name}"><input type="hidden" name="revision" value="{revision}"><button class="btn quiet" name="action" value="undo">Gendan forrige katalog</button></form></details>"#
        );
    }
    Ok(html)
}

pub fn save(app: &App, name: &str, form: &Form) -> Result<String> {
    let field = |key: &str| form.get(key).map(|v| v.trim()).context("Der mangler et felt.");
    let optional = |key: &str| field(key).map(|s| (!s.is_empty()).then_some(s));
    let edit = match field("action")? {
        "undo" => None,
        "save" => Some(Edit {
            id: field("row")?,
            name: field("name")?,
            sort: field("sort")?,
            limit: field("limit")?.parse().context("Ugyldigt antal.")?,
            from: optional("from")?.map(str::parse).transpose().context("Ugyldigt startår.")?,
            to: optional("to")?.map(str::parse).transpose().context("Ugyldigt slutår.")?,
            rating: optional("rating")?.map(str::parse).transpose().context("Ugyldig bedømmelse.")?,
        }),
        _ => anyhow::bail!("Ukendt handling."),
    };
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("ok", "gemt");
    if let Some(e) = &edit {
        query.append_pair("row", e.id);
    }
    studio::save(app, profile(name)?, field("revision")?, edit)?;
    Ok(format!("/admin/katalog/{name}?{}", query.finish()))
}
