use super::{
    Form, page,
    pages::{danish, esc, select},
};
use crate::{
    app::App,
    jobs::journal::{self, Entry, ResultCode, Task},
};
use axum::{
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use std::fmt::Write;

fn describe(entry: &Entry, started: i64) -> (&'static str, &'static str, String) {
    use ResultCode::*;
    match entry.result {
        Running if entry.started < started => ("error", "Afbrudt", "Programmet blev genstartet før afslutning.".into()),
        Running => ("active", "I gang", String::new()),
        Failed => ("error", "Fejl", "Se seneste jobstatus under Drift og kontrollér forbindelser og ledig plads.".into()),
        Local => ("ok", "Gemt", "Lokal sikkerhedskopi.".into()),
        Encrypted => ("ok", "Gemt", "Lokal og krypteret kopi.".into()),
        VerifiedRemote => ("ok", "Gemt", "Krypteret fjernkopi læst tilbage og bekræftet.".into()),
        Built { rows, titles, issues } => {
            let (status, label) = if issues == 0 { ("ok", "Færdig") } else { ("note", "Bemærkning") };
            (status, label, format!("{rows} rækker · {titles} titler · {issues} bemærkninger"))
        }
        Prepared { ready, failed, skipped, pending, no_danish, unknown, stopped } => {
            let (status, label) = if stopped || failed > 0 || pending > 0 || no_danish > 0 || unknown > 0 {
                ("note", "Bemærkning")
            } else {
                ("ok", "Færdig")
            };
            (
                status,
                label,
                format!(
                    "{ready} klargjort · {failed} fejl · {skipped} sprunget over · {pending} ikke nået · {no_danish} uden dansk tale · {unknown} med ukendt lydsprog"
                ),
            )
        }
    }
}

pub fn show(app: &App, query: &Form, started: i64, download: bool) -> Response {
    let Ok(items) = journal::load(app) else { return StatusCode::INTERNAL_SERVER_ERROR.into_response() };
    let tasks = [("", "Alle job"), ("backup", "Sikkerhedskopi"), ("catalog", "Katalog"), ("measure", "Klargøring")];
    let filters =
        [("", "Alle resultater"), ("error", "Fejl og afbrydelser"), ("note", "Bemærkninger"), ("ok", "Gennemført"), ("active", "I gang")];
    let chosen = |field: &str, options: &[(&'static str, &str)]| {
        options.iter().find(|o| query.get(field).is_some_and(|s| s == o.0)).map_or("", |o| o.0)
    };
    let task = chosen("job", &tasks);
    let status = chosen("status", &filters);
    let mut html = format!(
        r#"<h1>Driftslog</h1><p>De seneste 200 job fra denne version. Dansk tid. Filen indeholder kun jobtype, tidspunkter, status og optællinger.</p>
    <section><form method="get">{}{}<button class="btn">Vis job</button></form>
    <a class="btn quiet" href="/admin/driftslog.txt?job={task}&amp;status={status}">Hent udvalg som tekst</a></section>"#,
        select("Job", "job", &tasks, task),
        select("Resultat", "status", &filters, status)
    );
    let mut text = String::new();
    for e in items.iter().rev() {
        let (key, title) = tasks[match e.task {
            Task::Backup => 1,
            Task::Catalog => 2,
            Task::Measure => 3,
        }];
        let (code, label, info) = describe(e, started);
        if (!status.is_empty() && code != status) || (!task.is_empty() && task != key) {
            continue;
        }
        let date = danish(e.started).format("%d.%m.%Y kl. %H.%M.%S %Z").to_string();
        let duration = e
            .ended
            .and_then(|end| end.checked_sub(e.started))
            .filter(|n| *n >= 0)
            .map(|n| format!(" · {} min {} sek.", n / 60, n % 60))
            .unwrap_or_default();
        let _ = writeln!(text, "{date}{duration} · {title} · {label} {info}");
        let _ = write!(html, "<section><h2>{title} · {label}</h2><p>{date}{duration}</p><p>{}</p></section>", esc(&info));
    }
    if text.is_empty() {
        text.push_str("Ingen job i dette udvalg.");
        html += "<p>Ingen job i dette udvalg.</p>";
    }
    if download {
        return ([(header::CONTENT_DISPOSITION, "attachment; filename=driftslog.txt"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff")], text)
            .into_response();
    }
    page(StatusCode::OK, "drift", "Driftslog", &html)
}
