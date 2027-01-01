//! Assisted annotation: character box proposals, reading-order suggestions, the quick-review
//! checklist (what still needs a person), review queues and progress metrics.
//!
//! Everything here only *proposes*. Proposals carry their provenance and stay unverified until a
//! person accepts them.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

use crate::geom::{self, P};
use crate::review;
use crate::schema::*;

pub const CHAR_ALGO: &str = "labeldesk.char_split";
pub const CHAR_ALGO_VERSION: &str = "1";

// ------------------------------------------------------------------ scripts and widths

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CharKind {
    Han,
    Kana,
    Hangul,
    Latin,
    Arabic,
    Hebrew,
    Cyrillic,
    Thai,
    Digit,
    Punct,
    Space,
    Wide,
    Other,
}

pub fn char_kind(c: char) -> CharKind {
    let u = c as u32;
    match u {
        _ if c.is_whitespace() => CharKind::Space,
        0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F => CharKind::Kana,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x20000..=0x2FFFF | 0xF900..=0xFAFF | 0x3005 => CharKind::Han,
        0xAC00..=0xD7AF | 0x1100..=0x11FF | 0x3130..=0x318F => CharKind::Hangul,
        0x0600..=0x06FF | 0x0750..=0x077F | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF => CharKind::Arabic,
        0x0590..=0x05FF => CharKind::Hebrew,
        0x0400..=0x04FF => CharKind::Cyrillic,
        0x0E00..=0x0E7F => CharKind::Thai,
        0x3000..=0x303F | 0xFF01..=0xFF0F | 0xFF1A..=0xFF20 | 0xFF3B..=0xFF40 | 0xFF5B..=0xFF65 | 0x2026 | 0x2025 => CharKind::Punct,
        0xFF10..=0xFF19 | 0xFF21..=0xFF3A | 0xFF41..=0xFF5A | 0x1F000..=0x1FAFF | 0x2600..=0x27BF => CharKind::Wide,
        _ if c.is_ascii_digit() => CharKind::Digit,
        _ if c.is_ascii_punctuation() || matches!(c, '¡' | '¿' | '«' | '»' | '“' | '”' | '‘' | '’' | '—' | '–') => CharKind::Punct,
        _ if c.is_alphabetic() && u < 0x0250 => CharKind::Latin,
        _ => CharKind::Other,
    }
}

fn is_punct(g: &str) -> bool {
    g.chars().next().is_some_and(|c| char_kind(c) == CharKind::Punct)
}

/// Language and script guessed from the text itself (None when the text does not say).
pub fn detect_script(text: &str) -> (Option<&'static str>, Option<&'static str>) {
    let mut n: BTreeMap<u8, usize> = BTreeMap::new();
    for c in text.chars() {
        let k = match char_kind(c) {
            CharKind::Kana => 1,
            CharKind::Han => 2,
            CharKind::Hangul => 3,
            CharKind::Latin => 4,
            CharKind::Arabic => 5,
            CharKind::Hebrew => 6,
            CharKind::Cyrillic => 7,
            CharKind::Thai => 8,
            _ => continue,
        };
        *n.entry(k).or_default() += 1;
    }
    let has = |k: u8| n.get(&k).copied().unwrap_or(0) > 0;
    if has(1) {
        ("ja".into(), "Jpan".into())
    } else if has(3) {
        (Some("ko"), Some(if has(2) { "Kore" } else { "Hang" }))
    } else if has(2) {
        (None, Some("Hani")) // Han only: Japanese and Chinese both possible
    } else if has(5) {
        (None, Some("Arab"))
    } else if has(6) {
        (Some("he"), Some("Hebr"))
    } else if has(7) {
        (None, Some("Cyrl"))
    } else if has(8) {
        (Some("th"), Some("Thai"))
    } else if has(4) {
        (None, Some("Latn"))
    } else {
        (None, None)
    }
}

/// Does a declared script agree with what the text shows?
pub fn script_compatible(declared: &str, detected: &str) -> bool {
    declared == detected
        || matches!((declared, detected), ("Jpan", "Hani") | ("Jpan", "Latn") | ("Hani", "Jpan") | ("Hans", "Hani") | ("Hant", "Hani") | ("Kore", "Hang") | ("Kore", "Hani") | ("Hang", "Kore"))
}

/// Relative advance of one grapheme cluster along the writing direction (full-width = 1).
pub fn advance(g: &str, vertical: bool, proportional: bool) -> f64 {
    let Some(c) = g.chars().next() else { return 0.0 };
    let k = char_kind(c);
    if vertical {
        return if k == CharKind::Space { 0.5 } else { 1.0 };
    }
    match k {
        CharKind::Han | CharKind::Kana | CharKind::Hangul | CharKind::Wide => {
            if (0xFF66..=0xFF9F).contains(&(c as u32)) { 0.5 } else { 1.0 }
        }
        CharKind::Punct if (c as u32) >= 0x3000 => 1.0,
        _ if !proportional => 0.6,
        CharKind::Space => 0.28,
        CharKind::Punct => match c {
            '.' | ',' | ':' | ';' | '!' | '\'' | '|' | '’' | '‘' => 0.28,
            '?' => 0.55,
            '—' => 1.0,
            '–' | '-' => 0.4,
            _ => 0.4,
        },
        CharKind::Digit => 0.56,
        CharKind::Latin => match c {
            'i' | 'j' | 'l' | 'I' => 0.26,
            'f' | 't' | 'r' => 0.34,
            'm' | 'M' => 0.86,
            'w' | 'W' => 0.8,
            'J' => 0.5,
            _ if c.is_uppercase() => 0.68,
            _ => 0.56,
        },
        _ => 0.6,
    }
}

// ------------------------------------------------------------------ character proposals

#[derive(Clone, Debug, PartialEq)]
pub struct CharProposal {
    pub text: String,
    pub span: [usize; 2],
    pub quad: [P; 4],
    /// Position in the source's frame: `[u0, v0, u1, v1]` fractions.
    pub cell: [f64; 4],
}

/// Cell borders chosen by a person, per row of the text: the fractions (0..1, in reading
/// progression) where each character ends and the next begins. `len = characters in row - 1`.
pub type Splits = Vec<Vec<f64>>;

pub enum Frame {
    /// Text frame quad (TL, TR, BR, BL): positions by bilinear interpolation.
    Quad([P; 4]),
    /// Rectified rectangle `rect` in a flattened space; `inv` maps flattened → image.
    Rect { rect: (P, P), inv: [f64; 9] },
}

impl Frame {
    pub fn at(&self, u: f64, v: f64) -> P {
        match self {
            Frame::Quad(q) => {
                let top = [q[0][0] + (q[1][0] - q[0][0]) * u, q[0][1] + (q[1][1] - q[0][1]) * u];
                let bot = [q[3][0] + (q[2][0] - q[3][0]) * u, q[3][1] + (q[2][1] - q[3][1]) * u];
                [top[0] + (bot[0] - top[0]) * v, top[1] + (bot[1] - top[1]) * v]
            }
            Frame::Rect { rect, inv } => {
                let p = [rect.0[0] + (rect.1[0] - rect.0[0]) * u, rect.0[1] + (rect.1[1] - rect.0[1]) * v];
                geom::apply_h(inv, p)
            }
        }
    }
}

fn own_corners(a: &Annotation) -> [P; 4] {
    a.geometry.corners().unwrap_or_else(|| {
        let (c, s, ang) = geom::min_area_rect(&a.geometry.outline());
        geom::order_quad(geom::rect_corners(c, s, ang))
    })
}

/// The homography to flatten this annotation: its own rectification or a flat surface it sits on.
fn flattening<'a>(a: &'a Annotation, page: &'a PageFile) -> Option<&'a Rectification> {
    if let Some(r) = &a.rectification {
        if geom::quad_order_ok(&r.source) {
            return Some(r);
        }
    }
    let mut cur = a.parent.as_deref();
    let mut guard = 0;
    while let (Some(id), true) = (cur, guard < 16) {
        let p = page.get(id)?;
        if let Some(r) = &p.rectification {
            if r.role == QuadRole::Surface && geom::quad_order_ok(&r.source) {
                return Some(r);
            }
        }
        cur = p.parent.as_deref();
        guard += 1;
    }
    None
}

pub fn frame_for(a: &Annotation, page: &PageFile) -> (Frame, &'static str) {
    let corners = own_corners(a);
    if let Some(r) = flattening(a, page) {
        let (w, h) = (r.target_size[0] as f64, r.target_size[1] as f64);
        let dst = [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]];
        if let (Some(hm), Some(inv)) = (geom::homography(&r.source, &dst), geom::homography(&dst, &r.source)) {
            let mapped: Vec<P> = corners.iter().map(|p| geom::apply_h(&hm, *p)).collect();
            let rect = geom::bounds(&mapped);
            if rect.1[0] - rect.0[0] > 1.0 && rect.1[1] - rect.0[1] > 1.0 {
                return (Frame::Rect { rect, inv }, "rectified");
            }
        }
    }
    let kind = if a.geometry.corners().is_some() { "quad" } else { "axis" };
    (Frame::Quad(corners), kind)
}

pub fn is_vertical(t: &Transcription) -> bool {
    matches!(t.writing_mode, WritingMode::VerticalRl | WritingMode::VerticalLr) || (t.writing_mode == WritingMode::Custom && matches!(t.direction, Direction::Ttb | Direction::Btt))
}

/// Rows (lines or columns, split at line breaks) with their global grapheme indices.
fn text_rows(text: &str) -> Vec<Vec<(usize, &str)>> {
    let mut rows: Vec<Vec<(usize, &str)>> = vec![Vec::new()];
    for (i, g) in text.graphemes(true).enumerate() {
        if g == "\n" || g == "\r\n" {
            rows.push(Vec::new());
        } else {
            rows.last_mut().unwrap().push((i, g));
        }
    }
    rows.retain(|r| !r.is_empty());
    rows
}

/// Upright runs in vertical text that share one cell side by side (tate-chu-yoko): numbers of
/// two or three half-width digits, and "!!", "!?", "?!", "??". Returns (start, length) in the row.
pub fn tcy_runs(row: &[(usize, &str)], vertical: bool) -> Vec<(usize, usize)> {
    if !vertical {
        return Vec::new();
    }
    let digit = |g: &str| g.len() == 1 && g.as_bytes()[0].is_ascii_digit();
    let mark = |g: &str| g == "!" || g == "?";
    let mut out = Vec::new();
    let mut i = 0;
    while i < row.len() {
        for (test, lens) in [(&digit as &dyn Fn(&str) -> bool, 2..=3usize), (&mark as &dyn Fn(&str) -> bool, 2..=2usize)] {
            let n = row[i..].iter().take_while(|(_, g)| test(g)).count();
            if n > 0 {
                if lens.contains(&n) {
                    out.push((i, n));
                }
                i += n - 1;
                break;
            }
        }
        i += 1;
    }
    out
}

/// The policy for one annotation: lines marked `monospace` get equal cells.
pub fn policy_for(a: &Annotation, policy: &CharPolicy) -> CharPolicy {
    CharPolicy { monospace: policy.monospace || a.attributes.contains("monospace"), ..policy.clone() }
}

fn row_advances(row: &[(usize, &str)], vertical: bool, policy: &CharPolicy) -> Vec<f64> {
    let mut adv: Vec<f64> = row.iter().map(|(_, g)| if policy.monospace { 1.0 } else { advance(g, vertical, policy.proportional_latin) }).collect();
    for (start, n) in tcy_runs(row, vertical) {
        for a in &mut adv[start..start + n] {
            *a = 1.0 / n as f64;
        }
    }
    adv
}

/// Where the cells of each row end by default (estimated character widths).
pub fn default_splits(t: &Transcription, policy: &CharPolicy) -> Splits {
    let vertical = is_vertical(t);
    text_rows(&t.text)
        .iter()
        .map(|row| {
            let adv = row_advances(row, vertical, policy);
            let total: f64 = adv.iter().sum::<f64>().max(1e-9);
            let mut s = 0.0;
            adv[..adv.len().saturating_sub(1)]
                .iter()
                .map(|w| {
                    s += w;
                    s / total
                })
                .collect()
        })
        .collect()
}

/// Do these splits still fit this text (same rows, same number of characters)?
pub fn splits_fit(t: &Transcription, splits: &Splits) -> bool {
    let rows = text_rows(&t.text);
    rows.len() == splits.len() && rows.iter().zip(splits).all(|(r, s)| s.len() + 1 == r.len())
}

fn reversed(t: &Transcription) -> bool {
    if is_vertical(t) { t.direction == Direction::Btt } else { t.direction == Direction::Rtl }
}

/// Cross-axis band of row `k` of `n` (0..1 across the writing direction).
fn row_band(t: &Transcription, k: usize, n: usize) -> (f64, f64) {
    let (k, n) = (k as f64, n.max(1) as f64);
    if is_vertical(t) && t.writing_mode != WritingMode::VerticalLr { (1.0 - (k + 1.0) / n, 1.0 - k / n) } else { (k / n, (k + 1.0) / n) }
}

/// Map a progression interval and cross band to a cell `[u0, v0, u1, v1]` in the frame.
fn to_cell(t: &Transcription, along: (f64, f64), band: (f64, f64)) -> [f64; 4] {
    let (a0, a1) = if reversed(t) { (1.0 - along.1, 1.0 - along.0) } else { along };
    if is_vertical(t) { [band.0, a0, band.1, a1] } else { [a0, band.0, a1, band.1] }
}

pub fn cell_quad(frame: &Frame, c: [f64; 4]) -> [P; 4] {
    [frame.at(c[0], c[1]), frame.at(c[2], c[1]), frame.at(c[2], c[3]), frame.at(c[0], c[3])].map(|p| [geom::r2(p[0]), geom::r2(p[1])])
}

/// Split an annotation's transcription into provisional character boxes that follow its geometry
/// (and the perspective of its flat surface when one is known). Returns the proposals and the frame used.
pub fn propose_chars(a: &Annotation, page: &PageFile, policy: &CharPolicy) -> (Vec<CharProposal>, &'static str) {
    propose_chars_split(a, page, policy, None)
}

/// Like [`propose_chars`], with cell borders chosen by a person when `splits` fits the text.
pub fn propose_chars_split(a: &Annotation, page: &PageFile, policy: &CharPolicy, splits: Option<&Splits>) -> (Vec<CharProposal>, &'static str) {
    let Some(t) = &a.transcription else { return (Vec::new(), "") };
    if t.text.trim().is_empty() {
        return (Vec::new(), "");
    }
    let policy = &policy_for(a, policy);
    let (frame, kind) = frame_for(a, page);
    let rows = text_rows(&t.text);
    let splits = match splits {
        Some(s) if splits_fit(t, s) => s.clone(),
        _ => default_splits(t, policy),
    };
    let vertical = is_vertical(t);
    let mut out = Vec::new();
    for (k, row) in rows.iter().enumerate() {
        let band = row_band(t, k, rows.len());
        let mut edges = vec![0.0];
        edges.extend(splits[k].iter().copied());
        edges.push(1.0);
        let runs = tcy_runs(row, vertical);
        for (j, (i, g)) in row.iter().enumerate() {
            let skip = (policy.skip_spaces && g.trim().is_empty()) || (policy.skip_punctuation && is_punct(g));
            if skip {
                continue;
            }
            let cell = match runs.iter().find(|(s, n)| (*s..s + n).contains(&j)) {
                // one shared cell, split side by side, read left to right
                Some(&(s, n)) => {
                    let c = to_cell(t, (edges[s], edges[s + n]), band);
                    let w = (c[2] - c[0]) / n as f64;
                    let x0 = c[0] + w * (j - s) as f64;
                    [x0, c[1], x0 + w, c[3]]
                }
                None => to_cell(t, (edges[j], edges[j + 1]), band),
            };
            out.push(CharProposal { text: g.to_string(), span: [*i, i + 1], quad: cell_quad(&frame, cell), cell });
        }
    }
    (out, kind)
}

/// A draggable border between two character cells.
#[derive(Clone, Debug, PartialEq)]
pub enum CellBorder {
    /// Between previewed cells `idx` and `idx + 1` of row `row`.
    Preview { row: usize, idx: usize },
    /// Between two existing character boxes (first, second in reading order).
    Pair { first: String, second: String },
}

/// Borders of the previewed cells as image-space segments.
pub fn preview_borders(a: &Annotation, page: &PageFile, policy: &CharPolicy, splits: Option<&Splits>) -> Vec<(CellBorder, P, P)> {
    let Some(t) = &a.transcription else { return Vec::new() };
    let policy = &policy_for(a, policy);
    let (frame, _) = frame_for(a, page);
    let rows = text_rows(&t.text);
    let splits = match splits {
        Some(s) if splits_fit(t, s) => s.clone(),
        _ => default_splits(t, policy),
    };
    let mut out = Vec::new();
    for (k, row_splits) in splits.iter().enumerate() {
        let band = row_band(t, k, rows.len());
        let runs = tcy_runs(&rows[k], is_vertical(t));
        for (idx, &x) in row_splits.iter().enumerate() {
            // no border inside a shared (tate-chu-yoko) cell
            if runs.iter().any(|(s, n)| idx >= *s && idx + 1 < s + n) {
                continue;
            }
            let c = to_cell(t, (x, x), band);
            out.push((CellBorder::Preview { row: k, idx }, frame.at(c[0], c[1]), frame.at(c[2], c[3])));
        }
    }
    out
}

/// Borders between consecutive character boxes of a line that remember their cell.
pub fn child_borders(page: &PageFile, line: &Annotation) -> Vec<(CellBorder, P, P)> {
    let Some(t) = &line.transcription else { return Vec::new() };
    let (frame, _) = frame_for(line, page);
    let mut kids: Vec<(&Annotation, [f64; 4], usize)> = chars_of(page, &line.id)
        .into_iter()
        .filter_map(|c| c.provenance.heuristic.as_ref().and_then(|h| h.cell.map(|cell| (c, cell, h.span[0]))))
        .collect();
    kids.sort_by_key(|k| k.2);
    let vertical = is_vertical(t);
    let mut out = Vec::new();
    for w in kids.windows(2) {
        let ((a, ca, _), (b, cb, _)) = (&w[0], &w[1]);
        // same row: same cross band
        let same = if vertical { (ca[0] - cb[0]).abs() < 1e-3 } else { (ca[1] - cb[1]).abs() < 1e-3 };
        if !same {
            continue;
        }
        let x = border_of(t, ca);
        let c = if vertical { [ca[0], x, ca[2], x] } else { [x, ca[1], x, ca[3]] };
        out.push((CellBorder::Pair { first: a.id.clone(), second: b.id.clone() }, frame.at(c[0], c[1]), frame.at(c[2], c[3])));
    }
    out
}

/// Frame coordinate where a cell ends in reading progression.
fn border_of(t: &Transcription, c: &[f64; 4]) -> f64 {
    match (is_vertical(t), reversed(t)) {
        (true, false) => c[3],
        (true, true) => c[1],
        (false, false) => c[2],
        (false, true) => c[0],
    }
}

/// Position of an image point in an annotation's frame as `(u, v)` fractions.
pub fn frame_unit(a: &Annotation, page: &PageFile, p: P) -> Option<(f64, f64)> {
    let (frame, _) = frame_for(a, page);
    let unit = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let corners = [frame.at(0.0, 0.0), frame.at(1.0, 0.0), frame.at(1.0, 1.0), frame.at(0.0, 1.0)];
    let h = geom::homography(&corners, &unit)?;
    let q = geom::apply_h(&h, p);
    Some((q[0], q[1]))
}

/// Progression fraction (0..1 in reading order) of an image point along a line.
pub fn progression_at(a: &Annotation, page: &PageFile, p: P) -> Option<f64> {
    let t = a.transcription.as_ref()?;
    let (u, v) = frame_unit(a, page, p)?;
    let x = if is_vertical(t) { v } else { u };
    Some(if reversed(t) { 1.0 - x } else { x })
}

/// Move a previewed border to progression fraction `x`, keeping every cell at least 2% long.
pub fn move_split(splits: &mut Splits, row: usize, idx: usize, x: f64) {
    let Some(r) = splits.get_mut(row) else { return };
    if idx >= r.len() {
        return;
    }
    let lo = if idx == 0 { 0.0 } else { r[idx - 1] } + 0.02;
    let hi = if idx + 1 >= r.len() { 1.0 } else { r[idx + 1] } - 0.02;
    if lo < hi {
        r[idx] = x.clamp(lo, hi);
    }
}

/// Move the border between two existing character boxes to progression fraction `x`.
pub fn move_pair_border(page: &mut PageFile, line_id: &str, first: &str, second: &str, x: f64) {
    let Some(line) = page.get(line_id).cloned() else { return };
    let Some(t) = line.transcription.clone() else { return };
    let (frame, _) = frame_for(&line, page);
    let cell = |page: &PageFile, id: &str| page.get(id).and_then(|c| c.provenance.heuristic.as_ref()).and_then(|h| h.cell);
    let (Some(ca), Some(cb)) = (cell(page, first), cell(page, second)) else { return };
    let vertical = is_vertical(&t);
    let rev = reversed(&t);
    // progression intervals of both cells
    let prog = |c: &[f64; 4]| {
        let (a0, a1) = if vertical { (c[1], c[3]) } else { (c[0], c[2]) };
        if rev { (1.0 - a1, 1.0 - a0) } else { (a0, a1) }
    };
    let (pa, pb) = (prog(&ca), prog(&cb));
    let x = x.clamp(pa.0 + 0.02, pb.1 - 0.02);
    if pa.0 + 0.02 > pb.1 - 0.02 {
        return;
    }
    let band = if vertical { (ca[0], ca[2]) } else { (ca[1], ca[3]) };
    let band_b = if vertical { (cb[0], cb[2]) } else { (cb[1], cb[3]) };
    let na = to_cell(&t, (pa.0, x), band);
    let nb = to_cell(&t, (x, pb.1), band_b);
    for (id, c) in [(first, na), (second, nb)] {
        if let Some(ch) = page.get_mut(id) {
            ch.geometry = normalize_shape(Geometry::Quad { points: cell_quad(&frame, c) });
            if let Some(h) = &mut ch.provenance.heuristic {
                h.cell = Some(c.map(|v| (v * 1e5).round() / 1e5));
            }
        }
    }
}

/// Character annotations made from the proposals, marked as heuristic and unverified.
pub fn char_annotations(a: &Annotation, page: &PageFile, cfg: &ProjectConfig, user: &str, now: &str) -> Vec<Annotation> {
    char_annotations_split(a, page, cfg, user, now, None)
}

pub fn char_annotations_split(a: &Annotation, page: &PageFile, cfg: &ProjectConfig, user: &str, now: &str, splits: Option<&Splits>) -> Vec<Annotation> {
    let (props, frame) = propose_chars_split(a, page, &cfg.quick.chars, splits);
    let t = a.transcription.clone().unwrap_or_default();
    props
        .into_iter()
        .enumerate()
        .map(|(k, p)| {
            let mut c = Annotation::new(crate::util::new_id("a"), Level::Char, &a.page_id, normalize_shape(Geometry::Quad { points: p.quad }), user, now);
            c.parent = Some(a.id.clone());
            c.classes = a.classes.clone();
            c.transcription = Some(Transcription {
                text: p.text.clone(),
                language: t.language.clone(),
                script: t.script.clone(),
                writing_mode: t.writing_mode,
                direction: t.direction,
                ..Default::default()
            });
            c.reading_order = Some(k as u32 + 1);
            c.reading = Some(ReadingInfo { source: Some(OrderSource::Suggested), ..Default::default() });
            c.provenance = Provenance {
                origin: Origin::Heuristic,
                ai: None,
                fields: [("geometry", FieldState::HeuristicProposal), ("transcription", FieldState::HeuristicProposal), ("reading_order", FieldState::Inferred)]
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect(),
                heuristic: Some(HeuristicOrigin {
                    algorithm: CHAR_ALGO.into(),
                    version: CHAR_ALGO_VERSION.into(),
                    source: a.id.clone(),
                    source_text: t.text.clone(),
                    source_transcription_revision: a.revision,
                    parent_geometry_revision: a.revision,
                    span: p.span,
                    frame: frame.into(),
                    cell: Some(p.cell.map(|x| (x * 1e5).round() / 1e5)),
                    pinned: false,
                }),
            };
            c.review.state = ReviewState::AiProposed;
            c
        })
        .collect()
}

pub fn chars_of<'a>(page: &'a PageFile, id: &str) -> Vec<&'a Annotation> {
    page.annotations.iter().filter(|c| c.level == Level::Char && c.parent.as_deref() == Some(id)).collect()
}

/// Proposal not yet touched by anyone (safe to replace).
pub fn untouched_proposal(c: &Annotation) -> bool {
    c.provenance.origin == Origin::Heuristic && c.provenance.fields.get("geometry") == Some(&FieldState::HeuristicProposal) && c.review.state == ReviewState::AiProposed
}

