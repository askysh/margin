//! Where a rolling piece ends (DECISIONS.md D49). `cut` says where a batch of about two
//! minutes ends, and `split` makes one piece of each decode group in it (D114).
//!
//! Core accepts a rolling piece at Stop only when its decode groups are exactly the groups
//! of the whole stem (`DecodePlan::matches_span`). A group gets a cut only when the next
//! chunk cannot join it, and the cut is the point where the VAD chunker is back in its
//! first state. A piece that starts and ends at such cuts has the whole stem's chunks and
//! groups. So Margin cuts a piece at a cut of core's own plan, as core does in its
//! recording-time producer (`capture_checkpoint::span_cut`). It does not copy the chunker:
//! it asks `DecodePlan::for_growing_source`.
//!
//! The window that a source keeps in memory starts at sample 0 or at an earlier cut, which
//! is what `for_growing_source` needs. It holds at most [`MAX_WINDOW`] samples. On a sparse
//! stem (a call stem where that side speaks a tenth of the time) one 30 s group can span
//! minutes, so a piece can be much longer than the piece length. That is fine. A piece that
//! core would reject is worse than a long one.

use minutes_core::config::Config;
use minutes_core::decode_groups::{DecodePlan, WHISPER_GROUP_TARGET_SAMPLES};
use minutes_core::transcribe::MeetingChunking;

/// Samples per second of the canonical audio.
const RATE: usize = 16_000;
/// The chunker's window: 100 ms. Cuts are on this grid.
pub const WINDOW: usize = RATE / 10;
/// The most samples a source keeps in memory: 600 s, on the 100 ms grid. About 38 MB as f32.
pub const MAX_WINDOW: usize = 600 * RATE;
/// A piece prefers a cut no earlier than this before its piece length.
const SEARCH_BEFORE_PIECE: usize = 15 * RATE;
/// The quietest-window fallback looks this far back.
const QUIET_LOOK_BACK: usize = 15 * RATE;

/// The group target of core's meeting path for the engine "whisper", which Margin always
/// sets (corecfg.rs) and builds core for (the `whisper` feature).
///
/// This copies `transcribe::meeting_group_target`, which is `pub(crate)` in core. A test
/// reads core's source and fails when that function, or `chunk_transcription_strategy`,
/// changes.
pub fn group_target() -> usize {
    WHISPER_GROUP_TARGET_SAMPLES
}

/// The chunking of core's meeting path for `cfg`, the config the job runs with. Core plans
/// the final pass with the same call, so a piece cut with another chunking never matches
/// (UPSTREAM-PATCHES #61). corecfg.rs pins the values (`MEETING_CHUNKING`, D82).
pub fn chunking(cfg: &Config) -> MeetingChunking {
    MeetingChunking::from_config(cfg)
}

/// The (cut, pause after its group) pairs of a plan, as `span_cut` makes them. Every
/// finished group has a next group.
fn cuts_with_pauses(plan: &DecodePlan, len: usize) -> Vec<(usize, usize)> {
    plan.cuts()
        .iter()
        .zip(plan.finished_groups().iter().zip(&plan.groups()[1..]))
        .map(|(&cut, (group, next))| (cut, next.start() - group.end()))
        .filter(|&(cut, _)| cut > 0 && cut <= len)
        .collect()
}

/// Where to end a piece of `window`, as a count of samples from its start, or `None` to
/// wait for more audio. `window` must start at sample 0 of the stem or at an earlier cut.
///
/// 1. Wait until the window has `piece` samples.
/// 2. Look at the first 1.5 × `piece`. With no speech in it, cut at `piece` on the grid.
/// 3. Take the cut at or after `piece` − 15 s with the longest pause after its group.
///    Ties go to the earlier cut.
/// 4. Else, once the window is 1.5 × `piece` long, take the latest cut in that range.
/// 5. Else, on speech with no cut in 1.5 × `piece`, take the first cut anywhere in the
///    window. A sparse stem has its first cut later.
/// 6. Else, only when the window is full (`max_window`), take the quietest 100 ms. Core
///    rejects such a piece, and the final pass covers it. It is the last resort.
pub fn cut(window: &[f32], piece: usize, max_window: usize, chunking: MeetingChunking) -> Option<usize> {
    if window.len() < piece {
        return None;
    }
    let look = (piece + piece / 2) / WINDOW * WINDOW;
    let view = &window[..window.len().min(look)];
    let plan = DecodePlan::for_growing_source(view, group_target(), chunking);
    if plan.groups().is_empty() {
        // No speech at all: any point on the grid is a pause.
        return Some(piece / WINDOW * WINDOW);
    }
    let cuts = cuts_with_pauses(&plan, view.len());
    let earliest = piece.saturating_sub(SEARCH_BEFORE_PIECE);
    let preferred = cuts.iter().filter(|&&(cut, _)| cut >= earliest).max_by_key(|&&(cut, pause)| (pause, std::cmp::Reverse(cut)));
    if let Some(&(cut, _)) = preferred {
        return Some(cut);
    }
    if view.len() < look {
        return None;
    }
    if let Some(latest) = cuts.iter().map(|c| c.0).max() {
        return Some(latest);
    }
    if window.len() > view.len() {
        let plan = DecodePlan::for_growing_source(window, group_target(), chunking);
        if let Some(first) = cuts_with_pauses(&plan, window.len()).iter().map(|c| c.0).min() {
            return Some(first);
        }
    }
    if window.len() >= max_window {
        tracing::warn!(secs = window.len() / RATE, "rolling piece: no cut in a full window, so the piece will likely be rejected and the final pass covers it");
        return Some(quiet_cut(window) / WINDOW * WINDOW);
    }
    None
}

