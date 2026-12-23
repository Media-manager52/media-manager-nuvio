//! Sends the video, falls back to another upload, and knows who watches what.
pub mod history;
pub mod live;
pub mod message;
pub mod play;

#[derive(Default)]
pub struct State {
    pub live: live::State,
    pub play: play::State,
}