/// Why a heuristic character box no longer matches its source, if it doesn't.
pub fn stale_reason(page: &PageFile, c: &Annotation) -> Option<String> {
    let h = c.provenance.heuristic.as_ref().filter(|h| h.algorithm == CHAR_ALGO)?;
    let Some(src) = page.get(&h.source) else { return Some("its line was deleted".into()) };
    if src.text() != h.source_text {
        return Some(format!("the line's text changed from “{}”", h.source_text));
    }
    let (lo, hi) = c.geometry.bounds();
    let centre = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
    if !src.geometry.contains(centre, 2.0) {
        return Some("it no longer lies inside its line".into());
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CharStatus {
    /// No character boxes yet; `n` would be proposed.
    None(usize),
    /// Heuristic proposals nobody accepted yet.
    Proposed(usize),
    Stale(usize),
    Done(usize),
}

pub fn char_status(page: &PageFile, a: &Annotation, cfg: &ProjectConfig) -> CharStatus {
    let kids = chars_of(page, &a.id);
    if kids.is_empty() {
        return CharStatus::None(propose_chars(a, page, &cfg.quick.chars).0.len());
    }
    let stale = kids.iter().filter(|c| stale_reason(page, c).is_some()).count();
    if stale > 0 {
        return CharStatus::Stale(stale);
    }
    let pending = kids.iter().filter(|c| c.review.state == ReviewState::AiProposed && c.provenance.origin == Origin::Heuristic).count();
    if pending > 0 { CharStatus::Proposed(pending) } else { CharStatus::Done(kids.len()) }
}

/// (Re)generate character proposals for one annotation. Boxes a person touched are kept; only
/// untouched proposals are replaced, and only spans not covered by kept boxes are proposed again.
/// Returns (added, kept, removed).
pub fn regenerate_chars(page: &mut PageFile, id: &str, cfg: &ProjectConfig, user: &str, now: &str) -> (usize, usize, usize) {
    regenerate_chars_split(page, id, cfg, user, now, None)
}

/// [`regenerate_chars`] using cell borders a person chose in the preview.
pub fn regenerate_chars_split(page: &mut PageFile, id: &str, cfg: &ProjectConfig, user: &str, now: &str, splits: Option<&Splits>) -> (usize, usize, usize) {
    let Some(a) = page.get(id).cloned() else { return (0, 0, 0) };
    let before = page.annotations.len();
    page.annotations.retain(|c| !(c.level == Level::Char && c.parent.as_deref() == Some(id) && untouched_proposal(c)));
    let removed = before - page.annotations.len();
    let graphemes: Vec<&str> = a.text().graphemes(true).collect();
    let mut covered = BTreeSet::new();
    let kept: Vec<Annotation> = chars_of(page, id).into_iter().cloned().collect();
    for c in &kept {
        match &c.provenance.heuristic {
            Some(h) if h.span[1] <= graphemes.len() && graphemes[h.span[0]..h.span[1]].concat() == c.text() => {
                covered.extend(h.span[0]..h.span[1]);
            }
            _ => {
                if let Some(i) = c.reading_order.map(|r| r as usize - 1).filter(|i| graphemes.get(*i) == Some(&c.text())) {
                    covered.insert(i);
                }
            }
        }
    }
    let new: Vec<Annotation> = char_annotations_split(&a, page, cfg, user, now, splits)
        .into_iter()
        .filter(|c| c.provenance.heuristic.as_ref().is_some_and(|h| !covered.contains(&h.span[0])))
        .collect();
    let added = new.len();
    page.annotations.extend(new);
    // number all children by their position in the text
    let mut kids: Vec<(usize, String)> = page
        .annotations
        .iter()
        .filter(|c| c.level == Level::Char && c.parent.as_deref() == Some(id))
        .map(|c| (c.provenance.heuristic.as_ref().map(|h| h.span[0]).or(c.reading_order.map(|r| r as usize)).unwrap_or(usize::MAX), c.id.clone()))
        .collect();
    kids.sort();
    for (k, (_, cid)) in kids.iter().enumerate() {
        if let Some(c) = page.get_mut(cid) {
            if !manual_order(c) {
                c.reading_order = Some(k as u32 + 1);
            }
        }
    }
    (added, kept.len(), removed)
}

/// Accept heuristic character boxes as drafts: still not verified, but owned by a person now.
pub fn accept_chars(page: &mut PageFile, id: &str, user: &str, now: &str) -> usize {
    let ids: Vec<String> = chars_of(page, id).iter().filter(|c| c.review.state == ReviewState::AiProposed).map(|c| c.id.clone()).collect();
    for cid in &ids {
        if let Some(c) = page.get_mut(cid) {
            review::accept_ai(c, user, now);
        }
    }
    ids.len()
}

// ------------------------------------------------------------------ reading order

pub fn manual_order(a: &Annotation) -> bool {
    a.reading_order.is_some() && a.reading.as_ref().and_then(|r| r.source) != Some(OrderSource::Suggested)
}

fn parse_dir(s: &str) -> Option<Direction> {
    match s.trim().to_lowercase().as_str() {
        "rtl" | "right-to-left" | "right_to_left" => Some(Direction::Rtl),
        "ltr" | "left-to-right" | "left_to_right" => Some(Direction::Ltr),
        _ => None,
    }
}

/// Page reading direction: the page's source setting, else the project default.
pub fn page_direction(source: Option<&SourceInfo>, cfg: &ProjectConfig) -> Direction {
    source.and_then(|s| parse_dir(&s.reading_direction)).unwrap_or(cfg.reading.page_direction)
}

fn region_progression(page: &PageFile, parent: Option<&str>, page_dir: Direction) -> Direction {
    let mut cur = parent;
    let mut guard = 0;
    while let (Some(id), true) = (cur, guard < 16) {
        let Some(p) = page.get(id) else { break };
        if let Some(d) = p.reading.as_ref().and_then(|r| r.progression) {
            return d;
        }
        cur = p.parent.as_deref();
        guard += 1;
    }
    page_dir
}

fn region_writing(page: &PageFile, items: &[&Annotation], parent: Option<&str>, cfg: &ProjectConfig) -> (WritingMode, Direction) {
    let mut votes: BTreeMap<(u8, u8), usize> = BTreeMap::new();
    for a in items {
        if let Some(t) = &a.transcription {
            *votes.entry((t.writing_mode as u8, t.direction as u8)).or_default() += 1;
        }
    }
    if let Some((&(wm, d), _)) = votes.iter().max_by_key(|(_, n)| **n) {
        return (WritingMode::ALL[wm as usize], Direction::ALL[d as usize]);
    }
    let mut cur = parent;
    while let Some(id) = cur {
        let Some(p) = page.get(id) else { break };
        if let Some(wm) = p.reading.as_ref().and_then(|r| r.writing_mode) {
            return (wm, cfg.default_direction);
        }
        cur = p.parent.as_deref();
    }
    (cfg.default_writing_mode, cfg.default_direction)
}

type R = (P, P);

fn overlap_1d(a0: f64, a1: f64, b0: f64, b1: f64) -> f64 {
    (a1.min(b1) - a0.max(b0)).max(0.0)
}

/// Group items into bands along one axis (rows: axis 1 = y; columns: axis 0 = x).
fn bands(items: &[(String, R)], axis: usize) -> Vec<Vec<(String, R)>> {
    let mut sorted = items.to_vec();
    sorted.sort_by(|a, b| a.1.0[axis].total_cmp(&b.1.0[axis]));
    let mut out: Vec<(f64, f64, f64, Vec<(String, R)>)> = Vec::new();
    for it in sorted {
        let (lo, hi) = (it.1.0[axis], it.1.1[axis]);
        let size = hi - lo;
        match out.iter_mut().find(|b| overlap_1d(b.0, b.1, lo, hi) >= 0.5 * size.min(b.2)) {
            Some(b) => {
                b.0 = b.0.min(lo);
                b.1 = b.1.max(hi);
                b.2 = b.2.min(size);
                b.3.push(it);
            }
            None => out.push((lo, hi, size, vec![it])),
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.into_iter().map(|b| b.3).collect()
}

fn centre(r: &R) -> P {
    [(r.0[0] + r.1[0]) / 2.0, (r.0[1] + r.1[1]) / 2.0]
}

/// Order blocks (panels, bubbles, regions) by the layout strategy.
///
/// Rows and columns work by cutting the area recursively along clear gaps (a line that crosses
/// no block, allowing a small overlap): `Tiers` cuts into rows first (ordinary pages: a row of
/// panels read across before the next row), `Columns` into columns first (4-koma: a strip read
/// down before the next strip), then each part the other way, and so on. Parts that can't be
/// cut are ordered by their distance from the reading start.
fn order_blocks(items: &[(String, R)], dir: Direction, strategy: OrderStrategy) -> Vec<String> {
    match strategy {
        OrderStrategy::Tiers => xy_cut(items, dir, false),
        OrderStrategy::Columns => xy_cut(items, dir, true),
        OrderStrategy::Position => by_position(items, dir),
    }
}

#[cfg(test)]
pub fn order_blocks_for_test(items: &[(String, R)], dir: Direction, strategy: OrderStrategy) -> Vec<String> {
    order_blocks(items, dir, strategy)
}

fn by_position(items: &[(String, R)], dir: Direction) -> Vec<String> {
    let rtl = dir == Direction::Rtl;
    let mut v = items.to_vec();
    let max_x = v.iter().map(|x| x.1.1[0]).fold(0.0, f64::max);
    let start = |r: &R| if rtl { [max_x - r.1[0], r.0[1]] } else { [r.0[0], r.0[1]] };
    v.sort_by(|a, b| {
        let (pa, pb) = (start(&a.1), start(&b.1));
        (pa[0] * pa[0] + pa[1] * pa[1]).total_cmp(&(pb[0] * pb[0] + pb[1] * pb[1]))
    });
    v.into_iter().map(|x| x.0).collect()
}

/// Split items into groups along one axis (0: columns by x, 1: rows by y) where a gap (or an
/// overlap of at most `tol`) separates them. Groups come in increasing coordinate.
fn cut_groups(items: &[(String, R)], axis: usize) -> Vec<Vec<(String, R)>> {
    let mut v = items.to_vec();
    v.sort_by(|a, b| a.1.0[axis].total_cmp(&b.1.0[axis]));
    let lo = v.iter().map(|x| x.1.0[axis]).fold(f64::MAX, f64::min);
    let hi = v.iter().map(|x| x.1.1[axis]).fold(f64::MIN, f64::max);
    let tol = ((hi - lo) * 0.012).max(6.0);
    let mut out: Vec<(f64, Vec<(String, R)>)> = Vec::new();
    for it in v {
        match out.last_mut() {
            Some((end, g)) if it.1.0[axis] < *end - tol => {
                *end = end.max(it.1.1[axis]);
                g.push(it);
            }
            _ => {
                let end = it.1.1[axis];
                out.push((end, vec![it]));
            }
        }
    }
    out.into_iter().map(|x| x.1).collect()
}

fn xy_cut(items: &[(String, R)], dir: Direction, columns_first: bool) -> Vec<String> {
    if items.len() <= 1 {
        return items.iter().map(|x| x.0.clone()).collect();
    }
    let rtl = dir == Direction::Rtl;
    let axes = if columns_first { [0, 1] } else { [1, 0] };
    for axis in axes {
        let mut groups = cut_groups(items, axis);
        if columns_first && axis == 1 && groups.len() > 1 {
            // rows that share their columns make one block of strips (a 2×2 block under a wide
            // panel is read column by column, not row by row)
            let mut merged: Vec<Vec<(String, R)>> = Vec::new();
            for g in groups {
                if let Some(last) = merged.last_mut() {
                    let mut both = last.clone();
                    both.extend(g.iter().cloned());
                    if cut_groups(last, 0).len() > 1 && cut_groups(&g, 0).len() > 1 && cut_groups(&both, 0).len() > 1 {
                        *last = both;
                        continue;
                    }
                }
                merged.push(g);
            }
            groups = merged;
        }
        if groups.len() > 1 {
            if axis == 0 && rtl {
                groups.reverse();
            }
            // each part is cut again, columns first again for 4-koma strips
            return groups.iter().flat_map(|g| xy_cut(g, dir, columns_first)).collect();
        }
    }
    by_position(items, dir)
}

/// Order lines or columns of text by their writing mode.
fn order_lines(items: &[(String, R)], wm: WritingMode, dir: Direction) -> Vec<String> {
    match wm {
        WritingMode::VerticalRl | WritingMode::VerticalLr => {
            let mut cols = bands(items, 0);
            if wm == WritingMode::VerticalRl {
                cols.reverse();
            }
            cols.into_iter()
                .flat_map(|mut c| {
                    c.sort_by(|a, b| a.1.0[1].total_cmp(&b.1.0[1]));
                    // two set side by side on one row of the column (縦中横, "12"): left first
                    for _ in 0..c.len() {
                        for k in 0..c.len().saturating_sub(1) {
                            let (a, b) = (&c[k].1, &c[k + 1].1);
                            let overlap = (a.1[1].min(b.1[1]) - a.0[1].max(b.0[1])).max(0.0);
                            if overlap > 0.5 * (a.1[1] - a.0[1]).min(b.1[1] - b.0[1]) && b.0[0] < a.0[0] {
                                c.swap(k, k + 1);
                            }
                        }
                    }
                    c.into_iter().map(|x| x.0)
                })
                .collect()
        }
        _ => order_blocks(items, if dir == Direction::Rtl { Direction::Rtl } else { Direction::Ltr }, OrderStrategy::Tiers),
    }
}

/// Order characters along their line (through the flattening homography when there is one).
fn order_chars(page: &PageFile, parent: Option<&Annotation>, items: &[&Annotation]) -> Vec<String> {
    let Some(line) = parent else {
        return items.iter().map(|a| a.id.clone()).collect();
    };
    let t = line.transcription.clone().unwrap_or_default();
    let vertical = is_vertical(&t);
    let q = own_corners(line);
    let flat = flattening(line, page).and_then(|r| {
        let (w, h) = (r.target_size[0] as f64, r.target_size[1] as f64);
        geom::homography(&r.source, &[[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]])
    });
    let axis = if vertical { [q[3][0] - q[0][0], q[3][1] - q[0][1]] } else { [q[1][0] - q[0][0], q[1][1] - q[0][1]] };
    let key = |a: &Annotation| {
        let (lo, hi) = a.geometry.bounds();
        let c = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
        let k = match &flat {
            Some(h) => {
                let p = geom::apply_h(h, c);
                if vertical { p[1] } else { p[0] }
            }
            None => (c[0] - q[0][0]) * axis[0] + (c[1] - q[0][1]) * axis[1],
        };
        let rev = if vertical { t.direction == Direction::Btt } else { t.direction == Direction::Rtl };
        if rev { -k } else { k }
    };
    let mut v: Vec<&&Annotation> = items.iter().collect();
    v.sort_by(|a, b| key(a).total_cmp(&key(b)));
    v.into_iter().map(|a| a.id.clone()).collect()
}

/// The order a model read these labels in, when one run found them all (charspot reads a region
/// line by line, each line's characters in order): kept when its lines are taken away.
fn model_sequence(items: &[&Annotation]) -> Option<Vec<String>> {
    let run = items.first()?.provenance.ai.as_ref()?.run_id.clone();
    let mut v: Vec<(usize, String)> = Vec::new();
    for a in items {
        let ai = a.provenance.ai.as_ref().filter(|x| x.run_id == run)?;
        v.push((ai.prediction, a.id.clone()));
    }
    v.sort();
    Some(v.into_iter().map(|x| x.1).collect())
}

/// The layout's order, with the labels one model run found (the run that found most of them)
/// put back in the order it read them: they keep the places the layout gives them as a group,
/// taken in the model's order; the others stay where the layout puts them.
fn with_model_order(items: &[&Annotation], layout: Vec<String>) -> Vec<String> {
    let mut runs: BTreeMap<&str, Vec<(usize, &str)>> = BTreeMap::new();
    for a in items {
        if let Some(ai) = &a.provenance.ai {
            runs.entry(ai.run_id.as_str()).or_default().push((ai.prediction, a.id.as_str()));
        }
    }
    let Some(mut best) = runs.into_values().max_by_key(|v| v.len()).filter(|v| v.len() >= 2) else { return layout };
    best.sort();
    let mine: BTreeSet<&str> = best.iter().map(|x| x.1).collect();
    let mut next = best.iter().map(|x| x.1.to_string());
    layout.into_iter().map(|id| if mine.contains(id.as_str()) { next.next().unwrap_or(id) } else { id }).collect()
}

/// The writing characters outside any line follow, from how they are laid out: fewer columns
/// than rows is vertical writing, fewer rows than columns horizontal; a tie keeps `fallback`.
fn loose_flow(rects: &[(String, R)], fallback: WritingMode) -> WritingMode {
    let (cols, rows) = (bands(rects, 0).len(), bands(rects, 1).len());
    let vmode = if fallback == WritingMode::VerticalLr { WritingMode::VerticalLr } else { WritingMode::VerticalRl };
    if cols < rows {
        vmode
    } else if rows < cols {
        WritingMode::HorizontalTb
    } else {
        fallback
    }
}

/// The writing a label's contents follow when its direction was confirmed, else the project's.
fn confirmed_writing(a: Option<&Annotation>, cfg: &ProjectConfig) -> (WritingMode, Direction) {
    a.filter(|x| x.checks.get("direction").is_some_and(|c| c.state == CheckState::Confirmed)).and_then(|x| x.transcription.as_ref()).map(|t| (t.writing_mode, t.direction)).unwrap_or((cfg.default_writing_mode, cfg.default_direction))
}

/// Suggested order of every sibling group: ((parent, level), ordered ids).
pub fn suggested_sequences(page: &PageFile, cfg: &ProjectConfig, page_dir: Direction) -> Vec<((Option<String>, Level), Vec<String>)> {
    suggested_sequences_in(page, cfg, page_dir, None)
}

/// Like [`suggested_sequences`], optionally for one sibling group only (much cheaper).
pub fn suggested_sequences_in(page: &PageFile, cfg: &ProjectConfig, page_dir: Direction, only: Option<(&Option<String>, Level)>) -> Vec<((Option<String>, Level), Vec<String>)> {
    // one sequence per parent, whatever the levels inside it (a balloon's regions and its free
    // lines are read in one order); characters keep their own order inside their line.
    // The key's level is `Char` for characters, else the coarsest level in the group.
    let mut groups: BTreeMap<(Option<String>, bool), Vec<&Annotation>> = BTreeMap::new();
    for a in &page.annotations {
        if a.level == Level::Page || !in_sequence(page, a, cfg) {
            continue;
        }
        if let Some((p, l)) = only {
            if &a.parent != p || (a.level == Level::Char) != (l == Level::Char) {
                continue;
            }
        }
        groups.entry((a.parent.clone(), a.level == Level::Char)).or_default().push(a);
    }
    let mut out = Vec::new();
    for ((parent, chars), items) in groups {
        let parent_ann = parent.as_deref().and_then(|p| page.get(p));
        if parent_ann.and_then(|p| p.reading.as_ref()).and_then(|r| r.mark) == Some(OrderMark::Unordered) {
            continue;
        }
        let rects: Vec<(String, R)> = items.iter().map(|a| (a.id.clone(), a.geometry.bounds())).collect();
        let level = if chars { Level::Char } else { items.iter().map(|a| a.level).min_by_key(|l| l.rank()).unwrap_or(Level::Line) };
        let seq = if chars && parent_ann.is_some_and(|p| !matches!(p.level, Level::Line | Level::Word)) {
            // characters straight in a region (no line yet): read in columns or rows, as they lie,
            // and those a model read in the order it read them (line by line, before its lines
            // were taken away)
            let (wm0, d0) = confirmed_writing(parent_ann, cfg);
            let wm = loose_flow(&rects, wm0);
            let d = if wm == WritingMode::HorizontalTb { if d0 == Direction::Rtl { Direction::Rtl } else { Direction::Ltr } } else { Direction::Ttb };
            with_model_order(&items, order_lines(&rects, wm, d))
        } else if chars {
            // a line's characters: the order the model read them in (robust to slanted and
            // distorted lines), the layout for the others
            with_model_order(&items, order_chars(page, parent_ann, &items))
        } else if items.iter().any(|a| matches!(a.level, Level::Line | Level::Word)) {
            // text read line by line (with any regions beside the lines, in the same flow)
            let lines: Vec<&Annotation> = items.iter().copied().filter(|a| matches!(a.level, Level::Line | Level::Word)).collect();
            let (wm, d) = region_writing(page, &lines, parent.as_deref(), cfg);
            order_lines(&rects, wm, d)
        } else {
            // panels follow the page's own layout when it has one
            let strategy = if items.iter().any(|a| a.level == Level::Panel) { page.panel_layout.unwrap_or(cfg.reading.strategy) } else { cfg.reading.strategy };
            order_blocks(&rects, region_progression(page, parent.as_deref(), page_dir), strategy)
        };
        out.push(((parent, level), seq));
    }
    out
}

/// Reading-order numbers for items without a manual order. Manual numbers stay fixed;
/// suggested items fill the free numbers in layout order.
pub fn suggest_order(page: &PageFile, cfg: &ProjectConfig, page_dir: Direction) -> Vec<(String, u32)> {
    suggest_order_in(page, cfg, page_dir, None)
}

/// Suggested number for one annotation, looking only at its own sibling group.
pub fn suggest_order_for(page: &PageFile, cfg: &ProjectConfig, page_dir: Direction, a: &Annotation) -> Option<u32> {
    suggest_order_in(page, cfg, page_dir, Some((&a.parent, a.level))).into_iter().find(|x| x.0 == a.id).map(|x| x.1)
}

fn suggest_order_in(page: &PageFile, cfg: &ProjectConfig, page_dir: Direction, only: Option<(&Option<String>, Level)>) -> Vec<(String, u32)> {
    let index: std::collections::HashMap<&str, &Annotation> = page.annotations.iter().map(|a| (a.id.as_str(), a)).collect();
    let mut out = Vec::new();
    for (_, seq) in suggested_sequences_in(page, cfg, page_dir, only) {
        let used: BTreeSet<u32> = seq.iter().filter_map(|id| index.get(id.as_str())).filter(|a| manual_order(a)).filter_map(|a| a.reading_order).collect();
        let mut next = 1;
        for id in &seq {
            let a = index[id.as_str()];
            if manual_order(a) {
                continue;
            }
            while used.contains(&next) {
                next += 1;
            }
            if a.reading_order != Some(next) {
                out.push((id.clone(), next));
            }
            next += 1;
        }
    }
    out
}

/// Read this page's panels with another layout: the panels' order (and the order of what sits
/// beside them at the page's top level) is suggested again from that layout, replacing the one
/// they had. Returns how many labels changed.
pub fn relayout_panels(page: &mut PageFile, cfg: &ProjectConfig, page_dir: Direction, layout: Option<OrderStrategy>) -> usize {
    page.panel_layout = layout;
    let parents: BTreeSet<Option<String>> = page.annotations.iter().filter(|a| a.level == Level::Panel).map(|a| a.parent.clone()).collect();
    for a in page.annotations.iter_mut().filter(|a| a.level != Level::Char && parents.contains(&a.parent)) {
        a.reading_order = None;
        if let Some(r) = &mut a.reading {
            r.source = None;
        }
    }
    apply_order(page, cfg, page_dir)
}

/// Apply suggested numbers (never to manually ordered items). Returns how many changed.
pub fn apply_order(page: &mut PageFile, cfg: &ProjectConfig, page_dir: Direction) -> usize {
    let assigns = suggest_order(page, cfg, page_dir);
    for (id, n) in &assigns {
        if let Some(a) = page.get_mut(id) {
            a.reading_order = Some(*n);
            a.reading.get_or_insert_with(Default::default).source = Some(OrderSource::Suggested);
            a.provenance.fields.insert("reading_order".into(), FieldState::Inferred);
        }
    }
    assigns.len()
}

/// Likely ordering mistakes: groups whose (manual) order disagrees with a clear layout, and
/// heavily overlapping siblings whose order is ambiguous.
pub fn order_suspects(page: &PageFile, cfg: &ProjectConfig, page_dir: Direction) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for ((_, _), seq) in suggested_sequences(page, cfg, page_dir) {
        let items: Vec<&Annotation> = seq.iter().filter_map(|id| page.get(id)).collect();
        if items.len() < 2 || items.iter().any(|a| a.reading_order.is_none() || a.reading.as_ref().and_then(|r| r.mark).is_some()) {
            continue;
        }
        let mut actual = items.clone();
        actual.sort_by_key(|a| a.reading_order);
        for (k, (want, got)) in seq.iter().zip(&actual).enumerate() {
            if *want != got.id {
                // only complain when the two are clearly apart on the page
                let a = page.get(want).unwrap();
                if geom::iou(a.geometry.bounds(), got.geometry.bounds()) < 0.05 {
                    let name = |x: &Annotation| if x.text().trim().is_empty() { x.level.name().to_lowercase() } else { format!("“{}”", x.text().replace('\n', " ").chars().take(12).collect::<String>()) };
                    out.push((got.id.clone(), format!("read as number {} here, where the layout would read {} (check the order if that is not on purpose)", k + 1, name(a))));
                }
                break;
            }
        }
        for (i, a) in items.iter().enumerate() {
            for b in &items[i + 1..] {
                if geom::iou(a.geometry.bounds(), b.geometry.bounds()) > 0.5 {
                    out.push((b.id.clone(), "overlaps a sibling heavily; the order may be ambiguous".into()));
                }
            }
        }
    }
    out
}

/// Move an item one step earlier (-1) or later (+1) among its ordered siblings. Both swapped
/// items become manually ordered.
pub fn nudge_order(page: &mut PageFile, id: &str, delta: i32) -> bool {
    let Some(a) = page.get(id).cloned() else { return false };
    let mut sib: Vec<(u32, String)> = page.annotations.iter().filter(|x| same_sequence(x, &a)).filter_map(|x| x.reading_order.map(|r| (r, x.id.clone()))).collect();
    sib.sort();
    let Some(pos) = sib.iter().position(|s| s.1 == id) else { return false };
    let other = pos as i32 + delta;
    if other < 0 || other as usize >= sib.len() {
        return false;
    }
    let (ra, rb) = (sib[pos].0, sib[other as usize].0);
    let ob = sib[other as usize].1.clone();
    for (x, r) in [(id.to_string(), rb), (ob, ra)] {
        if let Some(t) = page.get_mut(&x) {
            t.reading_order = Some(r);
            t.reading.get_or_insert_with(Default::default).source = Some(OrderSource::Manual);
        }
    }
    true
}

// ------------------------------------------------------------------ quick review checklist

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NeedKind {
    /// No value yet.
    Missing,
    /// A value proposed or inferred by software that a person has not confirmed.
    Unverified,
    /// The value contradicts the image or other fields.
    Invalid,
    /// Derived data out of date (e.g. character boxes after a text change).
    Stale,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Suggest {
    Recognizability(Recognizability),
    Class(String),
    Language(Option<String>, Option<String>),
    Script(String),
    Writing(WritingMode, Direction),
    Order(u32),
    ProposeChars(usize),
    AcceptChars(usize),
    AcceptPerspective,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Need {
    pub field: &'static str,
    pub kind: NeedKind,
    pub message: String,
    pub suggestion: Option<(Suggest, String)>,
}

pub fn field_label(f: &str) -> &'static str {
    QUICK_FIELDS.iter().find(|x| x.0 == f).map(|x| x.1).unwrap_or("Project field")
}

fn siblings(page: &PageFile, a: &Annotation, cfg: &ProjectConfig) -> usize {
    page.annotations.iter().filter(|x| same_sequence(x, a) && in_sequence(page, x, cfg)).count()
}

/// Two labels are numbered in one reading sequence: same parent, and both characters or both
/// not (a parent's regions, lines and balloons share one sequence).
pub fn same_sequence(x: &Annotation, a: &Annotation) -> bool {
    x.parent == a.parent && (x.level == Level::Char) == (a.level == Level::Char) && x.level != Level::Page
}

/// The label takes part in its parent's reading sequence (not furigana, not marked "outside
/// the order", not a page, and not the outermost label of a type read outside the order).
pub fn in_sequence(page: &PageFile, a: &Annotation, cfg: &ProjectConfig) -> bool {
    a.level != Level::Page && !read_outside(page, a, cfg) && a.reading.as_ref().and_then(|r| r.mark) != Some(OrderMark::Unordered)
}

/// Read outside its parent's sequence: furigana, or a type read outside the order (titles,
/// sound effects, in-world text by default) whose parent is not of such a type. The lines
/// inside such a label still have their own order: a contents page's region is not numbered
/// among the page's labels, but its lines are read in order.
pub fn read_outside(page: &PageFile, a: &Annotation, cfg: &ProjectConfig) -> bool {
    if is_furigana(a) {
        return true;
    }
    if !is_unordered(a, cfg) {
        return false;
    }
    !a.parent.as_deref().and_then(|p| page.get(p)).is_some_and(|p| is_unordered(p, cfg))
}

/// Keep every reading sequence whole: numbers 1..n without repeats or gaps (the order the
/// numbers give is kept; ties go to the label a person ordered, then to the layout), and labels
/// without a number get the layout's suggestion, in sequences that already have numbers (or
/// every sequence with `all`). Labels outside the sequence lose their number. Returns how many
/// labels changed.
pub fn fill_orders(page: &mut PageFile, cfg: &ProjectConfig, page_dir: Direction, all: bool) -> usize {
    let mut changed = 0;
    // labels read outside the order carry no number
    let outside: Vec<usize> = page.annotations.iter().enumerate().filter(|(_, a)| a.reading_order.is_some() && a.level != Level::Char && !in_sequence(page, a, cfg)).map(|(i, _)| i).collect();
    for i in outside {
        page.annotations[i].reading_order = None;
        changed += 1;
    }
    let mut groups: BTreeMap<(Option<String>, bool), Vec<usize>> = BTreeMap::new();
    for (i, a) in page.annotations.iter().enumerate() {
        if in_sequence(page, a, cfg) {
            groups.entry((a.parent.clone(), a.level == Level::Char)).or_default().push(i);
        }
    }
    for ((parent, chars), idx) in groups {
        // characters: their order is derived (the model's, else the layout), so numbers nobody
        // set follow it again
        if chars && parent.is_some() {
            let lv = Level::Char;
            let assigns = suggest_order_in(page, cfg, page_dir, Some((&parent, lv)));
            for (id, n) in assigns {
                if let Some(a) = page.get_mut(&id) {
                    a.reading_order = Some(n);
                    a.reading.get_or_insert_with(Default::default).source = Some(OrderSource::Suggested);
                    a.provenance.fields.insert("reading_order".into(), FieldState::Inferred);
                    changed += 1;
                }
            }
            continue;
        }
        let any = idx.iter().any(|&i| page.annotations[i].reading_order.is_some());
        let missing = idx.iter().any(|&i| page.annotations[i].reading_order.is_none());
        if missing && (any || all) {
            let lv = if chars { Level::Char } else { Level::Line };
            let layout: Vec<String> = suggested_sequences_in(page, cfg, page_dir, Some((&parent, lv))).into_iter().next().map(|x| x.1).unwrap_or_default();
            // the numbered labels keep their places; the others are slotted in after the
            // numbered label that comes just before them in the layout
            let mut seq: Vec<String> = idx.iter().filter(|&&i| page.annotations[i].reading_order.is_some()).map(|&i| page.annotations[i].id.clone()).collect();
            seq.sort_by_key(|id| page.get(id).and_then(|a| a.reading_order));
            for (k, id) in layout.iter().enumerate() {
                if seq.contains(id) {
                    continue;
                }
                let before = layout[..k].iter().rev().find_map(|b| seq.iter().position(|s| s == b));
                let at = before.map(|p| p + 1).unwrap_or(0);
                seq.insert(at, id.clone());
            }
            for (k, id) in seq.iter().enumerate() {
                if let Some(a) = page.get_mut(id) {
                    if a.reading_order.is_none() {
                        a.reading.get_or_insert_with(Default::default).source = Some(OrderSource::Suggested);
                        a.provenance.fields.insert("reading_order".into(), FieldState::Inferred);
                    }
                    if a.reading_order != Some(k as u32 + 1) {
                        a.reading_order = Some(k as u32 + 1);
                        changed += 1;
                    }
                }
            }
            continue;
        }
        // compact: 1..n, ties to a person's order
        let mut v: Vec<(u32, bool, usize)> = idx.iter().filter_map(|&i| page.annotations[i].reading_order.map(|r| (r, !manual_order(&page.annotations[i]), i))).collect();
        v.sort();
        for (k, (r, _, i)) in v.into_iter().enumerate() {
            if r != k as u32 + 1 {
                page.annotations[i].reading_order = Some(k as u32 + 1);
                changed += 1;
            }
        }
    }
    changed
}

/// Put `ids` first in their sequence, in this order, and the rest after them in their current
/// order (the order tool and "starting again at 1"). The given labels become a person's order.
pub fn order_first(page: &mut PageFile, cfg: &ProjectConfig, ids: &[String]) -> usize {
    let Some(first) = ids.first().and_then(|id| page.get(id)).cloned() else { return 0 };
    let mut rest: Vec<(u32, String)> = page.annotations.iter().filter(|x| same_sequence(x, &first) && in_sequence(page, x, cfg) && !ids.contains(&x.id)).map(|x| (x.reading_order.unwrap_or(u32::MAX), x.id.clone())).collect();
    rest.sort();
    let seq: Vec<String> = ids.iter().cloned().chain(rest.into_iter().map(|x| x.1)).collect();
    let mut changed = 0;
    for (k, id) in seq.iter().enumerate() {
        if let Some(a) = page.get_mut(id) {
            if a.reading_order != Some(k as u32 + 1) {
                a.reading_order = Some(k as u32 + 1);
                changed += 1;
            }
            if k < ids.len() {
                a.reading.get_or_insert_with(Default::default).source = Some(OrderSource::Manual);
            }
        }
    }
    changed
}

/// Make room right after `after` in `id`'s sequence (later labels move one place down) and put
/// `id` there: a label split off another is read right after it.
pub fn insert_after(page: &mut PageFile, after: &str, id: &str) {
    let (Some(a), Some(b)) = (page.get(after).cloned(), page.get(id).cloned()) else { return };
    let Some(r) = a.reading_order else { return };
    for x in page.annotations.iter_mut() {
        if x.id != b.id && same_sequence(x, &b) && x.reading_order.is_some_and(|n| n > r) {
            x.reading_order = x.reading_order.map(|n| n + 1);
        }
    }
    if let Some(x) = page.get_mut(id) {
        x.reading_order = Some(r + 1);
    }
}

/// Read outside the reading sequence: furigana, and the project's unordered text types
/// (background text, sound effects and page numbers by default). Character boxes always keep
/// their order inside the line.
pub fn is_unordered(a: &Annotation, cfg: &ProjectConfig) -> bool {
    is_furigana(a) || (a.level != Level::Char && a.classes.iter().any(|c| cfg.reading.unordered_classes.contains(c)))
}

pub const FURIGANA_OF: &str = "furigana_of";

/// Furigana (ruby) is read with the characters it sits beside, not in the reading sequence.
pub fn is_furigana(a: &Annotation) -> bool {
    a.attributes.contains("furigana") || a.relations.iter().any(|r| r.kind == FURIGANA_OF)
}

/// Link a furigana annotation to the characters (or word, line) it reads.
pub fn link_furigana(page: &mut PageFile, ruby: &str, base: &str) -> bool {
    if ruby == base || page.get(base).is_none() {
        return false;
    }
    let Some(a) = page.get_mut(ruby) else { return false };
    a.relations.retain(|r| r.kind != FURIGANA_OF);
    a.relations.push(Relation { kind: FURIGANA_OF.into(), target: base.to_string() });
    a.attributes.insert("furigana".into());
    a.reading_order = None;
    true
}

/// Resize one character box and spread the rest of its line over the space that is left,
/// leaving pinned boxes alone. The resized box becomes pinned. `p` is the pointer position;
/// the box end nearest to it (in reading progression) moves there. Works on character boxes
/// that remember their cell (made from proposals).
pub fn smart_resize_char(page: &mut PageFile, char_id: &str, p: P) -> bool {
    let Some(ch) = page.get(char_id).cloned() else { return false };
    let Some(line_id) = ch.parent.clone() else { return false };
    let Some(line) = page.get(&line_id).cloned() else { return false };
    let Some(t) = line.transcription.clone() else { return false };
    let Some(x) = progression_at(&line, page, p) else { return false };
    let (frame, _) = frame_for(&line, page);
    let vertical = is_vertical(&t);
    let rev = reversed(&t);
    let prog = |c: &[f64; 4]| {
        let (a0, a1) = if vertical { (c[1], c[3]) } else { (c[0], c[2]) };
        if rev { (1.0 - a1, 1.0 - a0) } else { (a0, a1) }
    };
    let band = |c: &[f64; 4]| if vertical { (c[0], c[2]) } else { (c[1], c[3]) };
    let Some(target_cell) = ch.provenance.heuristic.as_ref().and_then(|h| h.cell) else { return false };
    // the row of the target: same cross band
    let tb = band(&target_cell);
    let mut row: Vec<(String, [f64; 4], bool)> = chars_of(page, &line_id)
        .into_iter()
        .filter_map(|c| c.provenance.heuristic.as_ref().and_then(|h| h.cell.map(|cell| (c.id.clone(), cell, h.pinned))))
        .filter(|(_, c, _)| (band(c).0 - tb.0).abs() < 1e-3)
        .collect();
    row.sort_by(|a, b| prog(&a.1).0.total_cmp(&prog(&b.1).0));
    let Some(ti) = row.iter().position(|r| r.0 == char_id) else { return false };
    let old: Vec<(f64, f64)> = row.iter().map(|r| prog(&r.1)).collect();
    let mut new = old.clone();
    // which end moves: the one nearest the pointer
    let (s0, s1) = old[ti];
    let min = 0.01;
    let lo_lim = (0..ti).rev().find(|&k| row[k].2).map(|k| old[k].1).unwrap_or(0.0) + min * (ti - (0..ti).rev().find(|&k| row[k].2).map(|k| k + 1).unwrap_or(0)) as f64;
    let hi_lim = (ti + 1..row.len()).find(|&k| row[k].2).map(|k| old[k].0).unwrap_or(1.0) - min * ((ti + 1..row.len()).find(|&k| row[k].2).unwrap_or(row.len()) - ti - 1) as f64;
    if (x - s0).abs() < (x - s1).abs() {
        new[ti].0 = x.clamp(lo_lim, s1 - min);
    } else {
        new[ti].1 = x.clamp(s0 + min, hi_lim);
    }
    // redistribute the free boxes between fixed ones, keeping their relative sizes and gaps
    let fixed: Vec<usize> = (0..row.len()).filter(|&k| k == ti || row[k].2).collect();
    let mut bounds: Vec<(Option<usize>, Option<usize>)> = Vec::new();
    let mut prev = None;
    for &f in &fixed {
        bounds.push((prev, Some(f)));
        prev = Some(f);
    }
    bounds.push((prev, None));
    for (a, b) in bounds {
        let first = a.map(|k| k + 1).unwrap_or(0);
        let last = b.unwrap_or(row.len());
        if first >= last {
            continue;
        }
        let (o0, o1) = (a.map(|k| old[k].1).unwrap_or(0.0), b.map(|k| old[k].0).unwrap_or(1.0));
        let (n0, n1) = (a.map(|k| new[k].1).unwrap_or(0.0), b.map(|k| new[k].0).unwrap_or(1.0));
        let span = (o1 - o0).max(1e-9);
        for k in first..last {
            let f = |v: f64| n0 + (v - o0) / span * (n1 - n0);
            new[k] = (f(old[k].0), f(old[k].1));
        }
    }
    for (k, (id, cell, _)) in row.iter().enumerate() {
        let c = to_cell(&t, new[k], band(cell));
        if let Some(a) = page.get_mut(id) {
            a.geometry = normalize_shape(Geometry::Quad { points: cell_quad(&frame, c) });
            if let Some(h) = &mut a.provenance.heuristic {
                h.cell = Some(c.map(|v| (v * 1e5).round() / 1e5));
                if k == ti {
                    h.pinned = true;
                }
            }
        }
    }
    true
}

/// Let every character box of a line be resized automatically again.
pub fn unpin_chars(page: &mut PageFile, line_id: &str) -> usize {
    let ids: Vec<String> = chars_of(page, line_id).iter().map(|c| c.id.clone()).collect();
    let mut n = 0;
    for id in ids {
        if let Some(h) = page.get_mut(&id).and_then(|c| c.provenance.heuristic.as_mut()) {
            if h.pinned {
                h.pinned = false;
                n += 1;
            }
        }
    }
    n
}

pub fn applicable(field: &str, a: &Annotation, page: &PageFile, cfg: &ProjectConfig) -> bool {
    // the levels chosen for this question in the review setup
    if let Some(levels) = cfg.quick.field_levels.get(field) {
        if !levels.contains(&a.level) {
            return false;
        }
        if field == "confidence" {
            return true;
        }
    }
    match field {
        // a region's text is the text of its lines: it is not typed twice
        "transcription" => a.level.is_text() && !text_in_lines(page, a),
        "recognizability" | "language" | "script" | "direction" => a.level.is_text(),
        "classes" => matches!(a.level, Level::Container | Level::Region | Level::Line | Level::Word),
        "mirrored" | "occlusion" | "quality" => a.level.is_text() || a.level == Level::Container,
        "char_boxes" => matches!(a.level, Level::Line | Level::Word | Level::Region) && !a.text().trim().is_empty() && cfg.requirement(Level::Char, &a.classes) == Requirement::Required,
        "reading_order" => in_sequence(page, a, cfg) && siblings(page, a, cfg) > 1 && a.reading.as_ref().and_then(|r| r.mark).is_none(),
        "perspective" => a.rectification.is_some() || a.classes.contains("diegetic") || a.classes.contains("signage"),
        "confidence" => a.level.is_text(),
        // a line or word outside every text region: in one, or standing alone on purpose
        "parent" => matches!(a.level, Level::Line | Level::Word) && !has_ancestor(page, a, Level::Region) && !has_ancestor(page, a, Level::Container),
        _ => true,
    }
}

/// `a` lies (at any depth) inside a label of `level`.
pub fn has_ancestor(page: &PageFile, a: &Annotation, level: Level) -> bool {
    let (mut cur, mut guard) = (a.parent.clone(), 0);
    while let (Some(p), true) = (cur, guard < 16) {
        guard += 1;
        match page.get(&p) {
            Some(x) if x.level == level => return true,
            Some(x) => cur = x.parent.clone(),
            None => return false,
        }
    }
    false
}

fn check_state(a: &Annotation, f: &str) -> Option<CheckState> {
    a.checks.get(f).map(|c| c.state)
}

/// What still needs a person for this annotation, in checklist order (only required fields).
pub fn needs(a: &Annotation, page: &PageFile, cfg: &ProjectConfig) -> Vec<Need> {
    let mut v = Vec::new();
    let mut push = |field: &'static str, kind: NeedKind, message: String, suggestion: Option<(Suggest, String)>| v.push(Need { field, kind, message, suggestion });
    let rec = a.provenance.ai.as_ref().and_then(|x| x.recognition_score);
    for f in &cfg.quick.required_fields {
        let Some(field) = QUICK_FIELDS.iter().map(|x| x.0).find(|x| x == f) else { continue };
        if !applicable(field, a, page, cfg) {
            continue;
        }
        let st = check_state(a, field);
        if matches!(st, Some(CheckState::Unknown | CheckState::NotApplicable)) {
            continue; // answered
        }
        let inferred = st == Some(CheckState::Inferred);
        let src = a.checks.get(field).map(|c| c.source.clone()).unwrap_or_default();
        match field {
            "transcription" => {
                let unreadable = a.recognizability == Some(Recognizability::Unreadable);
                if a.text().trim().is_empty() && !unreadable {
                    push(field, NeedKind::Missing, "type what the text says, or mark it unreadable".into(), None);
                } else if matches!(a.provenance.fields.get("transcription"), Some(FieldState::Proposed | FieldState::HeuristicProposal)) && st != Some(CheckState::Confirmed) {
                    push(field, NeedKind::Unverified, "read by the model; check it against the image".into(), None);
                }
            }
            "recognizability" => {
                if a.recognizability.is_none() {
                    let s = match rec {
                        Some(r) if r >= 0.9 => Some((Suggest::Recognizability(Recognizability::Readable), format!("model read it with score {r:.2}"))),
                        _ if !a.text().trim().is_empty() && a.provenance.origin != Origin::Ai => Some((Suggest::Recognizability(Recognizability::Readable), "a person transcribed it".into())),
                        _ => None,
                    };
                    push(field, NeedKind::Missing, "how readable is it?".into(), s);
                } else if a.recognizability.is_some_and(|r| r != Recognizability::Readable) && a.occlusion.is_none() && !matches!(check_state(a, "occlusion"), Some(CheckState::Confirmed | CheckState::Unknown | CheckState::NotApplicable)) {
                    // the second yes/no: is something in front of it?
                    push("occlusion", NeedKind::Missing, "not perfectly readable: is it partly hidden by something?".into(), None);
                } else if inferred {
                    push(field, NeedKind::Unverified, format!("inferred ({src})"), None);
                }
            }
            "classes" => {
                if a.classes.is_empty() {
                    let from_parent = a.parent.as_deref().and_then(|p| page.get(p)).and_then(|p| p.classes.iter().next().cloned().map(|c| (c, p.level)));
                    let s = match from_parent {
                        Some((c, l)) => Some((Suggest::Class(c), format!("from the surrounding {}", l.name().to_lowercase()))),
                        None => {
                            let parent_shape = a.parent.as_deref().and_then(|p| page.get(p)).map(|p| (p.level, p.geometry.kind()));
                            match parent_shape {
                                Some((Level::Container, "polygon")) => Some((Suggest::Class("story".into()), "inside a balloon".into())),
                                _ => None,
                            }
                        }
                    };
                    push(field, NeedKind::Missing, "what kind of text is it?".into(), s);
                } else if inferred {
                    push(field, NeedKind::Unverified, format!("inferred ({src})"), None);
                }
            }
            "parent" => {
                if st != Some(CheckState::Confirmed) {
                    push(field, NeedKind::Missing, "in no text region: put it in one (select it with its neighbours, Ctrl+G), or confirm it stands alone".into(), None);
                }
            }
            "language" => {
                let t = a.transcription.clone().unwrap_or_default();
                let (dl, _) = detect_script(&t.text);
                let lang = dl.map(String::from).or_else(|| (!cfg.default_language.is_empty()).then(|| cfg.default_language.clone()));
                let why = if dl.is_some() { "detected from the text" } else { "project default" };
                if t.language.is_none() {
                    push(field, NeedKind::Missing, "which language?".into(), Some((Suggest::Language(lang, None), why.to_string())));
                } else if inferred && is_default_source(&src) && !cfg.quick.defaults_answer {
                    // the review setup asks for defaults to be confirmed
                    push(field, NeedKind::Missing, format!("{src}: take it (Y) or change it"), Some((Suggest::Language(t.language.clone(), None), src.clone())));
                } else if inferred {
                    push(field, NeedKind::Unverified, format!("inferred ({src})"), None);
                }
            }
            "script" => {
                let t = a.transcription.clone().unwrap_or_default();
                let (_, ds) = detect_script(&t.text);
                let script = ds.map(String::from).filter(|s| s != "Hani" || cfg.default_script.is_empty()).or_else(|| (!cfg.default_script.is_empty()).then(|| cfg.default_script.clone()));
                let why = if ds.is_some() { "detected from the text" } else { "project default" };
                let sugg = script.map(|s| (Suggest::Script(s), why.to_string()));
                match (&t.script, ds) {
                    (None, _) => push(field, NeedKind::Missing, "which script?".into(), sugg),
                    (Some(decl), det) if inferred && is_default_source(&src) && !cfg.quick.defaults_answer && det.is_none_or(|d| script_compatible(decl, d)) => {
                        push(field, NeedKind::Missing, format!("{src}: take it (Y) or change it"), Some((Suggest::Script(decl.clone()), src.clone())))
                    }
                    (Some(decl), Some(det)) if !script_compatible(decl, det) => push(field, NeedKind::Invalid, format!("script {decl} does not match the text ({det})"), sugg),
                    _ if inferred => push(field, NeedKind::Unverified, format!("inferred ({src})"), None),
                    _ => {}
                }
            }
            "direction" => {
                let Some(t) = &a.transcription else { continue };
                let q = own_corners(a);
                let w = (geom::dist(q[0], q[1]) + geom::dist(q[3], q[2])) / 2.0;
                let h = (geom::dist(q[0], q[3]) + geom::dist(q[1], q[2])) / 2.0;
                let n = t.text.graphemes(true).filter(|g| !g.trim().is_empty()).count();
                let looks_vertical = h > w * 1.6 && n >= 2;
                let looks_horizontal = w > h * 1.6 && n >= 2;
                let vertical = is_vertical(t);
                let vdir = if cfg.default_writing_mode == WritingMode::VerticalLr { WritingMode::VerticalLr } else { WritingMode::VerticalRl };
                if looks_vertical && !vertical {
                    push(field, NeedKind::Invalid, "the box is tall but the text is set horizontal".into(), Some((Suggest::Writing(vdir, Direction::Ttb), "box shape".into())));
                } else if looks_horizontal && vertical {
                    push(field, NeedKind::Invalid, "the box is wide but the text is set vertical".into(), Some((Suggest::Writing(WritingMode::HorizontalTb, Direction::Ltr), "box shape".into())));
                } else if inferred {
                    push(field, NeedKind::Unverified, format!("inferred ({src})"), None);
                }
            }
            "mirrored" | "occlusion" | "quality" | "perspective" => {
                let answered = match field {
                    "occlusion" => a.occlusion.is_some() && st != Some(CheckState::Inferred),
                    _ => false,
                } || st == Some(CheckState::Confirmed);
                if !answered {
                    let s = (field == "perspective" && a.rectification.is_some()).then(|| (Suggest::AcceptPerspective, "flattening already set up".into()));
                    push(field, NeedKind::Missing, "not answered yet".into(), s);
                }
            }
            "char_boxes" => match char_status(page, a, cfg) {
                CharStatus::None(n) => push(field, NeedKind::Missing, format!("no character boxes; {n} can be proposed"), Some((Suggest::ProposeChars(n), "split from the transcription".into()))),
                CharStatus::Proposed(n) => push(field, NeedKind::Unverified, format!("{n} proposed boxes not yet accepted"), Some((Suggest::AcceptChars(n), "heuristic proposal".into()))),
                CharStatus::Stale(n) => push(field, NeedKind::Stale, format!("{n} boxes no longer match the text"), None),
                CharStatus::Done(_) => {}
            },
            "reading_order" => {
                let page_dir = cfg.reading.page_direction;
                if a.reading_order.is_none() {
                    let s = suggest_order_for(page, cfg, page_dir, a).map(|n| (Suggest::Order(n), "from the layout".into()));
                    push(field, NeedKind::Missing, "no reading order".into(), s);
                } else if !manual_order(a) && st != Some(CheckState::Confirmed) {
                    push(field, NeedKind::Unverified, format!("suggested as {} from the layout", a.reading_order.unwrap()), None);
                }
            }
            _ => {}
        }
    }
    // confidence is never asked: every label is taken as certain unless a person says
    // otherwise (U while reviewing), and "uncertain" is an answer in itself
    for f in cfg.custom_fields.iter().filter(|f| f.required && (f.levels.is_empty() || f.levels.contains(&a.level))) {
        if a.fields.get(&f.key).is_none_or(|v| v.is_null()) {
            v.push(Need { field: "custom", kind: NeedKind::Missing, message: format!("“{}” is required", f.label), suggestion: None });
        }
    }
    v
}

/// The needs that stop one-key approval under the project policy.
pub fn blocking<'a>(needs: &'a [Need], policy: &QuickReviewPolicy) -> Vec<&'a Need> {
    needs
        .iter()
        .filter(|n| match n.kind {
            NeedKind::Missing | NeedKind::Invalid | NeedKind::Stale => true,
            // proposed character geometry is never accepted implicitly
            NeedKind::Unverified => n.field == "char_boxes" || (policy.confirm_inferred_individually && n.field != "transcription"),
        })
        .collect()
}

pub fn set_check(a: &mut Annotation, field: &str, state: CheckState, user: &str, now: &str, source: &str, batch: bool) {
    a.checks.insert(field.into(), FieldCheck { state, by: user.into(), at: now.into(), source: source.into(), batch });
}

/// Apply a suggestion to the annotation (a person chose it).
pub fn apply_suggestion(page: &mut PageFile, id: &str, s: &Suggest, cfg: &ProjectConfig, user: &str, now: &str) {
    if let Suggest::ProposeChars(_) = s {
        regenerate_chars(page, id, cfg, user, now);
        return;
    }
    if let Suggest::AcceptChars(_) = s {
        accept_chars(page, id, user, now);
        if let Some(a) = page.get_mut(id) {
            set_check(a, "char_boxes", CheckState::Confirmed, user, now, "accepted proposals", false);
        }
        return;
    }
    let Some(a) = page.get_mut(id) else { return };
    let (field, source) = match s {
        Suggest::Recognizability(r) => {
            a.recognizability = Some(*r);
            ("recognizability", "suggestion accepted")
        }
        Suggest::Class(c) => {
            a.classes.insert(c.clone());
            ("classes", "suggestion accepted")
        }
        Suggest::Language(l, sc) => {
            let t = a.transcription.get_or_insert_with(Default::default);
            if l.is_some() {
                t.language = l.clone();
            }
            if sc.is_some() {
                t.script = sc.clone();
            }
            ("language", "suggestion accepted")
        }
        Suggest::Script(sc) => {
            a.transcription.get_or_insert_with(Default::default).script = Some(sc.clone());
            ("script", "suggestion accepted")
        }
        Suggest::Writing(wm, d) => {
            let t = a.transcription.get_or_insert_with(Default::default);
            t.writing_mode = *wm;
            t.direction = *d;
            ("direction", "suggestion accepted")
        }
        Suggest::Order(n) => {
            a.reading_order = Some(*n);
            a.reading.get_or_insert_with(Default::default).source = Some(OrderSource::Manual);
            ("reading_order", "suggestion accepted")
        }
        Suggest::AcceptPerspective => ("perspective", "flattening accepted"),
        Suggest::ProposeChars(_) | Suggest::AcceptChars(_) => unreachable!(),
    };
    set_check(a, field, CheckState::Confirmed, user, now, source, false);
}

/// One-action approval: if nothing blocks, confirm the shown values and approve every required
/// aspect. Otherwise return the first unresolved need (nothing is invented to fill it).
/// Returns `Ok(true)` when approved, `Ok(false)` when the reviewer may not approve their own work
/// under the project policy: the checks are still recorded and it is submitted for someone else.
/// Confidence nobody gave is "certain" (transcription, shape and reading order).
pub fn assume_certain(a: &mut Annotation) {
    let c = &mut a.confidence;
    for x in [&mut c.transcription, &mut c.geometry, &mut c.reading_order] {
        if x.is_none() {
            *x = Some(Confidence::High);
        }
    }
}

pub fn quick_approve(page: &mut PageFile, id: &str, cfg: &ProjectConfig, user: &str, now: &str) -> Result<bool, String> {
    let snapshot = page.clone();
    let a = snapshot.get(id).ok_or("annotation not found")?;
    let ns = needs(a, &snapshot, cfg);
    if let Some(b) = blocking(&ns, &cfg.quick).first() {
        return Err(format!("{}: {}", field_label(b.field), b.message));
    }
    let may_approve = review::can_review(a, &cfg.review, user).is_ok();
    let a = page.get_mut(id).unwrap();
    for f in &cfg.quick.required_fields {
        if applicable(f, a, &snapshot, cfg) && !matches!(check_state(a, f), Some(CheckState::Unknown | CheckState::NotApplicable)) {
            set_check(a, f, CheckState::Confirmed, user, now, "approved at review", false);
        }
    }
    if a.reading_order.is_some() && !manual_order(a) {
        a.reading.get_or_insert_with(Default::default).source = Some(OrderSource::Manual);
    }
    // certain unless a person said otherwise
    assume_certain(a);
    if !may_approve {
        review::submit(a, &cfg.review);
        return Ok(false);
    }
    review::approve(a, &cfg.review.required_dimensions, &cfg.review, user, now).map(|_| true)
}

// ------------------------------------------------------------------ review queues

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QueueKind {
    All,
    AiUnreviewed,
    LowConfidence,
    MissingFields,
    SuspectGeometry,
    HeuristicChars,
    NeedsPeer,
    ChangedAfterVerification,
}

impl QueueKind {
    pub const ALL: [QueueKind; 8] = [
        QueueKind::All,
        QueueKind::AiUnreviewed,
        QueueKind::LowConfidence,
        QueueKind::MissingFields,
        QueueKind::SuspectGeometry,
        QueueKind::HeuristicChars,
        QueueKind::NeedsPeer,
        QueueKind::ChangedAfterVerification,
    ];
    pub fn name(self) -> &'static str {
        match self {
            QueueKind::All => "Any label",
            QueueKind::AiUnreviewed => "AI proposals not reviewed",
            QueueKind::LowConfidence => "Low confidence",
            QueueKind::MissingFields => "Missing required fields",
            QueueKind::SuspectGeometry => "Suspect geometry",
            QueueKind::HeuristicChars => "Proposed character boxes",
            QueueKind::NeedsPeer => "Needs peer verification",
            QueueKind::ChangedAfterVerification => "Changed after verification",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct QueueItem {
    pub page_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotation_id: Option<String>,
    pub pass: Pass,
}

/// One step of the page review workflow. Item passes visit labels one by one; page passes are
/// one step for the whole page.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Pass {
    LineBoxes,
    MissingBoxes,
    Reread,
    Transcription,
    CharBoxes,
    /// Optional: draw character boxes still missing.
    MissingChars,
    /// Optional: check each character box's shape, one by one.
    CharShapes,
    /// Optional: check each character's transcription (suggested from its line).
    CharText,
    Regions,
    Containers,
    Panels,
    Legibility,
    TextType,
    Confidence,
    Rest,
    ReadingOrder,
    Masks,
    /// Optional: draw text regions still missing.
    MissingRegions,
    /// Optional: draw balloons, captions and signs still missing.
    MissingContainers,
    /// Optional: draw panels still missing.
    MissingPanels,
    /// Optional: make lines from the character boxes of each text region (characters first).
    LinesFromChars,
}

impl Pass {
    /// The usual order of the passes (the review setup can rearrange them).
    pub const USUAL: [Pass; 21] = [
        Pass::LineBoxes,
        Pass::MissingBoxes,
        Pass::Reread,
        Pass::Transcription,
        Pass::CharBoxes,
        Pass::MissingChars,
        Pass::CharShapes,
        Pass::CharText,
        Pass::LinesFromChars,
        Pass::MissingRegions,
        Pass::Regions,
        Pass::MissingContainers,
        Pass::Containers,
        Pass::MissingPanels,
        Pass::Panels,
        Pass::Legibility,
        Pass::TextType,
        Pass::Confidence,
        Pass::Rest,
        Pass::ReadingOrder,
        Pass::Masks,
    ];
    /// Every pass, in the order they were added to the app (new ones at the end, so a saved
    /// workflow knows which it has not seen yet).
    pub const ALL: [Pass; 21] = [
        Pass::LineBoxes,
        Pass::MissingBoxes,
        Pass::Reread,
        Pass::Transcription,
        Pass::CharBoxes,
        Pass::MissingChars,
        Pass::CharShapes,
        Pass::CharText,
        Pass::Regions,
        Pass::Containers,
        Pass::Panels,
        Pass::Legibility,
        Pass::TextType,
        Pass::Confidence,
        Pass::Rest,
        Pass::ReadingOrder,
        Pass::Masks,
        Pass::MissingRegions,
        Pass::MissingContainers,
        Pass::MissingPanels,
        Pass::LinesFromChars,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Pass::LineBoxes => "Line boxes",
            Pass::MissingBoxes => "Missing line boxes",
            Pass::MissingRegions => "Missing text region boxes",
            Pass::MissingContainers => "Missing text container boxes",
            Pass::MissingPanels => "Missing panel boxes",
            Pass::LinesFromChars => "Lines from the character boxes",
            Pass::Reread => "Re-read lines (AI)",
            Pass::Transcription => "Transcriptions",
            Pass::CharBoxes => "Character boxes of each line",
            Pass::MissingChars => "Missing character boxes",
            Pass::CharShapes => "Each character box's shape",
            Pass::CharText => "Character transcriptions",
            Pass::Regions => "Text regions",
            Pass::Containers => "Text containers",
            Pass::Panels => "Panels",
            Pass::Legibility => "Legibility",
            Pass::TextType => "Text type",
            Pass::Confidence => "Confidence",
            Pass::Rest => "Approve each label",
            Pass::ReadingOrder => "Reading order",
            Pass::Masks => "Masks",
        }
    }
    pub fn hint(self) -> &'static str {
        match self {
            Pass::LineBoxes => "Check the shape of every line box. Shift+arrows grow a side, Ctrl+arrows shrink it, Alt+arrows move; Ctrl+T takes the tighter suggestion. Delete removes a false box.",
            Pass::MissingBoxes => "Draw any line still missing (the box tool is on). Lines drawn here go through the passes that came before, if they missed them.",
            Pass::MissingRegions => "Draw any text region still missing (the box tool is on), or group lines with Ctrl+G. New regions go through the passes that came before.",
            Pass::MissingContainers => "Draw any balloon, caption or sign still missing (the box tool is on, or J for the magic wand). New ones go through the passes that came before.",
            Pass::LinesFromChars => "For a review that starts with the characters: each text region's character boxes that sit in no line become lines (columns or rows), with their text in order. Put it after the character steps and before the line steps.",
            Pass::MissingPanels => "Draw any panel still missing (the box tool is on, or U to cut a panel from an area). New ones go through the passes that came before.",
            Pass::Reread => "Read every line box of the page again with the AI model, now that the boxes are right.",
            Pass::Transcription => "Check each transcription against the image.",
            Pass::CharBoxes => "One step per line: propose its character boxes (or take the model's), adjust them, and accept them all together.",
            Pass::MissingChars => "Draw any character box still missing (the box tool is on, at the character level), or go on.",
            Pass::CharShapes => "One step per character box, once the lines' boxes are accepted: check its shape on its own, resize from the keyboard or the edges, turn it, fit it to the ink.",
            Pass::CharText => "Check each character's text against its picture; its line's reading is suggested.",
            Pass::Regions => "First group lines that belong together into text regions (select lines and press Ctrl+G, or accept the suggestions); then check each region's box, one by one.",
            Pass::Containers => "First draw missing balloons, captions and signs and group them with Ctrl+G; then check each one's box, one by one.",
            Pass::Panels => "First draw missing panels and group their content with Ctrl+G; then check each panel's box, one by one.",
            Pass::Legibility => "How readable is each text region? A two-way answer is enough for now.",
            Pass::TextType => "What kind of text is each region?",
            Pass::Confidence => "Are you certain of this line? Refine uncertain answers later.",
            Pass::Rest => "The last check of each label: anything the other passes left open is asked here, then the label is approved, marked as reviewed by you. Approval is what makes a label count as checked data (progress, releases, Git). Labels with nothing open can be approved all at once.",
            Pass::ReadingOrder => "Now that every box exists, the order is checked one parent at a time: the page's top-level labels, then the inside of each panel, balloon and region. Select a label and press Alt+↑/↓ to move it; Enter accepts.",
            Pass::Masks => "Last, check each label's mask of text pixels: paint with the mouse, right-drag to erase, or take it from the picture. Enter accepts.",
        }
    }
    pub fn per_page(self) -> bool {
        matches!(self, Pass::MissingBoxes | Pass::MissingChars | Pass::MissingRegions | Pass::MissingContainers | Pass::MissingPanels | Pass::LinesFromChars | Pass::Reread | Pass::Regions | Pass::Containers | Pass::Panels | Pass::ReadingOrder)
    }
    /// Off unless chosen in the review setup.
    pub fn optional(self) -> bool {
        matches!(self, Pass::MissingChars | Pass::MissingRegions | Pass::MissingContainers | Pass::MissingPanels | Pass::LinesFromChars | Pass::CharShapes | Pass::CharText | Pass::Confidence)
    }
    /// A step for drawing what is still missing at one level.
    pub fn draws_missing(self) -> bool {
        matches!(self, Pass::MissingBoxes | Pass::MissingChars | Pass::MissingRegions | Pass::MissingContainers | Pass::MissingPanels)
    }
    /// The level whose boxes are checked one by one after the pass's page step.
    pub fn box_level(self) -> Option<Level> {
        match self {
            Pass::Regions => Some(Level::Region),
            Pass::Containers => Some(Level::Container),
            Pass::Panels => Some(Level::Panel),
            _ => None,
        }
    }
    /// Shapes can be edited (and drawn on page passes) during this pass.
    pub fn edits_shapes(self) -> bool {
        matches!(self, Pass::LineBoxes | Pass::MissingBoxes | Pass::MissingRegions | Pass::MissingContainers | Pass::MissingPanels | Pass::CharBoxes | Pass::MissingChars | Pass::CharShapes | Pass::Regions | Pass::Containers | Pass::Panels)
    }
    /// The level drawn during a page pass.
    pub fn draw_level(self) -> Option<Level> {
        match self {
            Pass::MissingBoxes => Some(Level::Line),
            Pass::MissingChars => Some(Level::Char),
            Pass::MissingRegions => Some(Level::Region),
            Pass::MissingContainers => Some(Level::Container),
            Pass::MissingPanels => Some(Level::Panel),
            Pass::Containers => Some(Level::Container),
            Pass::Panels => Some(Level::Panel),
            Pass::Regions => Some(Level::Region),
            _ => None,
        }
    }
}

/// How a person runs the review, saved in their own settings.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Workflow {
    pub passes: Vec<Pass>,
    /// From older setups: missing line boxes at the end of the page (now chosen by moving the
    /// step; kept so those setups keep their order until rearranged).
    #[serde(default)]
    pub missing_at_end: bool,
    /// Leave out labels whose step was already confirmed.
    #[serde(default = "yes")]
    pub skip_checked: bool,
    /// Transcriptions come least sure first (readers differ, text check doubts, unsure
    /// characters), not in reading order.
    #[serde(default = "yes")]
    pub least_sure_first: bool,
    /// Only the labels of the level under review are drawn (O shows the others).
    #[serde(default = "yes")]
    pub focus_level: bool,
    /// How many passes the app had when this was saved (see `upgrade`).
    #[serde(default = "known_default")]
    pub known: usize,
    /// The order the passes run in, as the person arranged it (empty: the usual order).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_order: Vec<Pass>,
    /// Every reading order step at the end of the page, instead of right after each level.
    #[serde(default)]
    pub order_at_end: bool,
    /// The saved setup this came from (for display).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Which labels each item step visits (missing: every label).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub which: BTreeMap<Pass, StepWhich>,
}