/// The end of the quietest 100 ms window in the last 15 s of `samples`, as core's
/// `quiet_cut` has it.
fn quiet_cut(samples: &[f32]) -> usize {
    let window = WINDOW.min(samples.len());
    let begin = samples.len().saturating_sub(QUIET_LOOK_BACK).max(window);
    let energy = |end: usize| samples[end - window..end].iter().map(|&s| f64::from(s).powi(2)).sum::<f64>();
    (begin..=samples.len()).step_by(window).min_by(|&a, &b| energy(a).total_cmp(&energy(b))).unwrap_or(samples.len())
}

/// The lengths of the pieces that `batch` is transcribed in, one for each decode group.
/// `batch` starts and ends at cuts, as `cut` gives them. A piece of one group is short
/// enough to wait for at Stop, and core accepts it, because its groups are the groups of the
/// whole stem. Whisper decodes each group on its own, so the words are the same as for the
/// batch as one piece (DECISIONS.md D114).
pub fn split(batch: &[f32], chunking: MeetingChunking) -> Vec<usize> {
    let mut start = 0;
    DecodePlan::for_source(batch, group_target(), chunking)
        .cuts()
        .iter()
        .filter(|&&cut| cut <= batch.len())
        .map(|&cut| {
            let len = cut - start;
            start = cut;
            len
        })
        .filter(|&len| len > 0)
        .collect()
}

