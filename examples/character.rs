//! Silent robot puppet. A timed transcript drives the face while the hand
//! follows a model-space target. Run with the default CLI feature to export
//! the animation using `cargo run --release --example character -- wave.gif`.

#[path = "support/puppet.rs"]
mod puppet;

use ironshot::animation::viseme::{Options, TimedWord, VisemeTrack};
use std::{error::Error, time::Duration};

fn main() -> Result<(), Box<dyn Error>> {
    let ms = Duration::from_millis;
    let words = [
        ("Move", 240, 690),
        ("the", 800, 980),
        ("blue", 1050, 1440),
        ("part.", 1580, 1980),
    ];
    let speech = VisemeTrack::from_words(
        words.map(|(text, a, b)| TimedWord {
            text,
            start: ms(a),
            end: ms(b),
        }),
        Options {
            blink_interval: ms(1200),
            ..Default::default()
        },
    )?;
    puppet::render(&speech, ms(2400), std::env::args_os().nth(1).as_deref())
}
