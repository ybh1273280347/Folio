//! Unit tests for P0/P1 silky motion primitives, directional pulse spans,
//! balanced pair helpers, and the semantic selection ladder.

use std::time::{Duration, Instant};

use super::*;
use crate::state::{
    empty_pair_around, enclosing_pair, next_expanded_selection, pair_ending_at,
    sentence_range_around,
};
use crate::support::{Spring, ViewportGlide};

#[test]
fn spring_converges_and_preserves_velocity_across_retarget() {
    let t0 = Instant::now();
    let mut s = Spring::new(0.0, t0);
    let freq = std::f32::consts::TAU / 0.105;
    let v1 = s.step(100.0, t0, freq);
    assert_eq!(v1, 0.0);
    let t1 = t0 + Duration::from_millis(16);
    let v2 = s.step(100.0, t1, freq);
    assert!(v2 > 10.0 && v2 < 100.0, "expected smooth progress, got {v2}");
    // Retarget mid-flight: must stay continuous without snapping backward.
    let t2 = t1 + Duration::from_millis(16);
    let v3 = s.step(180.0, t2, freq);
    assert!(v3 > v2, "expected forward continuity across retarget: {v2} -> {v3}");
    // Settles cleanly within a few hundred ms.
    let mut t = t2;
    let mut val = v3;
    for _ in 0..40 {
        t += Duration::from_millis(16);
        val = s.step(180.0, t, freq);
    }
    assert!((val - 180.0).abs() < 0.5, "expected settled at 180, got {val}");
    assert!(!s.is_moving());
}

#[test]
fn viewport_glide_accumulates_wheel_and_yields_on_external_scroll() {
    let t0 = Instant::now();
    let mut glide = ViewportGlide::default();
    glide.wheel(0.0, -60.0, -500.0, 0.0, t0);
    glide.wheel(0.0, -60.0, -500.0, 0.0, t0 + Duration::from_millis(16));
    let (y1, moving) = glide.step(0.0, -500.0, 0.0, t0 + Duration::from_millis(32), true);
    assert!(moving);
    assert!(y1 < -1.0 && y1 > -120.0, "expected intermediate glide y, got {y1}");
    // External scroll jump (e.g. scrollbar drag or touchpad) cancels the glide immediately.
    let (y_ext, moving_after) = glide.step(-250.0, -500.0, 0.0, t0 + Duration::from_millis(48), true);
    assert!(!moving_after);
    assert_eq!(y_ext, -250.0);
}

#[test]
fn viewport_glide_reverses_from_applied_offset_before_old_target_is_reached() {
    let t0 = Instant::now();
    let mut glide = ViewportGlide::default();
    glide.wheel(-250.0, -60.0, -500.0, 0.0, t0);
    glide.wheel(-250.0, -60.0, -500.0, 0.0, t0);
    let reverse_at = t0 + Duration::from_millis(16);
    let (applied, _) = glide.step(-250.0, -500.0, 0.0, reverse_at, true);

    glide.wheel(applied, 60.0, -500.0, 0.0, reverse_at);
    let (next, moving) = glide.step(
        applied,
        -500.0,
        0.0,
        reverse_at + Duration::from_millis(16),
        true,
    );
    assert!(moving && next > applied && next < applied + 60.0);
    let (settled, moving) = glide.step(
        next,
        -500.0,
        0.0,
        reverse_at + Duration::from_millis(120),
        true,
    );
    assert_eq!((settled, moving), (applied + 60.0, false));
}

#[test]
fn viewport_glide_jump_starts_from_zero_velocity_and_settles() {
    let t0 = Instant::now();
    let mut glide = ViewportGlide::default();
    glide.to(0.0, -2000.0, t0, ViewportGlide::JUMP_DURATION);
    let (y1, moving1) = glide.step(0.0, -3000.0, 0.0, t0 + Duration::from_millis(16), true);
    assert!(moving1);
    // Zero initial velocity keeps the first 16ms frame gentle (< 5% of distance).
    assert!(y1 < -1.0 && y1 > -50.0, "expected gentle first-frame start, got {y1}");
    let (y_end, moving_end) = glide.step(
        y1,
        -3000.0,
        0.0,
        t0 + ViewportGlide::JUMP_DURATION,
        true,
    );
    assert!(!moving_end);
    assert_eq!(y_end, -2000.0);
}