fn yes() -> bool {
    true
}

impl Default for Workflow {
    fn default() -> Self {
        Workflow { passes: Pass::ALL.iter().copied().filter(|p| !p.optional()).collect(), missing_at_end: false, skip_checked: true, least_sure_first: true, focus_level: true, known: Pass::ALL.len(), custom_order: Vec::new(), order_at_end: false, name: String::new(), which: BTreeMap::new() }
    }
}

fn known_default() -> usize {
    13
}

impl Workflow {
    /// Passes added to the app after this workflow was saved are switched on once.
    pub fn upgrade(&mut self) {
        for p in Pass::ALL.iter().skip(self.known) {
            if !self.passes.contains(p) && !p.optional() {
                self.passes.push(*p);
            }
        }
        self.known = Pass::ALL.len();
    }

    /// Every pass in the order chosen (the usual order for passes not arranged yet).
    pub fn arranged(&self) -> Vec<Pass> {
        let mut v: Vec<Pass> = self.custom_order.iter().copied().filter(|p| Pass::ALL.contains(p)).collect();
        v.dedup();
        for p in Pass::USUAL {
            if !v.contains(&p) {
                // after the pass that comes before it in the usual order
                let k = Pass::USUAL.iter().position(|x| *x == p).unwrap();
                let at = Pass::USUAL[..k].iter().rev().find_map(|b| v.iter().position(|x| x == b)).map(|i| i + 1).unwrap_or(0);
                v.insert(at, p);
            }
        }
        v
    }