/// The batches that the rolling thread cuts `samples` into, when the source grows by `step`
/// samples at a time. The window is capped at `max_window`, as the worker caps it. The
/// last piece is the audio after the last cut, which the final pass transcribes.
pub fn pieces(samples: &[f32], piece: usize, step: usize, max_window: usize, chunking: MeetingChunking) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut len = piece;
    while start + len <= samples.len() {
        match cut(&samples[start..start + len], piece, max_window, chunking) {
            Some(at) => {
                out.push((start, start + at));
                start += at;
                len = piece;
            }
            None if len >= max_window => break,
            None => len = (len + step).min(max_window),
        }
    }
    if start < samples.len() {
        out.push((start, samples.len()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIECE: usize = 60 * RATE;

    /// Core's chunking with its own defaults.
    fn upstream() -> MeetingChunking {
        MeetingChunking::default()
    }

    #[test]
    fn the_chunking_follows_the_jobs_config() {
        let mut cfg = Config::default();
        assert_eq!(chunking(&cfg), upstream(), "core's defaults give core's chunking");
        cfg.transcription.meeting_chunk_pad_ms = 300;
        cfg.transcription.meeting_chunk_noise_multiplier = 2.5;
        assert_eq!(chunking(&cfg), MeetingChunking::from_config(&cfg));
        assert_ne!(chunking(&cfg), upstream());
    }

    /// With padded chunks, Margin still ends every piece at a cut of the whole stem's padded
    /// plan. Core accepts fewer of them than with core's defaults (D82, measured here: 2 of 7
    /// pieces with a 300 ms pad), which is a matter for core's span check, not for the cutter.
    #[test]
    fn with_padded_chunks_pieces_still_end_at_cuts_of_the_whole_plan() {
        let mut cfg = Config::default();
        cfg.transcription.meeting_chunk_pad_ms = 300;
        let padded = chunking(&cfg);
        let whole = talk(420);
        let pieces = pieces(&whole, PIECE, 2 * RATE, MAX_WINDOW, padded);
        assert!(pieces.len() >= 4, "{} pieces", pieces.len());
        let plan = DecodePlan::for_source(&whole, group_target(), padded);
        for &(start, end) in &pieces[..pieces.len() - 1] {
            assert!(plan.cuts().contains(&end), "the piece {}..{} s does not end at a cut of the padded plan", start / RATE, end / RATE);
        }
    }

    fn ms(n: usize) -> usize {
        n * RATE / 1000
    }

    fn tone(secs: usize) -> Vec<f32> {
        (0..secs * RATE).map(|n| 0.2 * (n as f32 * 0.031).sin()).collect()
    }

    /// A stream of numbers from 0 to 1. The sequence is fixed.
    fn random(seed: u32) -> impl FnMut() -> f32 {
        let mut x = seed;
        move || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as f32 / u32::MAX as f32
        }
    }

    /// Speech-like bursts of loud noise, 1 to 6 s long, with pauses of 0.3 to 3 s over room
    /// noise. A pause of 1.3 s or more ends a chunk, so groups hold several chunks, and
    /// chunker resets fall inside groups.
    fn talk(secs: usize) -> Vec<f32> {
        let mut r = random(0x9e37_79b9);
        let mut out = Vec::with_capacity(secs * RATE);
        while out.len() < secs * RATE {
            let burst = (RATE as f32 * (1.0 + 5.0 * r())) as usize;
            out.extend((0..burst).map(|_| 0.3 * (r() - 0.5)));
            let pause = (RATE as f32 * (0.3 + 2.7 * r())) as usize;
            out.extend((0..pause).map(|_| 0.0006 * (r() - 0.5)));
        }
        out.truncate(secs * RATE);
        out
    }

    #[test]
    fn it_waits_for_a_whole_piece() {
        assert_eq!(cut(&tone(59), PIECE, MAX_WINDOW, upstream()), None);
    }

    #[test]
    fn silence_is_cut_at_the_piece_length() {
        assert_eq!(cut(&vec![0.0; PIECE + RATE], PIECE, MAX_WINDOW, upstream()), Some(PIECE));
    }

    #[test]
    fn speech_with_no_pause_is_cut_at_the_45_s_split() {
        // The chunker splits at 45 s. That group is finished, and the cut is in range.
        assert_eq!(cut(&tone(60), PIECE, MAX_WINDOW, upstream()), Some(45 * RATE));
    }

    #[test]
    fn at_one_and_a_half_pieces_the_latest_cut_is_used() {
        // Chunks of 20 s at 0 and 23 s. The second one's cut is before 45 s. A long burst
        // follows at 46 s and is still open.
        let mut samples = vec![0.0f32; 89 * RATE];
        for (from, to) in [(0, 20), (23, 43), (46, 89)] {
            samples[from * RATE..to * RATE].copy_from_slice(&tone(to - from));
        }
        assert_eq!(cut(&samples, PIECE, MAX_WINDOW, upstream()), None);
        samples.extend(tone(1));
        // Chunk end 43.5 s, and the chunker is back at its start 800 ms later.
        assert_eq!(cut(&samples, PIECE, MAX_WINDOW, upstream()), Some(ms(44_300)));
    }

    #[test]
    fn with_a_full_window_and_no_cut_the_quietest_window_is_used() {
        // A 0.3 s sound is shorter than 1 s, so its chunk never closes and there is no cut.
        let mut samples = vec![0.003f32; 100 * RATE];
        samples[RATE..RATE + ms(300)].copy_from_slice(&tone(1)[..ms(300)]);
        samples[90 * RATE..90 * RATE + WINDOW].fill(0.0);
        assert_eq!(cut(&samples[..99 * RATE], PIECE, 100 * RATE, upstream()), None);
        assert_eq!(cut(&samples, PIECE, 100 * RATE, upstream()), Some(90 * RATE + WINDOW));
    }

    /// The group target for core's engine "whisper" is the Whisper target. The pinned
    /// source is the check: it fails when core changes how it picks the target.
    #[test]
    fn the_group_target_is_what_core_picks_for_whisper() {
        let source = crate::coresrc::core_source("transcribe.rs");
        let squash = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        let body = |name: &str| {
            let at = source.find(&format!("fn {name}(")).unwrap_or_else(|| panic!("core has no `{name}` any more. Check piece_cut::group_target against core's group target."));
            let end = at + source[at..].find("\n}\n").unwrap_or_else(|| panic!("end of `{name}`"));
            squash(&source[at..end])
        };
        assert_eq!(
            body("chunk_transcription_strategy"),
            squash(
                r#"fn chunk_transcription_strategy(config: &Config) -> ChunkTranscriptionStrategy {
                    if cfg!(feature = "whisper") && effective_batch_engine(config) == "whisper" {
                        ChunkTranscriptionStrategy::SharedWhisperContext
                    } else {
                        ChunkTranscriptionStrategy::DispatchPerChunk
                    }"#
            ),
            "core changed chunk_transcription_strategy. Check piece_cut::group_target."
        );
        assert_eq!(
            body("meeting_group_target"),
            squash(
                r#"fn meeting_group_target(config: &Config) -> usize {
                    match chunk_transcription_strategy(config) {
                        ChunkTranscriptionStrategy::SharedWhisperContext => {
                            crate::decode_groups::whisper_group_target_samples()
                        }
                        ChunkTranscriptionStrategy::DispatchPerChunk => 0,
                    }"#
            ),
            "core changed meeting_group_target. Check piece_cut::group_target."
        );
        let groups = crate::coresrc::core_source("decode_groups.rs");
        assert!(
            squash(&groups).contains("pub(crate) fn whisper_group_target_samples() -> usize { WHISPER_GROUP_TARGET_SAMPLES }"),
            "core's Whisper group target is no longer WHISPER_GROUP_TARGET_SAMPLES. Check piece_cut::group_target."
        );
    }

    /// Core's own check on each piece that Margin cuts: the whole stem's plan must match the
    /// piece (`accepted_spans` calls this). The last piece is the final pass's, not a span.
    fn assert_core_accepts(whole: &[f32], pieces: &[(usize, usize)], chunking: MeetingChunking) {
        let target = group_target();
        let plan = DecodePlan::for_source(whole, target, chunking);
        let mut at = 0;
        for &(start, end) in pieces {
            assert_eq!(start, at, "a gap or an overlap");
            at = end;
        }
        assert_eq!(at, whole.len());
        for &(start, end) in &pieces[..pieces.len() - 1] {
            assert!(plan.matches_span(&whole[start..end], start, target), "core rejects the piece {}..{} s", start / RATE, end / RATE);
            assert!(plan.cuts().contains(&end), "the piece ends at {} s, which is no cut of the whole plan", end / RATE);
        }
    }

    #[test]
    fn pieces_that_margin_cuts_pass_cores_check() {
        let whole = talk(420);
        let pieces = pieces(&whole, PIECE, 2 * RATE, MAX_WINDOW, upstream());
        assert!(pieces.len() >= 4, "{} pieces", pieces.len());
        assert!(pieces.iter().all(|&(a, _)| a % WINDOW == 0));
        assert_core_accepts(&whole, &pieces, upstream());
    }

    #[test]
    fn a_cut_at_a_chunker_reset_inside_a_group_is_rejected() {
        // This is what the old cutter did: it cut at any chunker reset. It shows that the
        // test above can fail.
        let whole = talk(420);
        let target = group_target();
        let plan = DecodePlan::for_source(&whole, target, upstream());
        let group = plan.groups().iter().find(|g| g.chunks.len() >= 2).expect("the test audio has no group of 2 chunks or more");
        let inside = group.chunks[0].1 + ms(800);
        assert!(inside <= group.chunks[1].0, "the reset is inside the pause");
        assert!(!plan.matches_span(&whole[..inside], 0, target), "a cut inside a group must be rejected");
        // A cut of the plan, at the end of the first group, is accepted.
        let cut = plan.cuts()[0];
        assert!(plan.matches_span(&whole[..cut], 0, target));
    }

    #[test]
    fn a_sparse_stem_gets_long_pieces_that_core_accepts() {
        // A burst of 1.5 s every 20 s: one group spans minutes.
        let mut whole = vec![0.0f32; 1500 * RATE];
        for k in 0..75 {
            let at = (k * 20 + 5) * RATE;
            whole[at..at + ms(1500)].copy_from_slice(&tone(2)[..ms(1500)]);
        }
        let pieces = pieces(&whole, PIECE, 2 * RATE, MAX_WINDOW, upstream());
        assert!(pieces.len() >= 4, "{} pieces", pieces.len());
        assert!(pieces.iter().any(|&(a, b)| b - a > PIECE + PIECE / 2), "no piece is longer than 1.5 pieces");
        assert!(pieces.iter().all(|&(a, b)| b - a <= MAX_WINDOW));
        assert_core_accepts(&whole, &pieces, upstream());
    }
}