#[test]
fn undo_and_redo_report_affected_spans() {
    let mut m = model("alpha beta");
    caret_in(&mut m, 0, 5);
    m.insert_text(" gamma", EditOrigin::Typing).unwrap();
    assert_eq!(m.source(), "alpha gamma beta");

    let undo_spans = m.undo_with_spans().expect("undo succeeds");
    assert!(!undo_spans.is_empty(), "undo should return affected span");
    assert_eq!(m.source(), "alpha beta");

    let redo_spans = m.redo_with_spans().expect("redo succeeds");
    assert_eq!(redo_spans.len(), 1);
    assert_eq!(redo_spans[0].1, 5..11);
    assert_eq!(m.source(), "alpha gamma beta");
}

#[test]
fn pair_helpers_cover_empty_enclosing_and_cjk() {
    assert_eq!(empty_pair_around("a()b", 2), Some(1..3));
    assert_eq!(empty_pair_around("（），", 3), Some(0..6));
    assert_eq!(empty_pair_around("a(x)b", 2), None);

    let pair = enclosing_pair("foo(bar [baz])", 10).expect("inside []");
    assert_eq!(&"foo(bar [baz])"[pair.inner_start..pair.inner_end], "baz");
    assert_eq!(&"foo(bar [baz])"[pair.outer_start..pair.outer_end], "[baz]");
    assert_eq!(pair_ending_at("foo(bar)", 8), Some(7));
}

#[test]
fn sentence_boundaries_respect_decimals_and_cjk() {
    let text = "Value is 3.14 here. Next sentence!";
    let s = sentence_range_around(text, 10, 10).expect("first sentence");
    assert_eq!(&text[s], "Value is 3.14 here.");

    let zh = "第一句公式。第二句推导！";
    let s2 = sentence_range_around(zh, "第一句公式。第".len(), "第一句公式。第".len()).unwrap();
    assert_eq!(&zh[s2], "第二句推导！");
}

#[test]
fn selection_ladder_climbs_word_pair_sentence_leaf_and_doc() {
    let mut m = model("Alpha (beta gamma) delta. Second sentence.\n\nOther paragraph.");
    let leaf0 = m.document().leaves().next().unwrap().id();
    let start_pos = BlockPosition::new(leaf0, 8); // inside "beta"
    let mut sel = BlockSelection::caret(start_pos);

    let text_of = |m: &BlockEditorModel, s: &BlockSelection| -> String {
        let r = m.doc().resolve_selection(s).unwrap();
        if r.start.block == r.end.block {
            m.doc().leaf_text(r.start.block).unwrap()[r.start.offset..r.end.offset].to_string()
        } else {
            "<multi>".to_string()
        }
    };

    sel = next_expanded_selection(m.doc(), &sel).unwrap();
    assert_eq!(text_of(&m, &sel), "beta");

    sel = next_expanded_selection(m.doc(), &sel).unwrap();
    assert_eq!(text_of(&m, &sel), "beta gamma");

    sel = next_expanded_selection(m.doc(), &sel).unwrap();
    assert_eq!(text_of(&m, &sel), "(beta gamma)");

    sel = next_expanded_selection(m.doc(), &sel).unwrap();
    assert_eq!(text_of(&m, &sel), "Alpha (beta gamma) delta.");

    sel = next_expanded_selection(m.doc(), &sel).unwrap();
    assert_eq!(text_of(&m, &sel), "Alpha (beta gamma) delta. Second sentence.");

    sel = next_expanded_selection(m.doc(), &sel).unwrap();
    assert_eq!(text_of(&m, &sel), "<multi>");
    assert_eq!(next_expanded_selection(m.doc(), &sel), None);
}