    /// Move a pass one place earlier (-1) or later (+1).
    pub fn move_pass(&mut self, p: Pass, delta: i32) {
        let mut v = self.arranged();
        let Some(i) = v.iter().position(|x| *x == p) else { return };
        let j = i as i32 + delta;
        if j < 0 || j as usize >= v.len() {
            return;
        }
        v.swap(i, j as usize);
        self.custom_order = v;
    }

    /// The passes in the order they run on a page.
    pub fn order(&self) -> Vec<Pass> {
        let mut v: Vec<Pass> = self.arranged().into_iter().filter(|p| self.passes.contains(p)).collect();
        // an older setup's "missing boxes at the end": where the person puts them now
        if self.missing_at_end && self.custom_order.is_empty() && v.contains(&Pass::MissingBoxes) {
            v.retain(|p| *p != Pass::MissingBoxes);
            let at = v.iter().position(|p| *p == Pass::ReadingOrder).unwrap_or(v.len());
            v.insert(at, Pass::MissingBoxes);
        }
        v
    }
}

/// A review that survives restarts (stored per person in `.labeldesk/review/`): the workflow,
/// the pages in scope and the steps of the current page.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ReviewSession {
    pub workflow: Workflow,
    pub pages: Vec<String>,
    /// Only these labels (e.g. the results of a search); `None` reviews everything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<BTreeSet<String>>,
    pub page: usize,
    pub items: Vec<QueueItem>,
    pub pos: usize,
    #[serde(default)]
    pub done: BTreeSet<usize>,
    /// Labels present when the page started (new ones get the item passes again).
    #[serde(default)]
    pub known: BTreeSet<String>,
    #[serde(default)]
    pub completed_pages: BTreeSet<String>,
    #[serde(default)]
    pub reviewed: usize,
    pub started: String,
    pub user: String,
}

impl ReviewSession {
    pub fn finished(&self) -> bool {
        self.page >= self.pages.len()
    }
    pub fn pass(&self) -> Option<Pass> {
        self.items.get(self.pos).map(|i| i.pass)
    }
}

/// Is the step of `pass` already confirmed for this label?
pub fn pass_checked(pass: Pass, a: &Annotation, page: &PageFile, cfg: &ProjectConfig) -> bool {
    let confirmed = |f: &str| a.checks.get(f).is_some_and(|c| matches!(c.state, CheckState::Confirmed | CheckState::NotApplicable | CheckState::Unknown));
    match pass {
        Pass::LineBoxes => confirmed("geometry"),
        Pass::Transcription | Pass::CharText => confirmed("transcription") || a.recognizability == Some(Recognizability::Unreadable),
        Pass::CharBoxes => confirmed("char_boxes") || matches!(char_status(page, a, cfg), CharStatus::Done(_)),
        Pass::Legibility => a.recognizability.is_some() && confirmed("recognizability"),
        Pass::TextType => !a.classes.is_empty() && confirmed("classes"),
        Pass::Confidence => a.confidence.transcription.is_some() || a.confidence.geometry.is_some(),
        Pass::Rest => a.review.state >= ReviewState::HumanReviewed && !a.review.needs_rereview && blocking(&needs(a, page, cfg), &cfg.quick).is_empty(),
        Pass::Masks => confirmed("masks"),
        Pass::Regions | Pass::Containers | Pass::Panels | Pass::CharShapes => confirmed("geometry"),
        Pass::ReadingOrder => confirmed("children_order"),
        _ => false,
    }
}

/// Text regions, plus lines that sit in no region: the units of the per-region passes.
fn region_units<'a>(page: &'a PageFile) -> Vec<&'a Annotation> {
    let in_region = |a: &Annotation| {
        let mut cur = a.parent.as_deref();
        let mut guard = 0;
        while let (Some(p), true) = (cur, guard < 16) {
            match page.get(p) {
                Some(x) if x.level == Level::Region => return true,
                Some(x) => cur = x.parent.as_deref(),
                None => return false,
            }
            guard += 1;
        }
        false
    };
    page.annotations.iter().filter(|a| a.level == Level::Region || (a.level == Level::Line && !in_region(a))).collect()
}

/// Labels a pass visits on a page, in reading order.
/// `least_sure`: transcriptions come least sure first (see `doubt`) instead of in reading order.
pub fn pass_items(page: &PageFile, cfg: &ProjectConfig, pass: Pass, filter: Option<&BTreeSet<String>>, skip_checked: bool, least_sure: bool) -> Vec<String> {
    let mut v: Vec<&Annotation> = match pass {
        Pass::LineBoxes | Pass::Transcription => page.annotations.iter().filter(|a| a.level == Level::Line).collect(),
        // the levels chosen for confidence (lines unless set otherwise)
        Pass::Confidence => match cfg.quick.field_levels.get("confidence") {
            Some(levels) => page.annotations.iter().filter(|a| levels.contains(&a.level)).collect(),
            None => page.annotations.iter().filter(|a| a.level == Level::Line).collect(),
        },
        Pass::CharBoxes => page.annotations.iter().filter(|a| a.level == Level::Line && !a.text().trim().is_empty() && cfg.requirement(Level::Char, &a.classes) != Requirement::Disabled).collect(),
        Pass::Legibility | Pass::TextType => {
            let field = if pass == Pass::Legibility { "recognizability" } else { "classes" };
            match cfg.quick.field_levels.get(field) {
                Some(_) => page.annotations.iter().filter(|a| applicable(field, a, page, cfg)).collect(),
                None => region_units(page),
            }
        }
        Pass::Regions | Pass::Containers | Pass::Panels => {
            let l = pass.box_level();
            page.annotations.iter().filter(|a| Some(a.level) == l).collect()
        }
        Pass::CharShapes | Pass::CharText => page.annotations.iter().filter(|a| a.level == Level::Char).collect(),
        // each parent whose children are ordered, coarse to fine
        Pass::ReadingOrder => {
            let mut v: Vec<&Annotation> = page.annotations.iter().filter(|a| a.level != Level::Char && ordered_children(page, cfg, Some(&a.id)).len() >= 2).collect();
            v.sort_by_cached_key(|a| (a.level.rank(), reading_key(page, a)));
            v.retain(|a| filter.is_none_or(|f| f.contains(&a.id)));
            if skip_checked {
                v.retain(|a| !pass_checked(pass, a, page, cfg));
            }
            return v.into_iter().map(|a| a.id.clone()).collect();
        }
        Pass::Rest => page.annotations.iter().filter(|a| a.level != Level::Char && a.level != Level::Page).collect(),
        // the text, once everything else is annotated (the last pass)
        Pass::Masks => page.annotations.iter().filter(|a| takes_masks(page, a)).collect(),
        _ => Vec::new(),
    };
    v.retain(|a| filter.is_none_or(|f| f.contains(&a.id)));
    if skip_checked {
        v.retain(|a| !pass_checked(pass, a, page, cfg));
    }
    v.sort_by_cached_key(|a| reading_key(page, a));
    if least_sure && matches!(pass, Pass::Transcription | Pass::Reread) {
        let mut keyed: Vec<(f64, &Annotation)> = v.into_iter().map(|a| (doubt(page, a).0, a)).collect();
        keyed.sort_by(|x, y| y.0.total_cmp(&x.0));
        v = keyed.into_iter().map(|x| x.1).collect();
    }
    v.into_iter().map(|a| a.id.clone()).collect()
}

