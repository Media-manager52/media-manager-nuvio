use serde_json::Value;

use crate::{app::App, model::Viewer};

pub async fn manifest(_app: &App, _viewer: &Viewer) -> Value {
    todo!()
}

/// `extra` is the last path part: `genre=Drama&skip=100` or empty.
pub async fn catalog(_app: &App, _viewer: &Viewer, _kind: &str, _id: &str, _extra: &str) -> Option<Value> {
    todo!()
}
