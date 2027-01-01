# Fit a character's mouth to recorded dialogue

Use a dry recording of one speaker and a UTF-8 transcript of the same take.
Include repetitions and hesitations. Write numbers and abbreviations the way
the speaker said them, and leave punctuation on the preceding word.
For example, a take might say “Move the blue part. Check the fit.”

## Preview a take

The dialogue example uses FFmpeg on `PATH` to decode the first audio stream
to 16 kHz mono. The alignment and character animation run locally in Rust.

```sh
cargo run --release --example dialogue -- voice.wav words.txt preview.gif > timing.tsv
```

Omit `preview.gif` to export timing only. The optional silent preview uses
the [same robot rig](../examples/support/puppet.rs) as the
[character example](../examples/character.rs) and requires a new output
path. Play the preview with the original recording by muxing them together.

```sh
ffmpeg -i preview.gif -i voice.wav -map 0:v:0 -map 1:a:0 -c:v libx264 -pix_fmt yuv420p -c:a aac -shortest review.mp4
```

`timing.tsv` contains word, pause and mouth rows grouped by kind. Times are
seconds from the beginning of the recording. Intervals include the start
and exclude the end. Mouth rows show the raw estimate, before visual
anticipation or blending. Confidence is a relative 0–1 score on word rows.
Review the lowest scores first. A good fit does not establish that the
transcript matches the recording.

## Drive a face in Rust

The library accepts mono `f32` samples with full scale at 1.0. It works
without the CLI or FFmpeg when the host already has PCM. Analyze each take
once, then sample any video frame or shutter time.

```rust
use ironshot::animation::{
    FrameRate,
    speech::{align, Config},
    viseme::Options,
};

fn preview(samples: &[f32], rate: u32, text: &str) -> Result<(), Box<dyn std::error::Error>> {
    let fit = align(samples, rate, text, Config::default())?;
    let track = fit.visemes(Options::default())?;
    let fps = FrameRate::new(25, 1)?;
    for i in 0..fps.frames_for(fit.duration) {
        let time = fps.time(i);
        let face = track.sample(time);
        let word = fit.word_at(time).map(|item| item.word.text);
        println!("{i} {:?} {word:?}", face.dominant());
    }
    Ok(())
}
```

Use `face.dominant()` for replacement mouths, `face.weights` in
`Viseme::ALL` order for morphs, or `face.apply(&pose, &bindings)?` for
joint controls. The default visual lead is 50 ms. `word_at` follows the
audio clock and returns `None` during detected pauses, which keeps caption
highlights independent of lip motion. For an edit, sample at clip-local
time after applying the same trim and speed mapping used by the audio.

To correct an individual mouth cue, clone `fit.cues().to_vec()`, change
the affected intervals and call `VisemeTrack::new(cues, options)`. For
hand-timed words use `VisemeTrack::from_words` directly. The speech fit
retains its original cues independently of the word report.

### Names and specialized vocabulary

The default pronunciation heuristic uses English spelling. Supply a
dictionary callback to handle names, product codes or other languages.
The callback sees each whitespace-delimited token, including punctuation.

```rust
use ironshot::animation::{speech, viseme::{Viseme, word_visemes}};

let fit = speech::align_with(samples, rate, text, Default::default(), |token| {
    match token.trim_end_matches(['.', ',']) {
        "CAD" => vec![Viseme::Dd, Viseme::Ah, Viseme::Dd],
        _ => word_visemes(token),
    }
})?;
```

## What the estimate uses

1. Every 10 ms, the analyzer measures RMS level after DC removal, a
   high-band energy estimate and short-term vocal periodicity. It adapts
   a level gate to the take and discards isolated transients.
2. Long quiet intervals are removed from the timing search. A dynamic
   program places words in transcript order, favoring plausible durations,
   pauses, punctuation, energy valleys and changes in the spectrum.
3. A second search inside each word fits the mouth sequence to the sound.
   Open vowels favor strong periodic regions, closures favor low energy
   and fricatives favor high frequencies. Original timestamps restore the
   pauses. A mouth interval crossing a detected pause is split.
4. Word confidence combines boundary evidence, signal quality and
   speaking pace, with a penalty for gaps inside a word. Overall confidence
   is the mean of the word scores.

The detector defaults to a −65 dBFS floor and a 180 ms minimum pause.
Raise `Config::floor_db` if room tone fills the gaps. Shorten
`Config::pause` if the mouth holds through short breaks. The face track
caps its own pause threshold at the detection threshold. Leading and
trailing silence are reported separately even for shorter intervals.

This heuristic does not transcribe speech, identify speakers or resolve
a wrong transcript. Overlapping voices, strong background sound and
unusual pronunciation can move boundaries. Use shorter takes to control
drift. Each call accepts 8–192 kHz PCM, up to 180 seconds, 1,024 words
and 128 bytes or shapes per word. A take with insufficient speech for
the supplied words returns an error.