/// Steps of the given passes on a page (page passes are skipped when a filter is set).
pub fn page_steps(page: &PageFile, cfg: &ProjectConfig, passes: &[Pass], filter: Option<&BTreeSet<String>>, skip_checked: bool, least_sure: bool) -> Vec<QueueItem> {
    page_steps_in(page, cfg, passes, filter, skip_checked, least_sure, false)
}

/// The steps of a page for a workflow (its passes, their order and where the reading order goes).
pub fn workflow_steps(page: &PageFile, cfg: &ProjectConfig, wf: &Workflow, filter: Option<&BTreeSet<String>>) -> Vec<QueueItem> {
    workflow_steps_of(page, cfg, wf, &wf.order(), filter)
}

/// [`workflow_steps`] for some of the workflow's passes only (rebuilding after a page step).
pub fn workflow_steps_of(page: &PageFile, cfg: &ProjectConfig, wf: &Workflow, passes: &[Pass], filter: Option<&BTreeSet<String>>) -> Vec<QueueItem> {
    let mut v = page_steps_in(page, cfg, passes, filter, wf.skip_checked, wf.least_sure_first, wf.order_at_end);
    // each step's choice of labels (the order steps are about parents: always kept)
    v.retain(|i| {
        let which = wf.which.get(&i.pass).copied().unwrap_or_default();
        i.pass == Pass::ReadingOrder || which == StepWhich::All || i.annotation_id.as_deref().and_then(|id| page.get(id)).is_none_or(|a| which.keeps(a))
    });
    v
}

fn page_steps_in(page: &PageFile, cfg: &ProjectConfig, passes: &[Pass], filter: Option<&BTreeSet<String>>, skip_checked: bool, least_sure: bool, order_at_end: bool) -> Vec<QueueItem> {
    let mut out = Vec::new();
    let item = |id: Option<String>, pass: Pass| QueueItem { page_id: page.page_id.clone(), annotation_id: id, pass };
    // the reading order is a sub-step of each level: the order inside a parent comes right after
    // that parent's own box check (lines inside a region after the region boxes, balloons inside
    // a panel after the panel boxes, the panels after them all); what no enabled pass covers
    // waits for the reading order pass itself
    let ordering = passes.contains(&Pass::ReadingOrder);
    let host = |level: Option<Level>| -> Pass {
        let p = match level {
            Some(Level::Region) => Pass::Regions,
            Some(Level::Container) => Pass::Containers,
            Some(Level::Panel) | None => Pass::Panels,
            _ => Pass::ReadingOrder,
        };
        if passes.contains(&p) && !order_at_end { p } else { Pass::ReadingOrder }
    };
    let mut order_items: Vec<(Pass, Option<String>)> = Vec::new();
    if ordering {
        for id in pass_items(page, cfg, Pass::ReadingOrder, filter, skip_checked, false) {
            let level = page.get(&id).map(|a| a.level);
            order_items.push((host(level), Some(id)));
        }
        // the page's top level, when there are at least two labels to put in order
        if filter.is_none() && ordered_children(page, cfg, None).len() >= 2 {
            order_items.push((host(None), None));
        }
    }
    for &pass in passes {
        if pass == Pass::ReadingOrder {
            // only what no level pass took, the page's top level last
            let mut mine: Vec<Option<String>> = order_items.iter().filter(|(h, _)| *h == Pass::ReadingOrder).map(|(_, id)| id.clone()).collect();
            mine.sort_by_key(|id| id.is_none());
            out.extend(mine.into_iter().map(|id| item(id, pass)));
            continue;
        }
        if pass.per_page() {
            if filter.is_none() {
                out.push(item(None, pass));
            }
            if pass.box_level().is_none() {
                continue;
            }
        }
        for id in pass_items(page, cfg, pass, filter, skip_checked, least_sure) {
            out.push(item(Some(id), pass));
        }
        // this level's order sub-steps: inside each of its labels, then (after panels) the page
        let mut mine: Vec<Option<String>> = order_items.iter().filter(|(h, _)| *h == pass).map(|(_, id)| id.clone()).collect();
        mine.sort_by_key(|id| id.is_none());
        out.extend(mine.into_iter().map(|id| item(id, Pass::ReadingOrder)));
    }
    out
}

/// Labels inside `id` (any depth), without `id` itself.
/// A text region whose lines (or words) carry the text, so it needs no transcription of its own.
pub fn text_in_lines(page: &PageFile, a: &Annotation) -> bool {
    a.level == Level::Region
        && descendants(page, &a.id)
            .iter()
            .filter_map(|id| page.get(id))
            .any(|x| matches!(x.level, Level::Line | Level::Word) && (!x.text().trim().is_empty() || x.recognizability == Some(Recognizability::Unreadable)))
}

pub fn descendants(page: &PageFile, id: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![id.to_string()];
    while let Some(p) = stack.pop() {
        for a in page.annotations.iter().filter(|a| a.parent.as_deref() == Some(p.as_str())) {
            if !out.contains(&a.id) && a.id != id {
                out.push(a.id.clone());
                stack.push(a.id.clone());
            }
        }
    }
    out
}

/// Labels that match a search kind (also used for problem lists).
pub fn matches_kind(kind: QueueKind, a: &Annotation, page: &PageFile, cfg: &ProjectConfig) -> bool {
    in_queue(kind, a, page, cfg)
}

fn in_queue(kind: QueueKind, a: &Annotation, page: &PageFile, cfg: &ProjectConfig) -> bool {
    match kind {
        QueueKind::All => true,
        QueueKind::AiUnreviewed => a.review.state == ReviewState::AiProposed && a.provenance.origin == Origin::Ai,
        QueueKind::LowConfidence => {
            let ai = a.provenance.ai.as_ref();
            ai.and_then(|x| x.recognition_score).is_some_and(|s| s < cfg.quick.low_confidence)
                || ai.and_then(|x| x.detection_score).is_some_and(|s| s < 0.5)
                || [a.confidence.transcription, a.confidence.localization, a.confidence.geometry, a.confidence.reading_order].contains(&Some(Confidence::Low))
                || matches!(a.recognizability, Some(Recognizability::PartiallyReadable | Recognizability::Ambiguous))
        }
        QueueKind::MissingFields => needs(a, page, cfg).iter().any(|n| matches!(n.kind, NeedKind::Missing | NeedKind::Invalid | NeedKind::Stale)),
        QueueKind::SuspectGeometry => {
            let outline = a.geometry.outline();
            let bad = match &a.geometry {
                Geometry::Polygon { points } => geom::self_intersects(points),
                Geometry::Quad { points } => !geom::quad_order_ok(points),
                _ => false,
            };
            let (lo, hi) = a.geometry.bounds();
            let outside = lo[0] < -0.5 || lo[1] < -0.5 || hi[0] > page.image.width as f64 + 0.5 || hi[1] > page.image.height as f64 + 0.5;
            let escapes_parent = a.parent.as_deref().and_then(|p| page.get(p)).is_some_and(|p| outline.iter().filter(|q| !p.geometry.contains(**q, 3.0)).count() >= 2);
            bad || outside || escapes_parent || stale_reason(page, a).is_some() || needs(a, page, cfg).iter().any(|n| n.field == "direction" && n.kind == NeedKind::Invalid)
        }
        QueueKind::HeuristicChars => a.provenance.origin == Origin::Heuristic && (a.review.state == ReviewState::AiProposed || stale_reason(page, a).is_some()),
        QueueKind::NeedsPeer => {
            let n = review::full_reviewers(a, &cfg.review).len() as u32;
            n >= 1 && (n < cfg.review.reviewers_required || (a.review.state == ReviewState::HumanReviewed && cfg.state_enabled(ReviewState::PeerVerified)))
        }
        QueueKind::ChangedAfterVerification => a.review.needs_rereview || a.provenance.fields.values().any(|f| *f == FieldState::ChangedAfterVerification),
    }
}

/// Sort key that follows the reading order through the hierarchy (panel, bubble, line…).
pub fn reading_key(page: &PageFile, a: &Annotation) -> Vec<(u32, i64, i64)> {
    let mut chain = Vec::new();
    let mut cur = Some(a);
    let mut guard = 0;
    while let (Some(x), true) = (cur, guard < 16) {
        let (lo, _) = x.geometry.bounds();
        chain.push((x.reading_order.unwrap_or(u32::MAX), lo[1] as i64, lo[0] as i64));
        cur = x.parent.as_deref().and_then(|p| page.get(p));
        guard += 1;
    }
    chain.reverse();
    chain
}

// ------------------------------------------------------------------ progress metrics

/// Coverage (what is annotated), completeness (required fields answered) and verification
/// (what people approved) are counted separately: a full dataset is not a verified one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metrics {
    pub pages: usize,
    pub pages_covered: usize,
    pub pages_awaiting_inspection: usize,
    pub total: usize,
    pub awaiting_review: usize,
    pub incomplete_required: usize,
    pub complete_required: usize,
    pub verified_transcription: usize,
    pub verified_geometry: usize,
    pub verified_order: usize,
    pub fully_approved: usize,
    pub provisional_chars: usize,
    pub gold: usize,
}

impl Metrics {
    pub fn add(&mut self, o: &Metrics) {
        self.pages += o.pages;
        self.pages_covered += o.pages_covered;
        self.pages_awaiting_inspection += o.pages_awaiting_inspection;
        self.total += o.total;
        self.awaiting_review += o.awaiting_review;
        self.incomplete_required += o.incomplete_required;
        self.complete_required += o.complete_required;
        self.verified_transcription += o.verified_transcription;
        self.verified_geometry += o.verified_geometry;
        self.verified_order += o.verified_order;
        self.fully_approved += o.fully_approved;
        self.provisional_chars += o.provisional_chars;
        self.gold += o.gold;
    }
}

pub fn metrics(pages: &[&PageFile], cfg: &ProjectConfig) -> Metrics {
    let mut m = Metrics { pages: pages.len(), ..Default::default() };
    for p in pages {
        if p.completeness.no_text || p.annotations.iter().any(|a| a.level.is_text()) {
            m.pages_covered += 1;
        }
        if !p.completeness.inspected {
            m.pages_awaiting_inspection += 1;
        }
        for a in &p.annotations {
            m.total += 1;
            if a.review.state.needs_work() || a.review.state == ReviewState::Submitted || a.review.needs_rereview {
                m.awaiting_review += 1;
            }
            if needs(a, p, cfg).iter().any(|n| matches!(n.kind, NeedKind::Missing | NeedKind::Invalid | NeedKind::Stale)) {
                m.incomplete_required += 1;
            } else {
                m.complete_required += 1;
            }
            let v = |d: Dimension| review::valid_approvals(a).any(|x| x.dimension == d);
            m.verified_transcription += v(Dimension::Transcription) as usize;
            m.verified_geometry += v(Dimension::Geometry) as usize;
            m.verified_order += v(Dimension::ReadingOrder) as usize;
            if !review::full_reviewers(a, &cfg.review).is_empty() && !a.review.needs_rereview {
                m.fully_approved += 1;
            }
            if a.provenance.origin == Origin::Heuristic && a.review.state == ReviewState::AiProposed {
                m.provisional_chars += 1;
            }
            if a.review.gold.is_some() {
                m.gold += 1;
            }
        }
    }
    m
}

// ------------------------------------------------------------------ shape helpers

/// The same outline as a polygon (boxes and quadrilaterals keep their corners).
pub fn to_polygon(g: &Geometry) -> Geometry {
    match g {
        Geometry::Polygon { .. } => g.clone(),
        _ => Geometry::Polygon { points: g.outline().iter().map(|p| [geom::r2(p[0]), geom::r2(p[1])]).collect() },
    }
}

/// The shape as a quadrilateral: its own corners, or the tightest rotated rectangle of a polygon.
pub fn to_quad(g: &Geometry) -> Geometry {
    match g {
        Geometry::Quad { .. } => g.clone(),
        _ => match g.corners() {
            Some(q) => Geometry::Quad { points: q.map(|p| [geom::r2(p[0]), geom::r2(p[1])]) },
            None => {
                let (c, s, ang) = geom::min_area_rect(&g.outline());
                Geometry::Quad { points: geom::order_quad(geom::rect_corners(c, s, ang)).map(|p| [geom::r2(p[0]), geom::r2(p[1])]) }
            }
        },
    }
}

/// The shape as a box: rectangles keep their rotation, other shapes get their upright bounds.
pub fn to_box(g: &Geometry) -> Geometry {
    match g {
        Geometry::Box { .. } => g.clone(),
        _ => quad_to_box(&to_quad(g)).filter(|_| matches!(g, Geometry::Quad { .. })).unwrap_or_else(|| {
            let (lo, hi) = g.bounds();
            Geometry::Box { x: geom::r2(lo[0]), y: geom::r2(lo[1]), w: geom::r2(hi[0] - lo[0]), h: geom::r2(hi[1] - lo[1]), rotation_deg: 0.0 }
        }),
    }
}

/// Rectangular quadrilaterals are stored as boxes; anything else is left as it is.
pub fn normalize_shape(g: Geometry) -> Geometry {
    quad_to_box(&g).unwrap_or(g)
}

/// A box tilted by a small angle (0 < |angle| <= `max_deg`): its upright version, same centre and size.
pub fn straighten(g: &Geometry, max_deg: f64) -> Option<Geometry> {
    let Geometry::Box { x, y, w, h, rotation_deg } = g else { return None };
    (rotation_deg.abs() > 0.0 && rotation_deg.abs() <= max_deg).then(|| Geometry::Box { x: *x, y: *y, w: *w, h: *h, rotation_deg: 0.0 })
}

/// Add a corner on the edge nearest to `p` (within `tol`). Boxes and quadrilaterals become polygons.
pub fn insert_point(g: &mut Geometry, p: P, tol: f64) -> bool {
    let poly = to_polygon(g);
    let Geometry::Polygon { mut points } = poly else { return false };
    let n = points.len();
    let best = (0..n).map(|i| (i, geom::dist_to_segment(p, points[i], points[(i + 1) % n]))).min_by(|a, b| a.1.total_cmp(&b.1));
    match best {
        Some((i, d)) if d < tol => {
            points.insert(i + 1, [geom::r2(p[0]), geom::r2(p[1])]);
            *g = Geometry::Polygon { points };
            true
        }
        _ => false,
    }
}

/// A quadrilateral that is (nearly) a rectangle, as an equivalent rotated box.
pub fn quad_to_box(g: &Geometry) -> Option<Geometry> {
    let Geometry::Quad { points } = g else { return None };
    let (x, y, w, h, rotation_deg) = geom::quad_as_box(points, 2.5, 0.04)?;
    Some(Geometry::Box { x: geom::r2(x), y: geom::r2(y), w: geom::r2(w), h: geom::r2(h), rotation_deg: geom::r2(rotation_deg) })
}

/// Keep untouched character proposals fitted to their line while the line is being resized or
/// moved (real-time preview). Returns the ids that were refitted.
pub fn refit_children(page: &mut PageFile, id: &str, cfg: &ProjectConfig) -> Vec<String> {
    let Some(a) = page.get(id).cloned() else { return Vec::new() };
    let kids: Vec<(String, [usize; 2], Option<[f64; 4]>)> = page
        .annotations
        .iter()
        .filter(|c| c.level == Level::Char && c.parent.as_deref() == Some(id) && untouched_proposal(c))
        .filter_map(|c| c.provenance.heuristic.as_ref().map(|h| (c.id.clone(), h.span, h.cell)))
        .collect();
    if kids.is_empty() {
        return Vec::new();
    }
    let (frame, _) = frame_for(&a, page);
    let (props, _) = propose_chars(&a, page, &cfg.quick.chars);
    let mut out = Vec::new();
    for (cid, span, cell) in kids {
        // a remembered cell keeps its own size; otherwise fall back to a fresh proposal
        let quad = match cell {
            Some(c) => Some(cell_quad(&frame, c)),
            None => props.iter().find(|p| p.span == span).map(|p| p.quad),
        };
        if let (Some(q), Some(c)) = (quad, page.get_mut(&cid)) {
            let g = normalize_shape(Geometry::Quad { points: q });
            if c.geometry != g {
                c.geometry = g;
                out.push(cid);
            }
        }
    }
    out
}

/// Parents must be a coarser level: character < word/line < region < container < panel.
/// Levels may be skipped (a line directly in a balloon is fine).
pub fn parent_allowed(child: Level, parent: Level) -> bool {
    parent != Level::Page && parent.rank() < child.rank()
}

