//! Finding ruby (furigana) boxes in a text region whose lines are all drawn.
//!
//! What is inked inside the region but outside every line box is either ruby or noise. So:
//! 1. take the ink of the region (Otsu's threshold on brightness; the minority side is ink),
//! 2. remove what the line boxes cover (with a small margin),
//! 3. keep the connected pieces that are small next to the lines' characters (ruby is about half
//!    their size) and that sit right beside one line — to its side for vertical text, above or
//!    below for horizontal text — overlapping it along the reading direction,
//! 4. group the pieces beside each line into runs (a gap of about one ruby character splits them),
//!    one box per run.
//!
//! The boxes are proposals: furigana lines linked to the line they read (`furigana_of`).

use std::collections::BTreeMap;

use crate::assist::{self, is_vertical};
use crate::geom::{self, P};
use crate::schema::*;

pub const RUBY_ALGO: &str = "labeldesk.ruby_from_gaps";

/// One ruby box found beside a line.
#[derive(Clone, Debug, PartialEq)]
pub struct RubyBox {
    pub base: String,
    pub bounds: (P, P),
    /// Number of ink pieces in it (roughly its characters).
    pub pieces: usize,
}

fn vertical(a: &Annotation) -> bool {
    match &a.transcription {
        Some(t) if !t.text.trim().is_empty() || t.writing_mode != WritingMode::HorizontalTb => is_vertical(t),
        _ => {
            let (lo, hi) = a.geometry.bounds();
            hi[1] - lo[1] > hi[0] - lo[0]
        }
    }
}

