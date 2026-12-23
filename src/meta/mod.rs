//! Titles in Danish from TMDB, TVDB and Cinemeta.
pub mod cinemeta;
pub mod page;
pub mod tmdb;
pub mod tvdb;

use anyhow::Result;

use crate::{
    app::App,
    model::{Target, Title},
};

/// Everything the search and the cards need to know.
pub async fn title(_app: &App, _target: &Target) -> Result<Title> {
    todo!()
}
