//! The people who watch, their addresses and what children may see.
use anyhow::Result;

use crate::{
    app::App,
    model::{Person, Profile, Target},
};

#[derive(Default)]
pub struct State {}

/// Constant-time lookup; expired guests are unknown.
pub fn by_token(_app: &App, _token: &str) -> Option<Person> {
    todo!()
}

pub fn all(_app: &App) -> Result<Vec<Person>> {
    todo!()
}

pub fn add(_app: &App, _name: &str, _profile: Profile, _expires_at: Option<i64>) -> Result<Person> {
    todo!()
}

pub fn save(_app: &App, _person: &Person) -> Result<()> {
    todo!()
}

pub fn remove(_app: &App, _id: &str) -> Result<()> {
    todo!()
}

pub fn new_token(_app: &App, _id: &str) -> Result<Person> {
    todo!()
}

/// Adults may open everything. Children only what their own catalog holds.
pub fn may_open(_app: &App, _profile: Profile, _target: &Target) -> bool {
    todo!()
}