/// After drawing a new annotation, adopt the finer annotations it now encloses when it is a
/// tighter home for them than their current parent.
pub fn adopt_children(page: &mut PageFile, id: &str) -> usize {
    let Some(a) = page.get(id).cloned() else { return 0 };
    let area = a.geometry.area();
    let parent_area = |p: &Option<String>, page: &PageFile| p.as_deref().and_then(|p| page.get(p)).map(|p| (p.level, p.geometry.area()));
    let mut ids = Vec::new();
    for c in &page.annotations {
        if c.id == a.id || !parent_allowed(c.level, a.level) {
            continue;
        }
        let (lo, hi) = c.geometry.bounds();
        if !a.geometry.contains([(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0], 0.0) {
            continue;
        }
        let better = match parent_area(&c.parent, page) {
            None => true,
            Some((pl, pa)) => pl.rank() < a.level.rank() || (pl == a.level && pa > area),
        };
        if better && c.parent.as_deref() != Some(id) {
            ids.push(c.id.clone());
        }
    }
    for cid in &ids {
        if let Some(c) = page.get_mut(cid) {
            c.parent = Some(id.to_string());
        }
    }
    ids.len()
}

pub const REGION_ALGO: &str = "labeldesk.region_group";

/// A proposed text region around lines that sit close together.
#[derive(Clone, Debug, PartialEq)]
pub struct RegionSuggestion {
    pub lines: Vec<String>,
    pub bounds: (P, P),
    pub parent: Option<String>,
}

/// Group nearby lines (same parent, same writing direction, next to each other across the
/// writing direction and overlapping along it) that are not inside a text region yet.
pub fn suggest_regions(page: &PageFile) -> Vec<RegionSuggestion> {
    let index: std::collections::HashMap<&str, &Annotation> = page.annotations.iter().map(|a| (a.id.as_str(), a)).collect();
    let lines: Vec<&Annotation> = page
        .annotations
        .iter()
        .filter(|a| a.level == Level::Line)
        .filter(|a| a.parent.as_deref().and_then(|p| index.get(p)).is_none_or(|p| p.level != Level::Region))
        .collect();
    let n = lines.len();
    let mut root: Vec<usize> = (0..n).collect();
    fn find(r: &mut Vec<usize>, i: usize) -> usize {
        let mut i = i;
        while r[i] != i {
            r[i] = r[r[i]];
            i = r[i];
        }
        i
    }
    let rects: Vec<(P, P)> = lines.iter().map(|a| a.geometry.bounds()).collect();
    let vertical: Vec<bool> = lines.iter().map(|a| a.transcription.as_ref().is_some_and(is_vertical)).collect();
    for i in 0..n {
        for j in i + 1..n {
            if lines[i].parent != lines[j].parent || vertical[i] != vertical[j] {
                continue;
            }
            let (a, b) = (rects[i], rects[j]);
            // along = writing direction, across = line-to-line direction
            let (al, ac) = if vertical[i] { (1, 0) } else { (0, 1) };
            let along = overlap_1d(a.0[al], a.1[al], b.0[al], b.1[al]);
            let short = (a.1[al] - a.0[al]).min(b.1[al] - b.0[al]).max(1.0);
            let gap = (a.0[ac].max(b.0[ac]) - a.1[ac].min(b.1[ac])).max(0.0);
            let thick = (a.1[ac] - a.0[ac]).min(b.1[ac] - b.0[ac]).max(1.0);
            if along >= 0.3 * short && gap <= 0.8 * thick {
                let (ri, rj) = (find(&mut root, i), find(&mut root, j));
                root[ri] = rj;
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..n {
        let r = find(&mut root, i);
        groups.entry(r).or_default().push(i);
    }
    groups
        .into_values()
        .filter(|g| g.len() >= 2)
        .map(|g| {
            let pts: Vec<P> = g.iter().flat_map(|&i| [rects[i].0, rects[i].1]).collect();
            let (lo, hi) = geom::bounds(&pts);
            RegionSuggestion { lines: g.iter().map(|&i| lines[i].id.clone()).collect(), bounds: ([lo[0] - 3.0, lo[1] - 3.0], [hi[0] + 3.0, hi[1] + 3.0]), parent: lines[g[0]].parent.clone() }
        })
        .collect()
}

/// Create a text region (as an unverified proposal) for a suggestion and move its lines into it.
pub fn make_region(page: &mut PageFile, s: &RegionSuggestion, user: &str, now: &str) -> String {
    let id = crate::util::new_id("a");
    let (lo, hi) = s.bounds;
    let mut r = Annotation::new(id.clone(), Level::Region, &page.page_id, Geometry::Box { x: geom::r2(lo[0]), y: geom::r2(lo[1]), w: geom::r2(hi[0] - lo[0]), h: geom::r2(hi[1] - lo[1]), rotation_deg: 0.0 }, user, now);
    r.parent = s.parent.clone();
    let mut classes: BTreeMap<String, usize> = BTreeMap::new();
    let mut texts = Vec::new();
    for lid in &s.lines {
        if let Some(l) = page.get(lid) {
            for c in &l.classes {
                *classes.entry(c.clone()).or_default() += 1;
            }
            texts.push(l.text().to_string());
        }
    }
    if let Some((c, _)) = classes.into_iter().max_by_key(|x| x.1) {
        r.classes.insert(c);
    }
    r.provenance = Provenance {
        origin: Origin::Heuristic,
        ai: None,
        fields: [("geometry".to_string(), FieldState::HeuristicProposal)].into_iter().collect(),
        heuristic: Some(HeuristicOrigin {
            algorithm: REGION_ALGO.into(),
            version: "1".into(),
            source: s.lines.first().cloned().unwrap_or_default(),
            source_text: texts.join("\n"),
            source_transcription_revision: 0,
            parent_geometry_revision: 0,
            span: [0, 0],
            frame: "axis".into(),
            cell: None,
            pinned: false,
        }),
    };
    r.review.state = ReviewState::AiProposed;
    page.annotations.push(r);
    for lid in &s.lines {
        if let Some(l) = page.get_mut(lid) {
            l.parent = Some(id.clone());
        }
    }
    id
}

// ------------------------------------------------------------------ taxonomy update

/// Labels on this page still using a retired text type (see `RETIRED_CLASSES`).
pub fn retired_labels(page: &PageFile) -> usize {
    page.annotations.iter().filter(|a| RETIRED_CLASSES.iter().any(|(old, _, _, _)| a.classes.contains(*old))).count()
}

/// Move retired text types to their replacement type, attribute and tag (so no precision is
/// lost). Returns labels changed.
pub fn migrate_classes(page: &mut PageFile) -> usize {
    let mut n = 0;
    for a in page.annotations.iter_mut() {
        let mut changed = false;
        for (old, new, attr, tag) in RETIRED_CLASSES {
            if a.classes.remove(old) {
                changed = true;
                if let Some(c) = new {
                    a.classes.insert(c.to_string());
                }
                if let Some(at) = attr {
                    a.attributes.insert(at.to_string());
                }
                if let Some(t) = tag {
                    a.tags.insert(t.to_string());
                }
            }
        }
        n += changed as usize;
    }
    n
}

/// Update the project's type list: drop retired types, add the new ones, keep the attributes
/// they became. Returns true when something changed.
pub fn migrate_config(cfg: &mut ProjectConfig) -> bool {
    let before = cfg.clone();
    let had_old = cfg.text_classes.iter().any(|c| RETIRED_CLASSES.iter().any(|r| r.0 == c.id));
    cfg.text_classes.retain(|c| !RETIRED_CLASSES.iter().any(|(old, _, _, _)| c.id == *old));
    if had_old {
        // the broad types first, in their usual order; a project's own types keep their place
        let mut new: Vec<ClassDef> = DEFAULT_CLASSES.iter().filter(|(id, _, _)| *id != "other").map(|(id, n, c)| cfg.text_classes.iter().find(|x| x.id == *id).cloned().unwrap_or(ClassDef { id: id.to_string(), name: n.to_string(), color: *c })).collect();
        new.extend(cfg.text_classes.iter().filter(|c| !DEFAULT_CLASSES.iter().any(|d| d.0 == c.id) ).cloned());
        let other = cfg.text_classes.iter().find(|c| c.id == "other").cloned().unwrap_or(ClassDef { id: "other".into(), name: "Other / unknown".into(), color: [120, 144, 156] });
        new.push(other);
        cfg.text_classes = new;
    }
    // what pointed at an old type now points at its new one
    for o in cfg.level_overrides.iter_mut() {
        o.class = current_class(&o.class).to_string();
    }
    let mut seen = std::collections::BTreeSet::new();
    cfg.level_overrides.retain(|o| seen.insert((o.class.clone(), o.level)));
    let mut un: Vec<String> = cfg.reading.unordered_classes.iter().map(|c| current_class(c).to_string()).collect();
    un.dedup();
    let mut seen = std::collections::BTreeSet::new();
    un.retain(|c| seen.insert(c.clone()));
    cfg.reading.unordered_classes = un;
    cfg.attributes.retain(|a| a != "rotated");
    for at in ["handwritten", "monospace"] {
        if !cfg.attributes.iter().any(|a| a == at) {
            cfg.attributes.insert(0, at.into());
        }
    }
    *cfg != before
}

// ------------------------------------------------------------------ grouping

/// The next coarser level a group of `level` labels goes into (skipping disabled levels).
pub fn coarser_level(level: Level, cfg: &ProjectConfig) -> Option<Level> {
    Level::DRAWABLE.iter().rev().copied().filter(|l| l.rank() < level.rank()).find(|l| cfg.levels.get(l) != Some(&Requirement::Disabled))
}

/// Group the selected labels into one new parent around them. The group takes the finest
/// coarser level than all of them, the common parent of the members, and the most common
/// text type. Returns (new id, its level, members).
pub fn group_into(page: &mut PageFile, ids: &[String], cfg: &ProjectConfig, user: &str, now: &str) -> Option<(String, Level, usize)> {
    let mut members: Vec<Annotation> = ids.iter().filter_map(|id| page.get(id).cloned()).collect();
    // members inside another member move with it
    let inside = |a: &Annotation| {
        let mut cur = a.parent.clone();
        while let Some(p) = cur {
            if ids.contains(&p) {
                return true;
            }
            cur = page.get(&p).and_then(|x| x.parent.clone());
        }
        false
    };
    members.retain(|m| !inside(m));
    if members.is_empty() {
        return None;
    }
    let coarsest = members.iter().map(|a| a.level).min_by_key(|l| l.rank())?;
    let level = coarser_level(coarsest, cfg)?;
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    for a in &members {
        let (l, h) = a.geometry.bounds();
        lo = [lo[0].min(l[0]), lo[1].min(l[1])];
        hi = [hi[0].max(h[0]), hi[1].max(h[1])];
    }
    let pad = 2.0;
    let (lo, hi) = ([(lo[0] - pad).max(0.0), (lo[1] - pad).max(0.0)], [hi[0] + pad, hi[1] + pad]);
    // the closest ancestor shared by every member that may hold the new level
    let chain = |a: &Annotation| {
        let mut v = Vec::new();
        let mut cur = a.parent.clone();
        while let Some(p) = cur {
            let next = page.get(&p).and_then(|x| x.parent.clone());
            v.push(p);
            cur = next;
        }
        v
    };
    let first = chain(&members[0]);
    let parent = first.into_iter().find(|p| members[1..].iter().all(|m| chain(m).contains(p)) && page.get(p).is_some_and(|x| parent_allowed(level, x.level)));
    let id = crate::util::new_id("a");
    let shape = tilted_group_box(&members, pad).unwrap_or(Geometry::Box { x: geom::r2(lo[0]), y: geom::r2(lo[1]), w: geom::r2(hi[0] - lo[0]), h: geom::r2(hi[1] - lo[1]), rotation_deg: 0.0 });
    let mut g = Annotation::new(id.clone(), level, &page.page_id, shape, user, now);
    g.parent = parent;
    let mut classes: BTreeMap<String, usize> = BTreeMap::new();
    for m in &members {
        for c in &m.classes {
            *classes.entry(c.clone()).or_default() += 1;
        }
    }
    if level != Level::Panel {
        if let Some((c, _)) = classes.into_iter().max_by_key(|x| x.1) {
            g.classes.insert(c);
        }
    }
    page.annotations.push(g);
    for m in &members {
        if let Some(x) = page.get_mut(&m.id) {
            x.parent = Some(id.clone());
            x.provenance.fields.insert("parent".into(), FieldState::Manual);
        }
    }
    Some((id, level, members.len()))
}

// ------------------------------------------------------------------ keyboard shape edits

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

/// Grow (`d > 0`) or shrink (`d < 0`) one side of a shape by `d` pixels, or move the whole
/// shape (`whole`) by `d` towards that side. Boxes change in their own frame.
pub fn nudge_shape(g: &Geometry, side: Side, d: f64, whole: bool) -> Geometry {
    let (dx, dy) = match side {
        Side::Left => (-d, 0.0),
        Side::Right => (d, 0.0),
        Side::Top => (0.0, -d),
        Side::Bottom => (0.0, d),
    };
    match g {
        Geometry::Box { x, y, w, h, rotation_deg } => {
            let (mut x, mut y, mut w, mut h) = (*x, *y, *w, *h);
            if whole {
                x += dx;
                y += dy;
            } else {
                match side {
                    Side::Left => {
                        x -= d;
                        w += d;
                    }
                    Side::Right => w += d,
                    Side::Top => {
                        y -= d;
                        h += d;
                    }
                    Side::Bottom => h += d,
                }
            }
            if w < 1.0 || h < 1.0 {
                return g.clone();
            }
            Geometry::Box { x: geom::r2(x), y: geom::r2(y), w: geom::r2(w), h: geom::r2(h), rotation_deg: *rotation_deg }
        }
        _ => {
            let pts = g.outline();
            let (lo, hi) = g.bounds();
            let c = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
            let moved: Vec<P> = pts
                .iter()
                .map(|p| {
                    let on_side = whole
                        || match side {
                            Side::Left => p[0] < c[0],
                            Side::Right => p[0] > c[0],
                            Side::Top => p[1] < c[1],
                            Side::Bottom => p[1] > c[1],
                        };
                    if on_side { [geom::r2(p[0] + dx), geom::r2(p[1] + dy)] } else { *p }
                })
                .collect();
            match g {
                Geometry::Quad { .. } if moved.len() == 4 => Geometry::Quad { points: [moved[0], moved[1], moved[2], moved[3]] },
                _ => Geometry::Polygon { points: moved },
            }
        }
    }
}

// --------------------------------------------------------------------------- second readings

/// The text a reading comparison looks at: no spaces or line breaks, full-width letters, digits
/// and punctuation as their plain forms (`？` = `?`), so two readers that only lay text out
/// differently count as agreeing.
pub fn text_key(t: &str) -> String {
    t.chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c as u32 {
            0xFF01..=0xFF5E => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            _ => c,
        })
        .collect()
}

/// Two readings say the same thing (see [`text_key`]).
pub fn same_reading(a: &str, b: &str) -> bool {
    text_key(a) == text_key(b)
}

/// What an independent second model read for a label, for auditing.
#[derive(Clone, Debug, PartialEq)]
pub struct SecondReading {
    /// The model that read it the second time.
    pub model: String,
    pub text: String,
    /// It says the same as the label's current text.
    pub agrees: bool,
    pub score: Option<f64>,
}

/// The latest reading of `a` by a model other than the one that proposed its text: a
/// second-reading run, or a "read again" of this label. `None` when no other model read it.
pub fn second_reading(page: &PageFile, a: &Annotation) -> Option<SecondReading> {
    let first = a.provenance.ai.as_ref().map(|x| x.model.as_str()).unwrap_or("");
    for run in page.inference_runs.iter().rev() {
        if run.model.name == first {
            continue;
        }
        let own = matches!(&run.scope, RunScope::Annotation { annotation_id, .. } if *annotation_id == a.id);
        let p = if own && run.predictions.len() == 1 && run.predictions[0].level.is_none() {
            run.predictions.first()
        } else if run.config.get("task").and_then(|t| t.as_str()) == Some(crate::ai::SECOND_READING) {
            run.predictions.iter().find(|p| p.annotation_id.as_deref() == Some(a.id.as_str()))
        } else {
            None
        };
        if let Some(p) = p {
            return Some(SecondReading { model: run.model.name.clone(), text: p.text.clone(), agrees: same_reading(&p.text, a.text()), score: p.recognition_score });
        }
    }
    None
}

/// What the text check said about a line's current text.
#[derive(Clone, Debug, PartialEq)]
pub struct TextCheck {
    pub model: String,
    /// Doubtful characters (empty: the text looks plausible).
    pub flags: Vec<crate::textcheck::Flag>,
}

impl TextCheck {
    pub fn doubtful(&self) -> bool {
        !self.flags.is_empty()
    }
    /// The text with the suggestions put in, when there are any.
    pub fn suggested(&self, text: &str) -> Option<String> {
        let s = crate::textcheck::suggested_text(text, &self.flags);
        (s != text).then_some(s)
    }
}

/// The latest text check of `a`, when it checked the text the label has now (an edit since makes
/// it out of date: `None`).
pub fn text_check(page: &PageFile, a: &Annotation) -> Option<TextCheck> {
    for run in page.inference_runs.iter().rev() {
        if run.config.get("task").and_then(|t| t.as_str()) != Some(crate::ai::TEXT_CHECK) {
            continue;
        }
        let Some(p) = run.predictions.iter().find(|p| p.annotation_id.as_deref() == Some(a.id.as_str())) else { continue };
        if p.text != a.text() {
            return None;
        }
        let flags = run.config.get("flags").and_then(|f| f.get(&a.id)).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
        return Some(TextCheck { model: run.model.name.clone(), flags });
    }
    None
}

// ------------------------------------------------------------------ model confidence

/// Below this score the reading model was unsure of a character: it is marked and its line
/// comes first when the least sure lines are checked first.
pub const WEAK_CHAR: f64 = 0.7;
/// A line starts ticked on the transcription sheet only when its least sure character is at
/// least this sure (and the two readers agree).
pub const SURE_LINE: f64 = 0.85;

/// How sure the reading model was of a line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sureness {
    /// The score of its least sure character (or the line's own score without character boxes).
    pub weakest: Option<f64>,
    /// (grapheme index in the line's text, score) of characters below `WEAK_CHAR`.
    pub weak: Vec<(usize, f64)>,
}

/// The reading model's scores of a line's characters (its character boxes, in reading order,
/// paired with the line's non-space graphemes when they still say the same thing).
pub fn sureness(page: &PageFile, a: &Annotation) -> Sureness {
    use unicode_segmentation::UnicodeSegmentation;
    let mut kids: Vec<&Annotation> = page.annotations.iter().filter(|c| c.level == Level::Char && c.parent.as_deref() == Some(a.id.as_str())).collect();
    kids.sort_by_cached_key(|c| reading_key(page, c));
    let scored: Vec<(&str, f64)> = kids.iter().filter_map(|c| c.provenance.ai.as_ref().and_then(|x| x.detection_score).map(|s| (c.text(), s))).collect();
    if scored.is_empty() || scored.len() != kids.len() {
        let own = a.provenance.ai.as_ref().and_then(|x| x.recognition_score);
        return Sureness { weakest: own, weak: Vec::new() };
    }
    let graphemes: Vec<(usize, &str)> = a.text().graphemes(true).enumerate().filter(|(_, g)| !g.trim().is_empty()).collect();
    let mut weak = Vec::new();
    let mut weakest = f64::INFINITY;
    let lined_up = graphemes.len() == scored.len();
    for (k, (t, s)) in scored.iter().enumerate() {
        // a character a person retyped is no longer the model's: its score does not count
        if lined_up && graphemes[k].1 != *t {
            continue;
        }
        weakest = weakest.min(*s);
        if lined_up && *s < WEAK_CHAR {
            weak.push((graphemes[k].0, *s));
        }
    }
    Sureness { weakest: weakest.is_finite().then_some(weakest), weak }
}

/// How much a line needs a person's eye, highest first, with the reasons (for ordering the
/// audit: lines the readers disagree on, the text check doubts, or the model was unsure of).
pub fn doubt(page: &PageFile, a: &Annotation) -> (f64, Vec<&'static str>) {
    if a.text().trim().is_empty() {
        return (5.0, vec!["no text"]);
    }
    let mut d = 0.0;
    let mut why = Vec::new();
    match second_reading(page, a) {
        Some(s) if !s.agrees => {
            d += 2.0;
            why.push("the readers differ");
        }
        None => {
            d += 0.3;
            why.push("read by one model");
        }
        _ => {}
    }
    if text_check(page, a).is_some_and(|c| c.doubtful()) {
        d += 1.5;
        why.push("the text check doubts it");
    }
    if let Some(w) = sureness(page, a).weakest {
        if w < WEAK_CHAR {
            d += 1.0 + (WEAK_CHAR - w);
            why.push("the model was unsure of a character");
        } else {
            d += (1.0 - w) * 0.5;
        }
    }
    (d, why)
}

// ------------------------------------------------------------------ fitting boxes to the ink

/// Fit a box to the ink it holds: shrink it to its strokes, and grow it over strokes it cuts
/// off (a character clipped by a few pixels, a dakuten left outside). Works in the shape's own
/// frame, so rotated boxes and quadrilaterals keep their angle.
///
/// The area around the box (a margin of about 60% of its short side) is thresholded
/// against its background; each connected stroke that lies mostly inside the box belongs to
/// it. For a character, small strokes just beside those (dakuten, dots) are added too, as long
/// as they lie inside `within` (its line: furigana beside the line stays out). Strokes that run
/// out of the searched area (balloon outlines, panel borders) or sit in a neighbour's box
/// (`others`: the boxes of the same kind next to it) stay out. `None` when no side would move
/// by `min_gain` pixels or more.
pub fn fit_to_ink(img: &image::RgbaImage, a: &Annotation, others: &[Geometry], within: Option<&Geometry>, pad: f64, min_gain: f64) -> Option<Geometry> {
    let q = a.geometry.corners()?;
    let (fw, fh) = geom::proposed_size(&q);
    let (fw, fh) = (fw as f64, fh as f64);
    if fw < 3.0 || fh < 3.0 {
        return None;
    }
    let m = (fw.min(fh) * 0.6).clamp(8.0, 64.0);
    // a point of the shape's frame (u across, v down, in pixels; outside the shape too)
    let at = |u: f64, v: f64| -> P {
        let (u, v) = (u / fw, v / fh);
        let top = [q[0][0] + (q[1][0] - q[0][0]) * u, q[0][1] + (q[1][1] - q[0][1]) * u];
        let bot = [q[3][0] + (q[2][0] - q[3][0]) * u, q[3][1] + (q[2][1] - q[3][1]) * u];
        [top[0] + (bot[0] - top[0]) * v, top[1] + (bot[1] - top[1]) * v]
    };
    let eq = [at(-m, -m), at(fw + m, -m), at(fw + m, fh + m), at(-m, fh + m)];
    let (ew, eh) = (fw + 2.0 * m, fh + 2.0 * m);
    let scale = (600.0 / ew.max(eh)).min(2.0);
    let (w, h) = (((ew * scale).round() as u32).max(4), ((eh * scale).round() as u32).max(4));
    let flat = geom::warp_quad(img, &eq, w, h)?;
    let lum: Vec<f64> = flat.pixels().map(|p| {
        let al = p[3] as f64 / 255.0;
        (0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64) * al + 255.0 * (1.0 - al)
    }).collect();
    let mut sorted = lum.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let n = sorted.len();
    let bg = sorted[n / 2];
    // the ink's own colour (its extreme half-percent), so the threshold barely depends on how
    // much background the searched area holds: fitting twice gives the same box
    let (lo_ink, hi_ink) = (sorted[n / 200], sorted[n - 1 - n / 200]);
    let dark = bg - lo_ink >= hi_ink - bg;
    let contrast = if dark { bg - lo_ink } else { hi_ink - bg };
    if contrast < 40.0 {
        return None;
    }
    let thr = (contrast * 0.5).max(35.0);
    let ink: Vec<bool> = lum.iter().map(|l| if dark { *l < bg - thr } else { *l > bg + thr }).collect();
    let (wi, hi) = (w as usize, h as usize);
    // the box itself and the neighbours' boxes, in the flat picture
    let own = [m * scale, m * scale, (m + fw) * scale, (m + fh) * scale];
    let to_flat = geom::homography(&eq, &[[0.0, 0.0], [w as f64, 0.0], [w as f64, h as f64], [0.0, h as f64]])?;
    let neighbours: Vec<[f64; 4]> = others
        .iter()
        .filter_map(|g| {
            let c = g.corners().unwrap_or_else(|| {
                let (lo, hi) = g.bounds();
                [lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]]
            });
            let f: Vec<P> = c.iter().map(|p| geom::apply_h(&to_flat, *p)).collect();
            let b = [f.iter().map(|p| p[0]).fold(f64::MAX, f64::min), f.iter().map(|p| p[1]).fold(f64::MAX, f64::min), f.iter().map(|p| p[0]).fold(f64::MIN, f64::max), f.iter().map(|p| p[1]).fold(f64::MIN, f64::max)];
            (b[2] > 0.0 && b[3] > 0.0 && b[0] < w as f64 && b[1] < h as f64).then_some(b)
        })
        .collect();
    let inside = |b: &[f64; 4], x: f64, y: f64| x >= b[0] && x < b[2] && y >= b[1] && y < b[3];
    let parent: Option<[f64; 4]> = within.map(|g| {
        let c = g.corners().unwrap_or_else(|| {
            let (lo, hi) = g.bounds();
            [lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]]
        });
        let f: Vec<P> = c.iter().map(|p| geom::apply_h(&to_flat, *p)).collect();
        [f.iter().map(|p| p[0]).fold(f64::MAX, f64::min), f.iter().map(|p| p[1]).fold(f64::MAX, f64::min), f.iter().map(|p| p[0]).fold(f64::MIN, f64::max), f.iter().map(|p| p[1]).fold(f64::MIN, f64::max)]
    });
    // connected strokes (8-neighbours)
    struct Comp {
        n: usize,
        inn: usize,
        b: [usize; 4],
        edge: bool,
        sx: f64,
        sy: f64,
    }
    let mut label = vec![u32::MAX; wi * hi];
    let mut comps: Vec<Comp> = Vec::new();
    let mut stack = Vec::new();
    for start in 0..wi * hi {
        if !ink[start] || label[start] != u32::MAX {
            continue;
        }
        let id = comps.len() as u32;
        let mut c = Comp { n: 0, inn: 0, b: [usize::MAX, usize::MAX, 0, 0], edge: false, sx: 0.0, sy: 0.0 };
        label[start] = id;
        stack.push(start);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % wi, i / wi);
            c.n += 1;
            c.sx += x as f64;
            c.sy += y as f64;
            c.b = [c.b[0].min(x), c.b[1].min(y), c.b[2].max(x), c.b[3].max(y)];
            if inside(&own, x as f64 + 0.5, y as f64 + 0.5) {
                c.inn += 1;
            }
            if x == 0 || y == 0 || x + 1 == wi || y + 1 == hi {
                c.edge = true;
            }
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= wi as i64 || ny >= hi as i64 {
                        continue;
                    }
                    let j = ny as usize * wi + nx as usize;
                    if ink[j] && label[j] == u32::MAX {
                        label[j] = id;
                        stack.push(j);
                    }
                }
            }
        }
        comps.push(c);
    }
    // specks smaller than about 2×2 page pixels are noise
    let speck = ((2.0 * scale) * (2.0 * scale)).max(2.0) as usize;
    let centre = |c: &Comp| (c.sx / c.n as f64 + 0.5, c.sy / c.n as f64 + 0.5);
    let neighbours_own = |c: &Comp| {
        let (x, y) = centre(c);
        !inside(&own, x, y) && neighbours.iter().any(|b| inside(b, x, y))
    };
    let (bw, bh) = (own[2] - own[0], own[3] - own[1]);
    let mut keep = vec![false; comps.len()];
    for (k, c) in comps.iter().enumerate() {
        if c.n < speck || c.inn == 0 {
            continue;
        }
        let frac = c.inn as f64 / c.n as f64;
        let (cw, ch) = ((c.b[2] - c.b[0] + 1) as f64, (c.b[3] - c.b[1] + 1) as f64);
        // outlines and borders running through: they leave the searched area or dwarf the box
        if (c.edge && frac < 0.8) || ((cw > bw * 2.5 || ch > bh * 2.5) && frac < 0.8) {
            continue;
        }
        // thin strokes cut by the box: how much of the stroke's own extent lies in the box
        let ix = (own[2].min(c.b[2] as f64 + 1.0) - own[0].max(c.b[0] as f64)).max(0.0);
        let iy = (own[3].min(c.b[3] as f64 + 1.0) - own[1].max(c.b[1] as f64)).max(0.0);
        let overlap = ix * iy / (cw * ch);
        let enough = frac >= 0.35 || overlap >= 0.4 || c.inn as f64 >= (bw * bh * 0.02).max(6.0 * scale * scale);
        if enough && !(neighbours_own(c) && frac < 0.6) {
            keep[k] = true;
        }
    }
    if !keep.iter().any(|k| *k) {
        return None;
    }
    let union = |keep: &[bool]| {
        let mut u = [usize::MAX, usize::MAX, 0usize, 0usize];
        for (k, c) in comps.iter().enumerate() {
            if keep[k] {
                u = [u[0].min(c.b[0]), u[1].min(c.b[1]), u[2].max(c.b[2]), u[3].max(c.b[3])];
            }
        }
        u
    };
    // small strokes right beside what belongs to a character (dakuten, dots of i and j)
    let u = union(&keep);
    let (uw, uh) = ((u[2] - u[0] + 1) as f64, (u[3] - u[1] + 1) as f64);
    let kept_n: usize = comps.iter().zip(&keep).filter(|(_, k)| **k).map(|(c, _)| c.n).sum();
    let gap = uw.min(uh) * 0.35;
    for (k, c) in comps.iter().enumerate() {
        if a.level != Level::Char || keep[k] || c.edge || c.n < speck || neighbours_own(c) {
            continue;
        }
        let (x, y) = centre(c);
        if parent.is_some_and(|b| !inside(&b, x, y)) {
            continue;
        }
        let (cw, ch) = ((c.b[2] - c.b[0] + 1) as f64, (c.b[3] - c.b[1] + 1) as f64);
        let dx = (u[0] as f64 - c.b[2] as f64).max(c.b[0] as f64 - u[2] as f64).max(0.0);
        let dy = (u[1] as f64 - c.b[3] as f64).max(c.b[1] as f64 - u[3] as f64).max(0.0);
        // small in one direction at least (a dakuten, the top dash of う), never a whole character
        if (cw <= uw * 0.6 || ch <= uh * 0.6) && c.n * 2 <= kept_n && dx.max(dy) <= gap {
            keep[k] = true;
        }
    }
    let u = union(&keep);
    let ps = pad * scale;
    let fit = [(u[0] as f64 - ps).max(0.0), (u[1] as f64 - ps).max(0.0), (u[2] as f64 + 1.0 + ps).min(w as f64), (u[3] as f64 + 1.0 + ps).min(h as f64)];
    let gain = (0..4).map(|i| (fit[i] - own[i]).abs()).fold(0.0f64, f64::max) / scale;
    if gain < min_gain || fit[2] - fit[0] < 2.0 || fit[3] - fit[1] < 2.0 {
        return None;
    }
    // back to the shape's frame, then to the page
    let f = |x: f64| x / scale - m;
    let r = |p: P| [geom::r2(p[0]), geom::r2(p[1])];
    let nq = [r(at(f(fit[0]), f(fit[1]))), r(at(f(fit[2]), f(fit[1]))), r(at(f(fit[2]), f(fit[3]))), r(at(f(fit[0]), f(fit[3])))];
    Some(match &a.geometry {
        Geometry::Box { rotation_deg, .. } => {
            let (bw, bh) = (geom::dist(nq[0], nq[1]), geom::dist(nq[0], nq[3]));
            let cx = nq.iter().map(|p| p[0]).sum::<f64>() / 4.0;
            let cy = nq.iter().map(|p| p[1]).sum::<f64>() / 4.0;
            Geometry::Box { x: geom::r2(cx - bw / 2.0), y: geom::r2(cy - bh / 2.0), w: geom::r2(bw), h: geom::r2(bh), rotation_deg: *rotation_deg }
        }
        _ => Geometry::Quad { points: nq },
    })
}

