use super::{Form, pages::esc};
use crate::catalog::collections::editor::{self, Pictures};
use crate::catalog::collections::uploads;
use crate::{
    app::App,
    catalog::serve::front::{Front, edit},
    model::Profile,
};
use anyhow::Result;
use std::fmt::Write;

fn profile(name: &str) -> Result<Profile> {
    Ok(match name {
        "voksne" => Profile::Main,
        "unge" => Profile::Teen,
        "boern" => Profile::Kids,
        _ => anyhow::bail!("Ukendt profil."),
    })
}

pub fn save(app: &App, name: &str, form: &Form) -> Result<String> {
    let get = |key: &str| form.get(key).map_or("", String::as_str);
    edit(app, profile(name)?, get("revision"), get("id"), get("action"))?;
    Ok(format!("/admin/forside/{name}?ok=gemt"))
}

pub fn page(app: &App, name: &str) -> Result<String> {
    let front = Front::load(app, profile(name)?)?;
    let mut html = String::from(
        r#"<h1>Forsiden i Nuvio</h1><p>Vælg en profil. Alle med profilen ser samme rækkefølge, når Nuvio henter tilføjelsen igen. Egne valg i tv-appen kan gå forud.</p><p>"#,
    );
    for (id, title) in [("voksne", "Voksne"), ("unge", "Unge"), ("boern", "Børn")] {
        if id == name {
            let _ = write!(html, "<strong>{title}</strong> ");
        } else {
            let _ = write!(html, r#"<a class="btn quiet" href="/admin/forside/{id}">{title}</a> "#);
        }
    }
    html.push_str("</p><section><h2>Rækkefølge</h2><p>Tomme rækker og rækker uden for sæsonen vises først, når de er aktuelle. Min liste har sin egen plads. Ændringer her påvirker kun forsiden.</p><ol>");
    let form =
        format!(r#"<form method="post" action="/admin/forside/{name}"><input type="hidden" name="revision" value="{}">"#, front.revision);
    let button = |id: &str, title: &str| format!(r#"<button class="btn quiet" name="action" value="{id}">{title}</button> "#);
    for (i, id) in front.order.iter().enumerate() {
        let _ = write!(html, r#"<li><strong>{}</strong>{form}<input type="hidden" name="id" value="{}">"#, esc(&front.names[id]), esc(id));
        if i > 0 {
            html += &button("up", "Op");
        }
        if i + 1 < front.order.len() {
            html += &button("down", "Ned");
        }
        if front.order.len() > 1 {
            html += &button("remove", "Skjul");
        }
        html += "</form></li>";
    }
    html += "</ol>";
    let mut more: Vec<_> = front.names.iter().filter(|(id, _)| !front.order.contains(id)).collect();
    more.sort_by_key(|(_, name)| *name);
    if !more.is_empty() {
        html += &form;
        html += "<label>Flere rækker<select name=\"id\">";
        for (id, title) in more {
            let _ = write!(html, r#"<option value="{}">{}</option>"#, esc(id), esc(title));
        }
        html += "</select></label>";
        html += &button("add", "Tilføj nederst");
        html += "</form>";
    }
    let pictures = pictures(app, name)?;
    Ok(html
        + "</section><details><summary>Brug standardrækkefølgen igen</summary>"
        + &form
        + &button("reset", "Gendan standard")
        + "</form></details>"
        + &pictures)
}

fn pictures(app: &App, name: &str) -> Result<String> {
    let mut html = String::from(
        r#"<section id="billeder"><h2>Billeder til samlinger</h2><p>Vælg direkte HTTPS-adresser uden login eller parametre. Nuvio henter billederne hos den valgte udbyder, som kan se din IP-adresse. Brug et omslag med titel. Tomme felter gendanner standardbillederne. Hent samlingerne igen i Nuvio efter ændringer.</p>"#,
    );
    let files = uploads::saved(app, profile(name)?)?;
    html += "<p>Du kan også uploade JPEG eller PNG på op til 2560 × 2560 pixel. Formularen må højst fylde 2 MiB. En upload har forrang for billedadressen.</p>";
    for (id, title, p) in editor::options(app, profile(name)?)? {
        let _ = write!(
            html,
            r#"<details><summary>{}</summary><form method="post" action="/admin/forside/{name}/billeder"><input type="hidden" name="id" value="{}"><input type="hidden" name="revision" value="{}">"#,
            esc(&title),
            esc(&id),
            p.revision()
        );
        for (field, label, url) in [("cover", "Omslag", &p.cover), ("hero", "Baggrund", &p.hero), ("logo", "Logo", &p.logo)] {
            let _ = write!(
                html,
                r#"<label>{label}<input type="url" name="{field}" value="{}" maxlength="1000" placeholder="https://"></label>"#,
                esc(url)
            );
        }
        html += r#"<button class="btn">Gem billeder</button></form>"#;
        for (slot, label) in uploads::SLOTS {
            let previous = files.get(&(id.clone(), slot.into())).map_or("", String::as_str);
            let fields = format!(
                r#"<input type="hidden" name="id" value="{}"><input type="hidden" name="slot" value="{slot}"><input type="hidden" name="previous" value="{}">"#,
                esc(&id),
                esc(previous)
            );
            let _ = write!(
                html,
                r#"<form method="post" enctype="multipart/form-data" action="/admin/forside/{name}/upload">{fields}<label>{label} fra fil<input type="file" name="picture" accept="image/jpeg,image/png" required></label><button class="btn quiet">Upload {}</button></form>"#,
                label.to_lowercase()
            );
            if !previous.is_empty() {
                let _ = write!(
                    html,
                    r#"<form method="post" action="/admin/forside/{name}/fjern-billede">{fields}<button class="btn danger">Fjern uploadet {}</button></form>"#,
                    label.to_lowercase()
                );
            }
        }
        html += "</details>";
    }
    Ok(html + "</section>")
}

pub fn save_pictures(app: &App, name: &str, form: &Form) -> Result<String> {
    let get = |key: &str| form.get(key).map(|s| s.trim()).ok_or_else(|| anyhow::anyhow!("Der mangler et felt."));
    let pictures = Pictures { cover: get("cover")?.into(), logo: get("logo")?.into(), hero: get("hero")?.into() };
    editor::save(app, profile(name)?, get("id")?, get("revision")?, pictures)?;
    Ok(format!("/admin/forside/{name}?ok=gemt#billeder"))
}

fn change(app: &App, name: &str, form: &Form, file: Option<&[u8]>) -> Result<String> {
    let get = |key: &str| form.get(key).map(String::as_str).ok_or_else(|| anyhow::anyhow!("Der mangler et felt."));
    uploads::change(app, profile(name)?, get("id")?, get("slot")?, get("previous")?, file)?;
    Ok(format!("/admin/forside/{name}?ok=gemt#billeder"))
}

pub fn remove(app: &App, name: &str, form: &Form) -> Result<String> {
    change(app, name, form, None)
}

pub async fn upload(app: &App, name: &str, headers: &axum::http::HeaderMap, body: bytes::Bytes) -> Result<String> {
    use axum::{
        body::Body,
        extract::{FromRequest, Multipart, Request},
    };
    static BUSY: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let permit = BUSY.try_acquire().map_err(|_| anyhow::anyhow!("Et billede behandles allerede. Prøv igen."))?;
    let invalid = || anyhow::anyhow!("Vælg en JPEG- eller PNG-fil.");
    let mut request = Request::new(Body::from(body));
    axum::extract::DefaultBodyLimit::max(uploads::REQUEST_MAX).apply(&mut request);
    *request.headers_mut() = headers.clone();
    let mut fields = Multipart::from_request(request, &()).await.map_err(|_| invalid())?;
    let mut file = None;
    let mut form = Form::new();
    while let Some(field) = fields.next_field().await.map_err(|_| invalid())? {
        match field.name() {
            Some("picture") if file.is_none() => file = Some(field.bytes().await.map_err(|_| invalid())?),
            Some(key @ ("id" | "slot" | "previous")) if !form.contains_key(key) => {
                form.insert(key.to_string(), field.text().await.map_err(|_| invalid())?);
            }
            _ => return Err(invalid()),
        }
    }
    let file = file.ok_or_else(invalid)?;
    let (app, name) = (app.clone(), name.to_string());
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        change(&app, &name, &form, Some(&file))
    })
    .await
    .map_err(|_| invalid())?
}