/// The ruby boxes of a region, from the page picture. Empty when the region has no lines.
pub fn find(page: &PageFile, region: &str, img: &image::RgbaImage) -> Vec<RubyBox> {
    let Some(r) = page.get(region) else { return Vec::new() };
    let lines: Vec<&Annotation> = page
        .annotations
        .iter()
        .filter(|a| a.parent.as_deref() == Some(region) && matches!(a.level, Level::Line | Level::Word) && !assist::is_furigana(a))
        .collect();
    if lines.is_empty() {
        return Vec::new();
    }
    let vert = vertical(lines[0]);
    // base character size: the lines' thickness across the reading direction
    let mut sizes: Vec<f64> = lines
        .iter()
        .map(|l| {
            let (lo, hi) = l.geometry.bounds();
            if vert { hi[0] - lo[0] } else { hi[1] - lo[1] }
        })
        .collect();
    sizes.sort_by(|a, b| a.total_cmp(b));
    let size = sizes[sizes.len() / 2].max(4.0);
    let margin = (size * 0.04).max(1.0);

    // 1–2. ink of the region outside the lines
    let (lo, hi) = r.geometry.bounds();
    let (w, h) = img.dimensions();
    let (x0, y0) = (lo[0].floor().max(0.0) as u32, lo[1].floor().max(0.0) as u32);
    let (x1, y1) = ((hi[0].ceil().max(0.0) as u32).min(w), (hi[1].ceil().max(0.0) as u32).min(h));
    if x1 <= x0 || y1 <= y0 {
        return Vec::new();
    }
    let (bw, bh) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let mut lum = vec![0u8; bw * bh];
    let mut inside = vec![false; bw * bh];
    let mut hist = [0u64; 256];
    for y in 0..bh {
        for x in 0..bw {
            let c = [(x0 as usize + x) as f64 + 0.5, (y0 as usize + y) as f64 + 0.5];
            if !r.geometry.contains(c, 0.5) {
                continue;
            }
            let p = img.get_pixel(x0 + x as u32, y0 + y as u32);
            let l = ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8;
            lum[y * bw + x] = l;
            inside[y * bw + x] = true;
            hist[l as usize] += 1;
        }
    }
    let t = crate::masks::otsu(&hist);
    let total: u64 = hist.iter().sum();
    let dark: u64 = hist[..=t as usize].iter().sum();
    let ink_dark = dark * 2 <= total;
    let mut ink = vec![false; bw * bh];
    for i in 0..bw * bh {
        if inside[i] && ((lum[i] <= t) == ink_dark) {
            let (x, y) = ((x0 as usize + i % bw) as f64 + 0.5, (y0 as usize + i / bw) as f64 + 0.5);
            ink[i] = !lines.iter().any(|l| l.geometry.contains([x, y], margin));
        }
    }

    // 3. connected pieces (8-neighbours)
    let mut seen = vec![false; bw * bh];
    let mut pieces: Vec<(P, P, usize)> = Vec::new();
    for start in 0..bw * bh {
        if !ink[start] || seen[start] {
            continue;
        }
        let (mut a, mut b, mut n) = ([f64::MAX; 2], [f64::MIN; 2], 0usize);
        let mut stack = vec![start];
        seen[start] = true;
        while let Some(i) = stack.pop() {
            let (x, y) = ((i % bw) as i64, (i / bw) as i64);
            n += 1;
            a = [a[0].min(x as f64), a[1].min(y as f64)];
            b = [b[0].max(x as f64 + 1.0), b[1].max(y as f64 + 1.0)];
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= bw as i64 || ny >= bh as i64 {
                        continue;
                    }
                    let j = ny as usize * bw + nx as usize;
                    if ink[j] && !seen[j] {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        let off = [x0 as f64, y0 as f64];
        pieces.push(([a[0] + off[0], a[1] + off[1]], [b[0] + off[0], b[1] + off[1]], n));
    }
    let min_px = ((size * 0.05).powi(2)).max(2.0) as usize;
    pieces.retain(|(a, b, n)| {
        let (pw, ph) = (b[0] - a[0], b[1] - a[1]);
        *n >= min_px && pw.max(ph) <= size * 0.75
    });

    // assign each piece to the line it sits beside: (line index, side) → pieces. Ruby normally
    // sits right of a vertical column and above a horizontal line, so a piece between two lines
    // goes to the line it would be the usual ruby of unless it is clearly closer to the other.
    let preferred: i8 = if vert { 1 } else { -1 };
    let mut beside: BTreeMap<(usize, i8), Vec<(P, P)>> = BTreeMap::new();
    for (a, b, _) in &pieces {
        let mut best: Option<(f64, usize, i8)> = None;
        for (k, l) in lines.iter().enumerate() {
            let (ll, lh) = l.geometry.bounds();
            // along the reading direction the piece must overlap the line
            let (pa, pb, la, lb) = if vert { (a[1], b[1], ll[1], lh[1]) } else { (a[0], b[0], ll[0], lh[0]) };
            if pb < la - size * 0.2 || pa > lb + size * 0.2 {
                continue;
            }
            // across it, the gap to the line's side
            let (side, gap) = if vert {
                if a[0] >= lh[0] - margin { (1, a[0] - lh[0]) } else if b[0] <= ll[0] + margin { (-1, ll[0] - b[0]) } else { continue }
            } else if b[1] <= ll[1] + margin {
                (-1, ll[1] - b[1])
            } else if a[1] >= lh[1] - margin {
                (1, a[1] - lh[1])
            } else {
                continue;
            };
            let gap = gap.max(0.0);
            if gap > size * 0.6 {
                continue;
            }
            let score = if side == preferred { gap } else { gap * 1.5 + 1.0 };
            if best.is_none_or(|x| score < x.0) {
                best = Some((score, k, side));
            }
        }
        if let Some((_, k, side)) = best {
            beside.entry((k, side)).or_default().push((*a, *b));
        }
    }

    // 4. runs along each line: one column of ruby beside a vertical line, one row beside a
    // horizontal one; a gap of about a ruby character starts a new run
    struct Run {
        line: usize,
        side: i8,
        lo: P,
        hi: P,
        pieces: usize,
    }
    let along = |lo: P, hi: P| if vert { (lo[1], hi[1]) } else { (lo[0], hi[0]) };
    let across = |lo: P, hi: P| if vert { (lo[0], hi[0]) } else { (lo[1], hi[1]) };
    let mut runs: Vec<Run> = Vec::new();
    for ((k, side), mut ps) in beside {
        ps.sort_by(|x, y| along(x.0, x.1).0.total_cmp(&along(y.0, y.1).0));
        let split = size * 0.6;
        let mut cur: Option<Run> = None;
        for (a, b) in ps {
            if let Some(r) = &mut cur {
                if along(a, b).0 - along(r.lo, r.hi).1 <= split {
                    r.lo = [r.lo[0].min(a[0]), r.lo[1].min(a[1])];
                    r.hi = [r.hi[0].max(b[0]), r.hi[1].max(b[1])];
                    r.pieces += 1;
                    continue;
                }
                runs.push(cur.take().unwrap());
            }
            cur = Some(Run { line: k, side, lo: a, hi: b, pieces: 1 });
        }
        runs.extend(cur);
    }

    // 5. two runs in the same row (side by side across the reading direction, overlapping along
    // it) are one ruby whose strokes were split between two lines: merge them, keeping the line
    // it is the usual ruby of
    loop {
        let mut merged = false;
        'outer: for i in 0..runs.len() {
            for j in i + 1..runs.len() {
                let (ai, aj) = (along(runs[i].lo, runs[i].hi), along(runs[j].lo, runs[j].hi));
                let overlap = ai.1.min(aj.1) - ai.0.max(aj.0);
                let shorter = (ai.1 - ai.0).min(aj.1 - aj.0).max(1.0);
                let (ci, cj) = (across(runs[i].lo, runs[i].hi), across(runs[j].lo, runs[j].hi));
                let gap = (ci.0.max(cj.0) - ci.1.min(cj.1)).max(0.0);
                if overlap >= shorter * 0.5 && gap <= size * 0.5 {
                    let keep = if runs[j].side == preferred && runs[i].side != preferred { j } else { i };
                    let (lo, hi) = ([runs[i].lo[0].min(runs[j].lo[0]), runs[i].lo[1].min(runs[j].lo[1])], [runs[i].hi[0].max(runs[j].hi[0]), runs[i].hi[1].max(runs[j].hi[1])]);
                    let (line, side) = (runs[keep].line, runs[keep].side);
                    let pieces = runs[i].pieces + runs[j].pieces;
                    runs[i] = Run { line, side, lo, hi, pieces };
                    runs.remove(j);
                    merged = true;
                    break 'outer;
                }
            }
        }
        if !merged {
            break;
        }
    }

    let mut out = Vec::new();
    for r in runs {
        let (w, h) = (r.hi[0] - r.lo[0], r.hi[1] - r.lo[1]);
        // ruby runs the same way as its line: beside a vertical line it is a column, never a
        // wide row (and the other way round); a lone dot is more likely noise than ruby
        let (len, thick) = if vert { (h, w) } else { (w, h) };
        if r.pieces >= 2 && len < thick * 0.6 {
            continue;
        }
        if r.pieces < 2 && len.max(thick) < size * 0.3 {
            continue;
        }
        let (a, b) = ([r.lo[0] - 1.0, r.lo[1] - 1.0], [r.hi[0] + 1.0, r.hi[1] + 1.0]);
        out.push(RubyBox { base: lines[r.line].id.clone(), bounds: ([geom::r2(a[0]), geom::r2(a[1])], [geom::r2(b[0]), geom::r2(b[1])]), pieces: r.pieces });
    }
    out.sort_by(|x, y| along(x.bounds.0, x.bounds.1).0.total_cmp(&along(y.bounds.0, y.bounds.1).0));
    out
}

/// Add the boxes as furigana proposals inside the region. Returns how many were added; regions
/// that already have furigana are left alone (returns 0).
pub fn add(page: &mut PageFile, region: &str, boxes: &[RubyBox], user: &str, now: &str) -> usize {
    if page.annotations.iter().any(|a| a.parent.as_deref() == Some(region) && assist::is_furigana(a)) {
        return 0;
    }
    let mut n = 0;
    for b in boxes {
        let Some(base) = page.get(&b.base).cloned() else { continue };
        let (lo, hi) = b.bounds;
        let id = crate::util::new_id("a");
        let mut a = Annotation::new(id.clone(), Level::Line, &page.page_id, Geometry::Box { x: lo[0], y: lo[1], w: geom::r2(hi[0] - lo[0]), h: geom::r2(hi[1] - lo[1]), rotation_deg: 0.0 }, user, now);
        a.parent = Some(region.to_string());
        a.classes = base.classes.clone();
        // ruby is written the way its line is (a column beside a vertical line)
        let (writing_mode, direction) = match &base.transcription {
            Some(t) if is_vertical(t) || vertical(&base) => (if t.writing_mode == WritingMode::VerticalLr { WritingMode::VerticalLr } else { WritingMode::VerticalRl }, Direction::Ttb),
            Some(t) => (t.writing_mode, t.direction),
            None if vertical(&base) => (WritingMode::VerticalRl, Direction::Ttb),
            None => (WritingMode::HorizontalTb, Direction::Ltr),
        };
        let t = base.transcription.clone().unwrap_or_default();
        a.transcription = Some(Transcription { text: String::new(), language: t.language.clone(), script: t.script.clone(), writing_mode, direction, ..Default::default() });
        a.provenance = Provenance {
            origin: Origin::Heuristic,
            ai: None,
            fields: [("geometry".to_string(), FieldState::HeuristicProposal)].into_iter().collect(),
            heuristic: Some(HeuristicOrigin {
                algorithm: RUBY_ALGO.into(),
                version: "1".into(),
                source: base.id.clone(),
                source_text: base.text().to_string(),
                source_transcription_revision: base.revision,
                parent_geometry_revision: base.revision,
                span: [0, 0],
                frame: "axis".into(),
                cell: None,
                pinned: false,
            }),
        };
        a.review.state = ReviewState::AiProposed;
        page.annotations.push(a);
        assist::link_furigana(page, &id, &b.base);
        n += 1;
    }
    n
}

/// Text regions of a page whose lines are drawn and that have no furigana yet.
pub fn candidate_regions(page: &PageFile) -> Vec<String> {
    page.annotations
        .iter()
        .filter(|r| r.level == Level::Region)
        .filter(|r| {
            let kids: Vec<&Annotation> = page.annotations.iter().filter(|a| a.parent.as_deref() == Some(r.id.as_str())).collect();
            kids.iter().any(|a| a.level == Level::Line) && !kids.iter().any(|a| assist::is_furigana(a))
        })
        .map(|r| r.id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(img: &mut image::RgbaImage, x0: u32, y0: u32, x1: u32, y1: u32) {
        for y in y0..y1 {
            for x in x0..x1 {
                img.put_pixel(x, y, image::Rgba([20, 20, 20, 255]));
            }
        }
    }

    #[test]
    fn ruby_beside_vertical_lines_is_found_and_linked() {
        // a region with two vertical lines (40 px wide glyphs), ruby to the right of the first
        let mut img = image::RgbaImage::from_pixel(300, 400, image::Rgba([250, 250, 250, 255]));
        let mut page = PageFile::new("p", ImageRef { path: "x.png".into(), sha256: "0".repeat(64), width: 400, height: 400 });
        let mut region = Annotation::new("r".into(), Level::Region, "p", Geometry::Box { x: 50.0, y: 40.0, w: 160.0, h: 300.0, rotation_deg: 0.0 }, "t", "t");
        region.classes.insert("dialogue".into());
        page.annotations.push(region);
        for (id, x) in [("l1", 140.0), ("l2", 80.0)] {
            let mut l = Annotation::new(id.into(), Level::Line, "p", Geometry::Box { x, y: 60.0, w: 40.0, h: 260.0, rotation_deg: 0.0 }, "t", "t");
            l.parent = Some("r".into());
            l.transcription = Some(Transcription { text: "漢字漢字".into(), writing_mode: WritingMode::VerticalRl, direction: Direction::Ttb, ..Default::default() });
            page.annotations.push(l);
            for k in 0..5 {
                let y = 70 + k * 50;
                rect(&mut img, x as u32 + 6, y, x as u32 + 34, y + 30); // base glyphs
            }
        }
        // ruby: small glyphs right of l1 (x 182..196), two runs separated by a big gap
        for y in [70u32, 88, 106] {
            rect(&mut img, 184, y, 196, y + 12);
        }
        for y in [230u32, 248] {
            rect(&mut img, 184, y, 196, y + 12);
        }
        // a speck of noise far from any line
        img.put_pixel(60, 330, image::Rgba([0, 0, 0, 255]));
        let found = find(&page, "r", &img);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found.iter().all(|b| b.base == "l1"));
        assert_eq!(found[0].pieces, 3);
        assert!(found[0].bounds.0[0] >= 180.0 && found[0].bounds.1[0] <= 198.0, "{:?}", found[0].bounds);
        assert_eq!(candidate_regions(&page), vec!["r".to_string()]);
        let n = add(&mut page, "r", &found, "t", "t");
        assert_eq!(n, 2);
        let ruby: Vec<&Annotation> = page.annotations.iter().filter(|a| assist::is_furigana(a)).collect();
        assert_eq!(ruby.len(), 2);
        assert!(ruby.iter().all(|a| a.review.state == ReviewState::AiProposed && a.reading_order.is_none() && a.parent.as_deref() == Some("r")));
        assert!(ruby[0].relations.iter().any(|r| r.kind == assist::FURIGANA_OF && r.target == "l1"));
        assert_eq!(add(&mut page, "r", &found, "t", "t"), 0, "not twice");
        assert!(candidate_regions(&page).is_empty());
    }

    #[test]
    fn ruby_split_between_two_columns_is_merged_and_kept_vertical() {
        let mut img = image::RgbaImage::from_pixel(300, 400, image::Rgba([250, 250, 250, 255]));
        let mut page = PageFile::new("p", ImageRef { path: "x.png".into(), sha256: "0".repeat(64), width: 300, height: 400 });
        page.annotations.push(Annotation::new("r".into(), Level::Region, "p", Geometry::Box { x: 40.0, y: 40.0, w: 200.0, h: 300.0, rotation_deg: 0.0 }, "t", "t"));
        // l2 on the left (x 60..100), l1 on the right (x 140..180): a 40 px channel between them
        for (id, x) in [("l1", 140.0), ("l2", 60.0)] {
            let mut l = Annotation::new(id.into(), Level::Line, "p", Geometry::Box { x, y: 60.0, w: 40.0, h: 260.0, rotation_deg: 0.0 }, "t", "t");
            l.parent = Some("r".into());
            l.transcription = Some(Transcription { text: "漢字漢字".into(), writing_mode: WritingMode::VerticalRl, direction: Direction::Ttb, ..Default::default() });
            page.annotations.push(l);
            for k in 0..5 {
                let y = 70 + k * 50;
                rect(&mut img, x as u32 + 6, y, x as u32 + 34, y + 30);
            }
        }
        // ruby of l2 sits right of it, in the channel; some strokes lie nearer l1's left side
        for y in [80u32, 98, 116] {
            rect(&mut img, 103, y, 110, y + 12); // left halves, beside l2
            rect(&mut img, 128, y, 135, y + 12); // right halves, nearer l1
        }
        // a horizontal smear right of l1: not a ruby column
        rect(&mut img, 184, 250, 214, 254);
        rect(&mut img, 184, 258, 214, 262);
        let found = find(&page, "r", &img);
        assert_eq!(found.len(), 1, "one merged column: {found:?}");
        assert_eq!(found[0].base, "l2", "the ruby of the column on its left");
        assert_eq!(found[0].pieces, 6);
        let (lo, hi) = found[0].bounds;
        assert!(lo[0] <= 103.0 && hi[0] >= 135.0 && hi[1] - lo[1] > hi[0] - lo[0], "{:?}", found[0].bounds);
        add(&mut page, "r", &found, "t", "t");
        let ruby = page.annotations.iter().find(|a| assist::is_furigana(a)).unwrap();
        assert_eq!(ruby.transcription.as_ref().unwrap().writing_mode, WritingMode::VerticalRl, "vertical like its line");
    }

    #[test]
    fn horizontal_ruby_sits_above_the_line() {
        let mut img = image::RgbaImage::from_pixel(400, 200, image::Rgba([255, 255, 255, 255]));
        let mut page = PageFile::new("p", ImageRef { path: "x.png".into(), sha256: "0".repeat(64), width: 400, height: 400 });
        page.annotations.push(Annotation::new("r".into(), Level::Region, "p", Geometry::Box { x: 20.0, y: 20.0, w: 300.0, h: 120.0, rotation_deg: 0.0 }, "t", "t"));
        let mut l = Annotation::new("l".into(), Level::Line, "p", Geometry::Box { x: 30.0, y: 70.0, w: 280.0, h: 40.0, rotation_deg: 0.0 }, "t", "t");
        l.parent = Some("r".into());
        l.transcription = Some(Transcription { text: "漢字です".into(), writing_mode: WritingMode::HorizontalTb, direction: Direction::Ltr, ..Default::default() });
        page.annotations.push(l);
        for k in 0..4 {
            rect(&mut img, 36 + k * 60, 76, 70 + k * 60, 104);
        }
        for x in [40u32, 56, 72] {
            rect(&mut img, x, 52, x + 12, 64);
        }
        let found = find(&page, "r", &img);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].bounds.1[1] <= 70.0, "above the line: {:?}", found[0].bounds);
    }
}