/// The boxes a fitted box must not take strokes from: the other labels of its level with the
/// same parent.
pub fn fit_neighbours(page: &PageFile, a: &Annotation) -> Vec<Geometry> {
    page.annotations.iter().filter(|x| x.id != a.id && x.level == a.level && x.parent == a.parent).map(|x| x.geometry.clone()).collect()
}

/// Fit one label to its ink on its page (neighbours and, for characters, the line taken into
/// account). Characters get 1 px of margin, other boxes 2 px.
pub fn fit_label(page: &PageFile, img: &image::RgbaImage, a: &Annotation) -> Option<Geometry> {
    let others = fit_neighbours(page, a);
    let within = (a.level == Level::Char).then(|| a.parent.as_deref().and_then(|p| page.get(p)).map(|p| &p.geometry)).flatten();
    let (pad, gain) = if a.level == Level::Char { (1.0, 1.0) } else { (2.0, 1.5) };
    fit_to_ink(img, a, &others, within, pad, gain)
}

/// Fit these labels to their ink (characters first, so their lines fit around the final
/// characters). Returns how many changed.
pub fn fit_labels(page: &mut PageFile, img: &image::RgbaImage, ids: &[String]) -> usize {
    let mut ids: Vec<&String> = ids.iter().collect();
    ids.sort_by_key(|id| page.get(id).map(|a| a.level != Level::Char).unwrap_or(true));
    let mut n = 0;
    for id in ids {
        let Some(a) = page.get(id).cloned() else { continue };
        if let Some(g) = fit_label(page, img, &a) {
            if let Some(x) = page.get_mut(id) {
                x.geometry = g;
                n += 1;
            }
        }
    }
    n
}

/// The labels that get instance masks: the text itself. Lines and words, and text regions
/// without lines of their own (where the region carries the text). Balloons and panels don't.
pub fn takes_masks(page: &PageFile, a: &Annotation) -> bool {
    match a.level {
        Level::Line | Level::Word => true,
        Level::Region => !page.annotations.iter().any(|l| matches!(l.level, Level::Line | Level::Word) && l.parent.as_deref() == Some(a.id.as_str())),
        _ => false,
    }
}

/// The labels ordered inside `parent` (`None`: the page's top-level labels), in their order.
pub fn ordered_children<'a>(page: &'a PageFile, cfg: &ProjectConfig, parent: Option<&str>) -> Vec<&'a Annotation> {
    let mut v: Vec<&Annotation> = page.annotations.iter().filter(|a| a.parent.as_deref() == parent && a.level != Level::Char && in_sequence(page, a, cfg)).collect();
    v.sort_by_key(|a| (a.reading_order.unwrap_or(u32::MAX), a.level.rank()));
    v
}

/// The tilt of a shape's own frame in degrees (boxes: their rotation; quadrilaterals: their
/// first edge), `None` for polygons.
pub fn shape_angle(g: &Geometry) -> Option<f64> {
    match g {
        Geometry::Box { rotation_deg, .. } => Some(*rotation_deg),
        Geometry::Quad { points } => {
            let d = [points[1][0] - points[0][0], points[1][1] - points[0][1]];
            Some(d[1].atan2(d[0]).to_degrees())
        }
        _ => None,
    }
}

/// A rotated box around tilted members that share their tilt (within 4°): the group follows
/// the lines instead of standing upright around them. `None` when they are upright or differ.
pub fn tilted_group_box(members: &[Annotation], pad: f64) -> Option<Geometry> {
    let angles: Vec<f64> = members.iter().map(|m| shape_angle(&m.geometry)).collect::<Option<Vec<_>>>()?;
    let mean = angles.iter().sum::<f64>() / angles.len() as f64;
    if mean.abs() < 0.5 || angles.iter().any(|a| (a - mean).abs() > 4.0) {
        return None;
    }
    oriented_box(&members.iter().flat_map(|m| m.geometry.outline()).collect::<Vec<P>>(), mean, pad)
}

/// The smallest box at `angle_deg` around `pts`, `pad` pixels larger on every side.
pub fn oriented_box(pts: &[P], angle_deg: f64, pad: f64) -> Option<Geometry> {
    if pts.is_empty() {
        return None;
    }
    let (s, c) = angle_deg.to_radians().sin_cos();
    // into the box's frame
    let local: Vec<P> = pts.iter().map(|p| [p[0] * c + p[1] * s, -p[0] * s + p[1] * c]).collect();
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    for p in &local {
        lo = [lo[0].min(p[0]), lo[1].min(p[1])];
        hi = [hi[0].max(p[0]), hi[1].max(p[1])];
    }
    let (w, h) = (hi[0] - lo[0] + 2.0 * pad, hi[1] - lo[1] + 2.0 * pad);
    let m = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
    // back to the page
    let centre = [m[0] * c - m[1] * s, m[0] * s + m[1] * c];
    Some(Geometry::Box { x: geom::r2(centre[0] - w / 2.0), y: geom::r2(centre[1] - h / 2.0), w: geom::r2(w), h: geom::r2(h), rotation_deg: geom::r2(angle_deg) })
}

/// A polygon hugging a text region's lines: a step for each column (vertical text) or row
/// (horizontal), so the region follows lines of different lengths. `None` when the region has
/// fewer than two lines, or when its box already fits them nearly as well.
pub fn outline_lines(page: &PageFile, region: &Annotation, pad: f64) -> Option<Geometry> {
    let kids: Vec<&Annotation> = page.annotations.iter().filter(|l| matches!(l.level, Level::Line | Level::Word) && l.parent.as_deref() == Some(region.id.as_str())).collect();
    if kids.len() < 2 {
        return None;
    }
    // the tilt of the region, else the one its lines share
    let angle = frame_angle(&region.geometry).or_else(|| {
        let a: Vec<f64> = kids.iter().filter_map(|k| frame_angle(&k.geometry)).collect();
        (a.len() == kids.len()).then(|| a.iter().sum::<f64>() / a.len() as f64)
    });
    let outlines: Vec<Vec<P>> = kids.iter().map(|k| k.geometry.outline()).collect();
    turned_skyline(&outlines, angle.unwrap_or(0.0), pad, |rects| rects.iter().filter(|(lo, hi)| hi[1] - lo[1] > hi[0] - lo[0]).count() * 2 >= rects.len())
}

/// A shape's tilt folded into -45°..45° (the frame its contents follow), `None` when upright or
/// a polygon.
fn frame_angle(g: &Geometry) -> Option<f64> {
    let a = shape_angle(g)?;
    let folded = a - (a / 90.0).round() * 90.0;
    (folded.abs() >= 0.5).then_some(folded)
}

/// [`skyline`] in a turned frame: the outlines are turned upright by `-angle` around their
/// centre, stepped there, and the polygon turned back, so a slanted line's outline follows it.
fn turned_skyline(outlines: &[Vec<P>], angle: f64, pad: f64, by_x: impl Fn(&[(P, P)]) -> bool) -> Option<Geometry> {
    let all: Vec<P> = outlines.iter().flatten().copied().collect();
    let (lo, hi) = geom::bounds(&all);
    let c = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
    let turn = |p: P, deg: f64| {
        let (s, co) = deg.to_radians().sin_cos();
        let (dx, dy) = (p[0] - c[0], p[1] - c[1]);
        [c[0] + dx * co - dy * s, c[1] + dx * s + dy * co]
    };
    let rects: Vec<(P, P)> = outlines.iter().map(|o| geom::bounds(&o.iter().map(|p| turn(*p, -angle)).collect::<Vec<P>>())).collect();
    let g = skyline(&rects, by_x(&rects), pad)?;
    if angle == 0.0 {
        return Some(g);
    }
    match g {
        Geometry::Polygon { points } => Some(Geometry::Polygon { points: points.into_iter().map(|p| { let q = turn(p, angle); [geom::r2(q[0]), geom::r2(q[1])] }).collect() }),
        other => Some(other),
    }
}

/// A polygon hugging a line's character boxes: a step for each character, so the line follows
/// characters of different widths. `None` with fewer than two characters, or when its box
/// already fits them nearly as well.
pub fn outline_chars(page: &PageFile, line: &Annotation, pad: f64) -> Option<Geometry> {
    let chars: Vec<&Annotation> = page.annotations.iter().filter(|c| c.level == Level::Char && c.parent.as_deref() == Some(line.id.as_str())).collect();
    if chars.len() < 2 {
        return None;
    }
    // a slanted line: its characters are stepped along the slant
    let angle = frame_angle(&line.geometry).or_else(|| {
        let a: Vec<f64> = chars.iter().filter_map(|k| frame_angle(&k.geometry)).collect();
        (a.len() == chars.len()).then(|| a.iter().sum::<f64>() / a.len() as f64)
    });
    let (lo, hi) = line.geometry.bounds();
    let vertical = line.transcription.as_ref().map(|t| matches!(t.writing_mode, WritingMode::VerticalRl | WritingMode::VerticalLr)).unwrap_or(hi[1] - lo[1] > hi[0] - lo[0]);
    let outlines: Vec<Vec<P>> = chars.iter().map(|k| k.geometry.outline()).collect();
    // characters follow each other down a vertical line: their steps are along y
    turned_skyline(&outlines, angle.unwrap_or(0.0), pad, |_| !vertical)
}

/// The outline of rectangles laid side by side: `by_x` when they follow each other along x
/// (each with its own top and bottom), else along y (each with its own left and right).
fn skyline(rects: &[(P, P)], by_x: bool, pad: f64) -> Option<Geometry> {
    let vertical = by_x;
    let lines = rects;
    // (start, end) across the lines' direction, (top, bottom) along it; in the frame where
    // lines run downwards (horizontal text: x and y swapped)
    let mut bands: Vec<[f64; 4]> = lines.iter().map(|(lo, hi)| if vertical { [lo[0], hi[0], lo[1], hi[1]] } else { [lo[1], hi[1], lo[0], hi[0]] }).collect();
    bands.sort_by(|a, b| a[0].total_cmp(&b[0]));
    // lines that overlap across share one band
    let mut merged: Vec<[f64; 4]> = Vec::new();
    for b in bands {
        match merged.last_mut() {
            Some(m) if b[0] < m[1] - 0.5 => *m = [m[0].min(b[0]), m[1].max(b[1]), m[2].min(b[2]), m[3].max(b[3])],
            _ => merged.push(b),
        }
    }
    let n = merged.len();
    // neighbours whose ends differ by a few pixels share them: no tiny notches (two columns
    // starting 2 px apart, characters a little narrower than the next)
    if n > 1 {
        let min_len = merged.iter().map(|m| m[3] - m[2]).fold(f64::MAX, f64::min);
        let tol = (min_len * 0.2).max(2.5);
        for _ in 0..2 {
            for k in 0..n - 1 {
                if (merged[k][2] - merged[k + 1][2]).abs() < tol {
                    let t = merged[k][2].min(merged[k + 1][2]);
                    merged[k][2] = t;
                    merged[k + 1][2] = t;
                }
                if (merged[k][3] - merged[k + 1][3]).abs() < tol {
                    let u = merged[k][3].max(merged[k + 1][3]);
                    merged[k][3] = u;
                    merged[k + 1][3] = u;
                }
            }
        }
    }
    // each band reaches halfway to its neighbours, so the outline has no gaps
    let edge = |k: usize| -> (f64, f64) {
        let a = if k == 0 { merged[0][0] - pad } else { (merged[k - 1][1] + merged[k][0]) / 2.0 };
        let b = if k + 1 == n { merged[n - 1][1] + pad } else { (merged[k][1] + merged[k + 1][0]) / 2.0 };
        (a, b)
    };
    let mut top: Vec<P> = Vec::new();
    let mut bottom: Vec<P> = Vec::new();
    for k in 0..n {
        let (a, b) = edge(k);
        let (t, u) = (merged[k][2] - pad, merged[k][3] + pad);
        top.push([a, t]);
        top.push([b, t]);
        bottom.push([a, u]);
        bottom.push([b, u]);
    }
    bottom.reverse();
    let mut pts: Vec<P> = top.into_iter().chain(bottom).map(|p| if vertical { p } else { [p[1], p[0]] }).collect();
    // drop points in the middle of a straight run
    let mut i = 0;
    while pts.len() > 4 && i < pts.len() {
        let (a, b, c) = (pts[(i + pts.len() - 1) % pts.len()], pts[i], pts[(i + 1) % pts.len()]);
        if ((a[0] - b[0]).abs() < 0.01 && (b[0] - c[0]).abs() < 0.01) || ((a[1] - b[1]).abs() < 0.01 && (b[1] - c[1]).abs() < 0.01) {
            pts.remove(i);
        } else {
            i += 1;
        }
    }
    let poly = Geometry::Polygon { points: pts.iter().map(|p| [geom::r2(p[0]), geom::r2(p[1])]).collect() };
    let (lo, hi) = poly.bounds();
    let box_area = (hi[0] - lo[0]) * (hi[1] - lo[1]);
    (poly.area() < box_area * 0.88).then_some(poly)
}

/// A shape turned by `deg` degrees (clockwise on the page) around its centre. Boxes keep being
/// boxes (their rotation changes); quadrilaterals and polygons turn their corners.
pub fn rotate_shape(g: &Geometry, deg: f64) -> Geometry {
    match g {
        Geometry::Box { x, y, w, h, rotation_deg } => {
            let mut r = (rotation_deg + deg) % 360.0;
            if r > 180.0 {
                r -= 360.0;
            } else if r <= -180.0 {
                r += 360.0;
            }
            Geometry::Box { x: *x, y: *y, w: *w, h: *h, rotation_deg: geom::r2(r) }
        }
        _ => {
            let pts = g.outline();
            if pts.is_empty() {
                return g.clone();
            }
            let c = [pts.iter().map(|p| p[0]).sum::<f64>() / pts.len() as f64, pts.iter().map(|p| p[1]).sum::<f64>() / pts.len() as f64];
            let (s, k) = deg.to_radians().sin_cos();
            let turn = |p: &P| {
                let d = [p[0] - c[0], p[1] - c[1]];
                [geom::r2(c[0] + d[0] * k - d[1] * s), geom::r2(c[1] + d[0] * s + d[1] * k)]
            };
            match g {
                Geometry::Quad { points } => Geometry::Quad { points: points.map(|p| turn(&p)) },
                Geometry::Polygon { points } => Geometry::Polygon { points: points.iter().map(turn).collect() },
                other => other.clone(),
            }
        }
    }
}

/// `base` with every shape of `cuts` taken out: the largest piece left, as a polygon (a box
/// when nothing overlaps it). Worked on a grid of at most about 500 cells a side, then the
/// outline is simplified so straight edges stay straight. `None` when nothing is left.
pub fn carve(base: &Geometry, cuts: &[Geometry]) -> Option<Geometry> {
    let (lo, hi) = base.bounds();
    let overlaps = |g: &Geometry| {
        let (a, b) = g.bounds();
        a[0] < hi[0] && b[0] > lo[0] && a[1] < hi[1] && b[1] > lo[1]
    };
    let cuts: Vec<&Geometry> = cuts.iter().filter(|g| overlaps(g)).collect();
    if cuts.is_empty() {
        return Some(base.clone());
    }
    let (w, h) = (hi[0] - lo[0], hi[1] - lo[1]);
    let step = (w.max(h) / 500.0).max(1.0);
    let (nx, ny) = ((w / step).ceil().max(1.0) as usize, (h / step).ceil().max(1.0) as usize);
    let centre = |x: usize, y: usize| [lo[0] + (x as f64 + 0.5) * step, lo[1] + (y as f64 + 0.5) * step];
    let mut inside = vec![false; nx * ny];
    for y in 0..ny {
        for x in 0..nx {
            let c = centre(x, y);
            inside[y * nx + x] = base.contains(c, 0.0) && !cuts.iter().any(|g| g.contains(c, 0.0));
        }
    }
    // the largest piece (4-connected)
    let mut label = vec![0usize; nx * ny];
    let (mut best, mut best_n, mut next) = (0usize, 0usize, 1usize);
    for s in 0..nx * ny {
        if !inside[s] || label[s] != 0 {
            continue;
        }
        let mut stack = vec![s];
        label[s] = next;
        let mut n = 0;
        while let Some(i) = stack.pop() {
            n += 1;
            let (x, y) = (i % nx, i / nx);
            let mut push = |j: usize| {
                if inside[j] && label[j] == 0 {
                    label[j] = next;
                    stack.push(j);
                }
            };
            if x > 0 { push(i - 1); }
            if x + 1 < nx { push(i + 1); }
            if y > 0 { push(i - nx); }
            if y + 1 < ny { push(i + nx); }
        }
        if n > best_n {
            best_n = n;
            best = next;
        }
        next += 1;
    }
    if best_n == 0 {
        return None;
    }
    let cell = |x: i64, y: i64| x >= 0 && y >= 0 && (x as usize) < nx && (y as usize) < ny && label[y as usize * nx + x as usize] == best;
    // the piece's border as directed edges between grid corners (clockwise, y down)
    let mut out: std::collections::HashMap<(i64, i64), Vec<(i64, i64)>> = std::collections::HashMap::new();
    for y in 0..ny as i64 {
        for x in 0..nx as i64 {
            if !cell(x, y) {
                continue;
            }
            if !cell(x, y - 1) { out.entry((x, y)).or_default().push((x + 1, y)); }
            if !cell(x + 1, y) { out.entry((x + 1, y)).or_default().push((x + 1, y + 1)); }
            if !cell(x, y + 1) { out.entry((x + 1, y + 1)).or_default().push((x, y + 1)); }
            if !cell(x - 1, y) { out.entry((x, y + 1)).or_default().push((x, y)); }
        }
    }
    // chain them into loops; the outer border is the one enclosing the most
    let mut loops: Vec<Vec<(i64, i64)>> = Vec::new();
    let mut starts: Vec<(i64, i64)> = out.keys().copied().collect();
    starts.sort();
    for s in starts {
        while out.get(&s).is_some_and(|v| !v.is_empty()) {
            let mut lp = vec![s];
            let mut cur = s;
            loop {
                let Some(nxt) = out.get_mut(&cur).and_then(|v| v.pop()) else { break };
                if nxt == s {
                    break;
                }
                lp.push(nxt);
                cur = nxt;
            }
            loops.push(lp);
        }
    }
    let area = |l: &Vec<(i64, i64)>| (0..l.len()).map(|i| { let (a, b) = (l[i], l[(i + 1) % l.len()]); (a.0 * b.1 - b.0 * a.1) as f64 }).sum::<f64>() / 2.0;
    let outer = loops.into_iter().max_by(|a, b| area(a).abs().total_cmp(&area(b).abs()))?;
    let pts: Vec<P> = outer.iter().map(|(x, y)| [lo[0] + *x as f64 * step, lo[1] + *y as f64 * step]).collect();
    let pts = simplify_closed(&pts, step * 1.5);
    let pts: Vec<P> = pts.iter().map(|p| [geom::r2(p[0]), geom::r2(p[1])]).collect();
    match pts.len() {
        // four corners: a quadrilateral, a box when it is a rectangle
        4 => Some(normalize_shape(Geometry::Quad { points: [pts[0], pts[1], pts[2], pts[3]] })),
        n if n >= 3 => Some(Geometry::Polygon { points: pts }),
        _ => None,
    }
}

/// A closed outline with its stair-steps smoothed away (Douglas–Peucker, `tol` pixels).
fn simplify_closed(pts: &[P], tol: f64) -> Vec<P> {
    if pts.len() < 4 {
        return pts.to_vec();
    }
    fn dp(pts: &[P], tol: f64, out: &mut Vec<P>) {
        let (a, b) = (pts[0], pts[pts.len() - 1]);
        let (mut far, mut at) = (0.0, 0);
        for (i, p) in pts.iter().enumerate().take(pts.len() - 1).skip(1) {
            let d = geom::dist_to_segment(*p, a, b);
            if d > far {
                far = d;
                at = i;
            }
        }
        if far > tol {
            dp(&pts[..=at], tol, out);
            dp(&pts[at..], tol, out);
        } else {
            out.push(a);
        }
    }
    // split at the point farthest from the first, simplify both halves
    let far = (1..pts.len()).max_by(|&i, &j| geom::dist(pts[0], pts[i]).total_cmp(&geom::dist(pts[0], pts[j]))).unwrap_or(pts.len() / 2);
    let mut out = Vec::new();
    let mut first: Vec<P> = pts[..=far].to_vec();
    dp(&first, tol, &mut out);
    first = pts[far..].to_vec();
    first.push(pts[0]);
    dp(&first, tol, &mut out);
    out
}

// ------------------------------------------------------------------ inheritance

/// The start of a check's source when its value came from a parent.
pub const INHERITED: &str = "inherited from its";

/// The field was confirmed on this label (by a person, or inherited from a confirmed parent):
/// only then does it flow down, so a project default on a region does not overwrite what was
/// found for each line.
fn confirmed_on(a: &Annotation, field: &str) -> bool {
    a.checks.get(field).is_some_and(|c| c.state == CheckState::Confirmed)
}

/// A person set or confirmed this field on the label itself (not inherited).
fn own_field(a: &Annotation, field: &str) -> bool {
    let checked = a.checks.get(field).is_some_and(|c| matches!(c.state, CheckState::Confirmed | CheckState::NotApplicable | CheckState::Unknown) && !c.source.starts_with(INHERITED) && !is_default_source(&c.source));
    let typed = matches!(a.provenance.fields.get(field), Some(FieldState::Manual | FieldState::Corrected));
    checked || typed
}

/// Lower levels take on their parents' language, script, writing direction (once confirmed on
/// the parent) and text type, unless a person set that field on them: a region marked English
/// makes its lines and their characters English until one of them is changed. An inherited value
/// carries the parent's confirmation. Returns the labels changed.
pub fn inherit(page: &mut PageFile, user: &str, now: &str) -> usize {
    inherit_with(page, (WritingMode::VerticalRl, Direction::Ttb), user, now)
}

/// A new, empty transcription for a label: the writing its shape shows (a tall line is
/// vertical, a wide one horizontal), else the given default (the project's).
pub fn fresh_transcription(a: &Annotation, default: (WritingMode, Direction)) -> Transcription {
    let (lo, hi) = a.geometry.bounds();
    let (w, h) = (hi[0] - lo[0], hi[1] - lo[1]);
    let vmode = if default.0 == WritingMode::VerticalLr { WritingMode::VerticalLr } else { WritingMode::VerticalRl };
    let (writing_mode, direction) = match a.level {
        Level::Line | Level::Word if h > w * 1.5 => (vmode, Direction::Ttb),
        Level::Line | Level::Word if w > h * 1.5 => (WritingMode::HorizontalTb, Direction::Ltr),
        _ => default,
    };
    Transcription { writing_mode, direction, ..Default::default() }
}

/// [`inherit`], with the project's writing for transcriptions it has to create.
pub fn inherit_with(page: &mut PageFile, default: (WritingMode, Direction), user: &str, now: &str) -> usize {
    let depth = |page: &PageFile, a: &Annotation| {
        let (mut d, mut cur) = (0, a.parent.clone());
        while let (Some(p), true) = (cur, d < 16) {
            d += 1;
            cur = page.get(&p).and_then(|x| x.parent.clone());
        }
        d
    };
    let mut order: Vec<(usize, String)> = page.annotations.iter().filter(|a| a.parent.is_some() && a.level.is_text()).map(|a| (depth(page, a), a.id.clone())).collect();
    order.sort();
    let mut changed = 0;
    for (_, id) in order {
        let Some(a) = page.get(&id).cloned() else { continue };
        // the nearest ancestor that has a value for the field (and the ancestor's check)
        let ancestor = |pick: &dyn Fn(&Annotation) -> bool| {
            let (mut cur, mut guard) = (a.parent.clone(), 0);
            while let (Some(p), true) = (cur, guard < 16) {
                guard += 1;
                let x = page.get(&p)?;
                if pick(x) {
                    return Some(x.clone());
                }
                cur = x.parent.clone();
            }
            None
        };
        let mut b = a.clone();
        let set = |b: &mut Annotation, field: &str, from: &Annotation| {
            let confirmed = from.checks.get(field).is_some_and(|c| c.state == CheckState::Confirmed);
            let state = if confirmed { CheckState::Confirmed } else { CheckState::Inferred };
            let source = format!("{INHERITED} {}", from.level.name().to_lowercase());
            if b.checks.get(field).is_none_or(|c| c.state != state || c.source != source) {
                set_check(b, field, state, user, now, &source, false);
            }
        };
        if a.level.is_text() {
            if !own_field(&a, "language") {
                if let Some(p) = ancestor(&|x| x.transcription.as_ref().is_some_and(|t| t.language.is_some()) && (confirmed_on(x, "language") || x.checks.get("language").is_some_and(|c| is_default_source(&c.source)))) {
                    let fresh = fresh_transcription(&b, default);
                    b.transcription.get_or_insert(fresh).language = p.transcription.as_ref().and_then(|t| t.language.clone());
                    set(&mut b, "language", &p);
                }
            }
            if !own_field(&a, "script") {
                if let Some(p) = ancestor(&|x| x.transcription.as_ref().is_some_and(|t| t.script.is_some()) && (confirmed_on(x, "script") || x.checks.get("script").is_some_and(|c| is_default_source(&c.source)))) {
                    let fresh = fresh_transcription(&b, default);
                    b.transcription.get_or_insert(fresh).script = p.transcription.as_ref().and_then(|t| t.script.clone());
                    set(&mut b, "script", &p);
                }
            }
            if !own_field(&a, "direction") {
                if let Some(p) = ancestor(&|x| x.transcription.is_some() && x.level.is_text() && confirmed_on(x, "direction")) {
                    let pt = p.transcription.as_ref().unwrap();
                    let fresh = fresh_transcription(&b, default);
                    let t = b.transcription.get_or_insert(fresh);
                    t.writing_mode = pt.writing_mode;
                    t.direction = pt.direction;
                    set(&mut b, "direction", &p);
                }
            }
        }
        if a.level != Level::Char && !own_field(&a, "classes") {
            if let Some(p) = ancestor(&|x| matches!(x.level, Level::Region | Level::Container | Level::Line | Level::Word) && !x.classes.is_empty()) {
                b.classes = p.classes.clone();
                set(&mut b, "classes", &p);
            }
        }
        if b != a {
            if let Some(x) = page.get_mut(&id) {
                *x = b;
                changed += 1;
            }
        }
    }
    changed
}

/// What a character's line says at its place: the line's non-space graphemes paired with its
/// characters in reading order, when they line up.
pub fn char_text_from_line(page: &PageFile, c: &Annotation) -> Option<String> {
    use unicode_segmentation::UnicodeSegmentation;
    let line = page.get(c.parent.as_deref()?)?;
    let mut kids: Vec<&Annotation> = page.annotations.iter().filter(|x| x.level == Level::Char && x.parent.as_deref() == Some(line.id.as_str())).collect();
    kids.sort_by_cached_key(|x| reading_key(page, x));
    let g: Vec<&str> = line.text().graphemes(true).filter(|g| !g.trim().is_empty()).collect();
    if g.len() != kids.len() {
        return None;
    }
    let k = kids.iter().position(|x| x.id == c.id)?;
    Some(g[k].to_string())
}

// ------------------------------------------------------------------ linked lines

/// Lines that belong together without a region around them (a title spread over the cover):
/// each points to the next with a `continues` relation, in reading order.
pub const CONTINUES: &str = "continues";

/// Link these labels into one text, in reading order (earlier links among them are replaced).
/// Returns how many links were made.
pub fn link_lines(page: &mut PageFile, ids: &[String]) -> usize {
    let mut v: Vec<&Annotation> = ids.iter().filter_map(|id| page.get(id)).collect();
    if v.len() < 2 {
        return 0;
    }
    v.sort_by_cached_key(|a| reading_key(page, a));
    let chain: Vec<String> = v.iter().map(|a| a.id.clone()).collect();
    unlink_lines(page, &chain);
    for w in chain.windows(2) {
        if let Some(a) = page.get_mut(&w[0]) {
            a.relations.push(Relation { kind: CONTINUES.into(), target: w[1].clone() });
        }
    }
    chain.len() - 1
}

/// Take these labels out of the texts they were linked into.
pub fn unlink_lines(page: &mut PageFile, ids: &[String]) -> usize {
    let mut n = 0;
    for a in page.annotations.iter_mut() {
        let before = a.relations.len();
        let mine = ids.contains(&a.id);
        a.relations.retain(|r| !(r.kind == CONTINUES && (mine || ids.contains(&r.target))));
        n += before - a.relations.len();
    }
    n
}

/// The whole linked text a label is part of, first to last (just itself when it is not linked).
pub fn linked_text(page: &PageFile, id: &str) -> Vec<String> {
    let next = |id: &str| page.get(id).and_then(|a| a.relations.iter().find(|r| r.kind == CONTINUES).map(|r| r.target.clone()));
    let prev = |id: &str| page.annotations.iter().find(|a| a.relations.iter().any(|r| r.kind == CONTINUES && r.target == id)).map(|a| a.id.clone());
    let mut first = id.to_string();
    let mut guard = 0;
    while let (Some(p), true) = (prev(&first), guard < 200) {
        first = p;
        guard += 1;
    }
    let mut out = vec![first.clone()];
    let mut cur = first;
    while let (Some(n), true) = (next(&cur), out.len() < 200) {
        if out.contains(&n) {
            break;
        }
        out.push(n.clone());
        cur = n;
    }
    out
}

/// The questions the advanced review settings can switch per level, with their names.
pub const LEVEL_FIELDS: [(&str, &str); 12] = [
    ("transcription", "Transcription"),
    ("recognizability", "Legibility"),
    ("classes", "Text type"),
    ("language", "Language"),
    ("script", "Script"),
    ("direction", "Writing direction"),
    ("reading_order", "Reading order"),
    ("occlusion", "Partly hidden"),
    ("mirrored", "Mirrored"),
    ("quality", "Picture quality"),
    ("perspective", "Perspective"),
    ("confidence", "Your confidence"),
];

/// Whether a question can be asked for a level at all (the review setup's grid).
pub fn field_possible(field: &str, l: Level) -> bool {
    match field {
        "classes" => matches!(l, Level::Container | Level::Region | Level::Line | Level::Word),
        "reading_order" => l != Level::Char && l != Level::Page,
        "occlusion" | "mirrored" | "quality" | "perspective" => l.is_text() || l == Level::Container,
        "confidence" => l != Level::Page,
        _ => l.is_text(),
    }
}

/// Which labels an item step visits.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum StepWhich {
    #[default]
    All,
    /// Not approved by a person yet.
    NotApproved,
    /// Only what a model proposed and nobody touched yet.
    AiOnly,
}

impl StepWhich {
    pub const ALL: [StepWhich; 3] = [StepWhich::All, StepWhich::NotApproved, StepWhich::AiOnly];
    pub fn name(self) -> &'static str {
        match self {
            StepWhich::All => "every label",
            StepWhich::NotApproved => "labels not approved yet",
            StepWhich::AiOnly => "AI proposals only",
        }
    }
    pub fn keeps(self, a: &Annotation) -> bool {
        match self {
            StepWhich::All => true,
            StepWhich::NotApproved => a.review.state < ReviewState::HumanReviewed || a.review.needs_rereview,
            StepWhich::AiOnly => a.review.state == ReviewState::AiProposed,
        }
    }
}

/// The levels a question is asked for when the project has not chosen (what the passes do).
pub fn usual_levels(field: &str) -> BTreeSet<Level> {
    let v: &[Level] = match field {
        "recognizability" => &[Level::Region, Level::Line],
        "classes" => &[Level::Container, Level::Region, Level::Line, Level::Word],
        "confidence" => &[Level::Line],
        "reading_order" => &[Level::Panel, Level::Container, Level::Region, Level::Line, Level::Word],
        "occlusion" | "mirrored" | "quality" | "perspective" => &[Level::Container, Level::Region, Level::Line, Level::Word, Level::Char],
        _ => &[Level::Region, Level::Line, Level::Word, Level::Char],
    };
    v.iter().copied().collect()
}

// ------------------------------------------------------------------ parents by containment

/// The parent was chosen by a person (link tool, the Structure list, grouping): kept as is.
pub fn parent_by_hand(a: &Annotation) -> bool {
    matches!(a.provenance.fields.get("parent"), Some(FieldState::Manual))
}

/// A free line confirmed to stand alone (no text region on purpose).
pub fn stands_alone(a: &Annotation) -> bool {
    a.checks.get("parent").is_some_and(|c| c.state == CheckState::Confirmed)
}

/// The tightest label that can hold `a` and contains its centre: the smallest one of the finest
/// level. `Err(())` when two labels of that level hold it equally (overlapping boxes): then a
/// person has to choose.
pub fn best_parent(page: &PageFile, a: &Annotation) -> Result<Option<String>, ()> {
    let (lo, hi) = a.geometry.bounds();
    let c = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
    let mut cands: Vec<&Annotation> = page.annotations.iter().filter(|x| x.id != a.id && parent_allowed(a.level, x.level) && x.geometry.contains(c, 0.0)).collect();
    if cands.is_empty() {
        return Ok(None);
    }
    // the finest level first, then the smallest
    cands.sort_by(|x, y| y.level.rank().cmp(&x.level.rank()).then(x.geometry.area().total_cmp(&y.geometry.area())));
    let best = cands[0];
    // another of the same level that does not lie inside the best one: ambiguous
    let rival = cands.iter().skip(1).filter(|x| x.level == best.level).any(|x| {
        let (xl, xh) = x.geometry.bounds();
        !best.geometry.contains([(xl[0] + xh[0]) / 2.0, (xl[1] + xh[1]) / 2.0], 0.0) || !x.geometry.contains([(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0], 0.0)
    });
    if rival {
        return Err(());
    }
    Ok(Some(best.id.clone()))
}

/// Parents follow containment: a label whose parent is missing (never set, or deleted), or that
/// no longer lies inside its parent, goes into the tightest label holding it, unless a person
/// chose its parent or confirmed it stands alone; overlapping candidates are left to a person.
/// Returns the labels moved.
/// The picture a model reads for a label: its flattening when it has one, else its own four
/// corners (a quadrilateral keeps its perspective, a turned box its angle, a polygon the
/// smallest turned box around it), with the flat size and whether it has to be flattened (an
/// upright box is simply cut out).
pub fn reading_quad(a: &Annotation) -> ([P; 4], [u32; 2], bool) {
    if let Some(r) = &a.rectification {
        return (r.source, r.target_size, true);
    }
    let (q, flatten) = match &a.geometry {
        Geometry::Box { rotation_deg, .. } => (a.geometry.corners().unwrap(), rotation_deg.abs() >= 0.01),
        Geometry::Quad { points } => (if geom::quad_order_ok(points) { *points } else { geom::order_quad(*points) }, !is_upright_quad(points)),
        Geometry::Polygon { points } => {
            let (c, s, ang) = geom::min_area_rect(points);
            let q = geom::order_quad(geom::rect_corners(c, s, ang));
            (q, !is_upright_quad(&q))
        }
    };
    let (w, h) = geom::proposed_size(&q);
    (q, [w, h], flatten)
}

/// The four corners make an upright rectangle (within half a pixel).
pub fn is_upright_quad(q: &[P; 4]) -> bool {
    let xs = |i: usize, j: usize| (q[i][0] - q[j][0]).abs() < 0.5;
    let ys = |i: usize, j: usize| (q[i][1] - q[j][1]).abs() < 0.5;
    (xs(0, 3) && xs(1, 2) && ys(0, 1) && ys(2, 3)) || (xs(0, 1) && xs(2, 3) && ys(0, 3) && ys(1, 2))
}

/// Lines made from the character boxes of a text region, once the characters are reviewed:
/// the region's lines that no person approved (those the model made from its own grouping) are
/// taken away and their characters, with the region's characters that sit in no line, are split
/// into columns (vertical writing, right to left unless the region says otherwise) or rows
/// (horizontal), each becoming a line around its characters with their text in order. A line a
/// person approved keeps its characters. An old line's reading, when it differs, stays on the
/// new line that took most of its characters as an alternative. Regions: the given ones, else
/// every region. Returns the lines made.
pub fn lines_from_chars(page: &mut PageFile, regions: Option<&[String]>, cfg: &ProjectConfig, user: &str, now: &str) -> usize {
    let ids: Vec<String> = match regions {
        Some(r) => r.to_vec(),
        None => page.annotations.iter().filter(|a| a.level == Level::Region).map(|a| a.id.clone()).collect(),
    };
    let mut made = 0;
    for rid in ids {
        let Some(region) = page.get(&rid).cloned() else { continue };
        // the region's lines to make again: not approved by a person, and made of characters
        let old: Vec<Annotation> = page
            .annotations
            .iter()
            .filter(|l| matches!(l.level, Level::Line | Level::Word) && l.parent.as_deref() == Some(rid.as_str()))
            .filter(|l| l.review.state < ReviewState::HumanReviewed && page.annotations.iter().any(|c| c.level == Level::Char && c.parent.as_deref() == Some(l.id.as_str())))
            .cloned()
            .collect();
        let old_ids: BTreeSet<&str> = old.iter().map(|l| l.id.as_str()).collect();
        let chars: Vec<(String, R)> = page.annotations.iter().filter(|c| c.level == Level::Char && c.parent.as_deref().is_some_and(|p| p == rid || old_ids.contains(p))).map(|c| (c.id.clone(), c.geometry.bounds())).collect();
        if chars.is_empty() {
            continue;
        }
        let was: BTreeMap<String, String> = page.annotations.iter().filter(|c| c.level == Level::Char).filter_map(|c| c.parent.clone().filter(|p| old_ids.contains(p.as_str())).map(|p| (c.id.clone(), p))).collect();
        // the writing: the region's own, else the old lines', else the project's
        // the writing: the region's confirmed one, else the old lines', else the project's;
        // then what the characters' layout shows (columns or rows)
        let (wm0, dir0) = region.transcription.as_ref().filter(|_| region.checks.get("direction").is_some_and(|c| c.state == CheckState::Confirmed)).or(old.first().and_then(|l| l.transcription.as_ref())).map(|t| (t.writing_mode, t.direction)).unwrap_or((cfg.default_writing_mode, cfg.default_direction));
        let wm = loose_flow(&chars, wm0);
        let dir = if wm == WritingMode::HorizontalTb { if dir0 == Direction::Rtl { Direction::Rtl } else { Direction::Ltr } } else { Direction::Ttb };
        let vertical = matches!(wm, WritingMode::VerticalRl | WritingMode::VerticalLr);
        let mut groups = bands(&chars, if vertical { 0 } else { 1 });
        if wm == WritingMode::VerticalRl {
            groups.reverse();
        }
        for g in groups.iter_mut() {
            // the order the model read them in when one run found them all, else the line's own
            // order from the layout (the same rules as characters outside any line)
            let members: Vec<&Annotation> = g.iter().filter_map(|(id, _)| page.get(id)).collect();
            let order = with_model_order(&members, order_lines(g, if vertical { wm } else { WritingMode::HorizontalTb }, dir));
            g.sort_by_key(|x| order.iter().position(|o| *o == x.0));
        }
        let old_ids: Vec<String> = old.iter().map(|l| l.id.clone()).collect();
        page.annotations.retain(|a| !old_ids.contains(&a.id));
        for g in groups {
            let members: Vec<Annotation> = g.iter().filter_map(|(id, _)| page.get(id).cloned()).collect();
            let pts: Vec<P> = members.iter().flat_map(|m| m.geometry.outline()).collect();
            let geometry = tilted_group_box(&members, 1.0).unwrap_or_else(|| {
                let (lo, hi) = geom::bounds(&pts);
                Geometry::Box { x: geom::r2(lo[0] - 1.0), y: geom::r2(lo[1] - 1.0), w: geom::r2(hi[0] - lo[0] + 2.0), h: geom::r2(hi[1] - lo[1] + 2.0), rotation_deg: 0.0 }
            });
            let text: String = members.iter().map(|m| m.text().to_string()).collect();
            let id = crate::util::new_id("a");
            let mut line = Annotation::new(id.clone(), Level::Line, &page.page_id, geometry, user, now);
            line.parent = Some(rid.clone());
            line.provenance.fields.insert("parent".into(), FieldState::Manual);
            line.classes = region.classes.clone();
            let mut t = Transcription { text: text.clone(), writing_mode: wm, direction: dir, ..Default::default() };
            // the old line most of these characters came from: its language and, when it read
            // otherwise, its reading as an alternative
            let mut count: BTreeMap<&str, usize> = BTreeMap::new();
            for (cid, _) in &g {
                if let Some(p) = was.get(cid) {
                    *count.entry(p.as_str()).or_default() += 1;
                }
            }
            if let Some(o) = count.iter().max_by_key(|x| *x.1).and_then(|(p, _)| old.iter().find(|l| l.id == *p)) {
                if let Some(ot) = &o.transcription {
                    t.language = ot.language.clone();
                    t.script = ot.script.clone();
                    if !ot.text.trim().is_empty() && ot.text != text {
                        t.alternatives.push(Alternative { text: ot.text.clone(), by: o.provenance.ai.as_ref().map(|a| a.model.clone()).unwrap_or_else(|| o.created.by.clone()), at: o.created.at.clone(), note: "the line before it was made from its characters".into() });
                    }
                }
                line.recognizability = o.recognizability;
            }
            line.transcription = Some(t);
            // made from the characters: its text and shape follow them, to be checked
            line.provenance.fields.insert("geometry".into(), FieldState::Inferred);
            line.provenance.fields.insert("transcription".into(), FieldState::Inferred);
            page.annotations.push(line);
            for (k, (cid, _)) in g.iter().enumerate() {
                if let Some(c) = page.get_mut(cid) {
                    c.parent = Some(id.clone());
                    c.provenance.fields.insert("parent".into(), FieldState::Manual);
                    c.reading_order = Some(k as u32 + 1);
                }
            }
            made += 1;
        }
    }
    made
}

/// Take lines away and keep their characters: each line's characters go into the line's parent
/// (a text region). For reading regions into characters only, lines coming later from them.
pub fn dissolve_lines(page: &mut PageFile, lines: &[String]) -> usize {
    let mut n = 0;
    for id in lines {
        let Some(l) = page.get(id).cloned() else { continue };
        if !matches!(l.level, Level::Line | Level::Word) {
            continue;
        }
        for c in page.annotations.iter_mut().filter(|c| c.parent.as_deref() == Some(id.as_str())) {
            c.parent = l.parent.clone();
            c.reading_order = None;
        }
        page.annotations.retain(|a| a.id != *id);
        n += 1;
    }
    n
}

/// After every change: labels go into the box that holds them, reading sequences stay whole
/// (see [`fill_orders`]), and what parents say flows down.
pub fn tidy(page: &mut PageFile, cfg: &ProjectConfig, page_dir: Direction, page_lang: &str, user: &str, now: &str) {
    fix_parents(page);
    fill_orders(page, cfg, page_dir, cfg.reading.auto_suggest);
    apply_defaults(page, cfg, page_lang, user, now);
    inherit_with(page, (cfg.default_writing_mode, cfg.default_direction), user, now);
}

/// The script a language is usually written in.
pub fn script_for_language(lang: &str) -> &'static str {
    match lang {
        "ja" => "Jpan",
        "ko" => "Kore",
        "zh" | "zh-Hans" => "Hans",
        "zh-Hant" => "Hant",
        "ar" | "fa" => "Arab",
        "he" => "Hebr",
        "th" => "Thai",
        "ru" | "uk" => "Cyrl",
        _ => "Latn",
    }
}

/// Defaults flow down without being asked: project → page → panel → balloon → region → line →
/// character. A text label at the top of its chain (no text label above it carries a value)
/// takes the page's language (else the project's) and the project's script, already confirmed,
/// unless a person set it or it was read as something else; the labels inside it then inherit
/// it. A script the text clearly contradicts is still reported. Returns the labels changed.
pub fn apply_defaults(page: &mut PageFile, cfg: &ProjectConfig, page_lang: &str, user: &str, now: &str) -> usize {
    let lang = if page_lang.trim().is_empty() { cfg.default_language.trim().to_string() } else { page_lang.trim().to_string() };
    let script = if !page_lang.trim().is_empty() && cfg.default_language.trim() != page_lang.trim() { script_for_language(page_lang.trim()).to_string() } else { cfg.default_script.trim().to_string() };
    let source = if page_lang.trim().is_empty() { DEFAULT_PROJECT } else { DEFAULT_PAGE };
    // the default is an answer, or a suggestion to confirm (Review setup)
    let state = if cfg.quick.defaults_answer { CheckState::Confirmed } else { CheckState::Inferred };
    let tops: Vec<String> = page
        .annotations
        .iter()
        .filter(|a| a.level.is_text())
        .filter(|a| {
            // no text label above it (its values come from there)
            let (mut cur, mut guard) = (a.parent.clone(), 0);
            while let (Some(p), true) = (cur, guard < 16) {
                guard += 1;
                match page.get(&p) {
                    Some(x) if x.level.is_text() => return false,
                    Some(x) => cur = x.parent.clone(),
                    None => break,
                }
            }
            true
        })
        .map(|a| a.id.clone())
        .collect();
    let mut changed = 0;
    // an empty text region whose writing nobody set takes the project's (an earlier version
    // gave such regions horizontal writing when it filled in the language)
    for a in page.annotations.iter_mut().filter(|a| a.level == Level::Region) {
        if own_field(a, "direction") || confirmed_on(a, "direction") || matches!(a.provenance.fields.get("transcription"), Some(FieldState::Manual | FieldState::Corrected)) {
            continue;
        }
        if let Some(t) = a.transcription.as_mut().filter(|t| t.text.trim().is_empty() && (t.writing_mode, t.direction) != (cfg.default_writing_mode, cfg.default_direction)) {
            t.writing_mode = cfg.default_writing_mode;
            t.direction = cfg.default_direction;
            changed += 1;
        }
    }
    for id in tops {
        let Some(a) = page.get_mut(&id) else { continue };
        let before = a.clone();
        for (field, value) in [("language", &lang), ("script", &script)] {
            if value.is_empty() {
                continue;
            }
            let from_default = a.checks.get(field).is_some_and(|c| is_default_source(&c.source));
            // a person's answer (or a value read as something else) stays
            if !from_default && (own_field(a, field) || confirmed_on(a, field)) {
                continue;
            }
            let fresh = fresh_transcription(a, (cfg.default_writing_mode, cfg.default_direction));
            let t = a.transcription.get_or_insert(fresh);
            let cur = if field == "language" { &mut t.language } else { &mut t.script };
            match cur {
                Some(v) if v != value && !from_default => continue,
                _ => *cur = Some(value.clone()),
            }
            if a.checks.get(field).is_none_or(|c| c.state != state || c.source != source) {
                set_check(a, field, state, user, now, source, false);
            }
        }
        if *a != before {
            changed += 1;
        }
    }
    changed
}

pub const DEFAULT_PROJECT: &str = "project default";
pub const DEFAULT_PAGE: &str = "page default";

/// The check came from the project's or the page's default.
pub fn is_default_source(s: &str) -> bool {
    s == DEFAULT_PROJECT || s == DEFAULT_PAGE
}

pub fn fix_parents(page: &mut PageFile) -> usize {
    let ids: Vec<String> = page.annotations.iter().filter(|a| a.level != Level::Page).map(|a| a.id.clone()).collect();
    let mut moved = 0;
    for id in ids {
        let Some(a) = page.get(&id).cloned() else { continue };
        let dangling = a.parent.as_deref().is_some_and(|p| page.get(p).is_none());
        if parent_by_hand(&a) && !dangling {
            continue;
        }
        let outside = a.parent.as_deref().and_then(|p| page.get(p)).is_some_and(|p| {
            let (lo, hi) = a.geometry.bounds();
            !p.geometry.contains([(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0], 1.0)
        });
        if a.parent.is_some() && !dangling && !outside {
            continue;
        }
        if a.parent.is_none() && stands_alone(&a) {
            continue;
        }
        let new = match best_parent(page, &a) {
            Ok(p) => p,
            Err(()) => {
                if dangling {
                    None
                } else {
                    continue;
                }
            }
        };
        if new != a.parent {
            if let Some(x) = page.get_mut(&id) {
                x.parent = new;
                // its number belonged to the old parent's sequence
                x.reading_order = None;
                if let Some(r) = &mut x.reading {
                    r.source = None;
                }
                moved += 1;
            }
        }
    }
    moved
}

/// Back to "to be reviewed": approvals, gold and the answers a person gave are dropped (comments
/// are kept); a model's untouched proposal becomes a proposal again, anything else a draft.
pub fn reset_review(a: &mut Annotation) {
    let notes = std::mem::take(&mut a.review.notes);
    let proposal = a.provenance.origin == Origin::Ai && a.provenance.fields.values().all(|f| matches!(f, FieldState::Proposed | FieldState::Inferred));
    a.review = Review { state: if proposal { ReviewState::AiProposed } else { ReviewState::Draft }, notes, ..Default::default() };
    a.checks.clear();
}
