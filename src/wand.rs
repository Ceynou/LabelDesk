//! Magic wand: the outline of a balloon from one click inside it.
//!
//! Most balloons are a light area closed by a dark line. From the clicked pixel, the light
//! pixels around it are filled (small gaps in the line are closed first, so the fill does not
//! leak out), the outer edge of that area is traced, and simplified into a polygon. The text
//! inside the balloon leaves holes in the fill, which the outer edge ignores.

use crate::geom::P;

/// Why the wand found nothing.
#[derive(Debug, PartialEq)]
pub enum WandError {
    /// The click was on a dark pixel (the line or the text), not inside the light area.
    NotLight,
    /// The light area runs to the edge of the picture or covers most of it: the line around it
    /// is open.
    Leaks,
    /// Too small to be a balloon.
    TooSmall,
}

impl WandError {
    pub fn message(&self) -> &'static str {
        match self {
            WandError::NotLight => "Click on the light inside of the balloon, not on its line or its text",
            WandError::Leaks => "The light area isn't closed (its line has a gap or it runs off the page): draw it as a polygon, or raise the gap closing in Project settings → Tools",
            WandError::TooSmall => "That area is too small to be a balloon",
        }
    }
}

/// Settings: `light` is the lowest luminance counted as inside, `gap` the widest gap in the
/// line that is closed, `include_line` grows the polygon over the line itself.
pub fn outline_at(img: &image::RgbaImage, at: P, light: u8, gap: u32, include_line: bool) -> Result<Vec<P>, WandError> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let (sx, sy) = (at[0].floor() as isize, at[1].floor() as isize);
    if sx < 0 || sy < 0 || sx as usize >= w || sy as usize >= h {
        return Err(WandError::NotLight);
    }
    // dark pixels, widened by the gap so that small openings in the line are closed
    let mut dark: Vec<bool> = img.pixels().map(|p| ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) < light as u32).collect();
    if gap > 0 {
        dark = dilate(&dark, w, h, gap as usize);
    }
    let start = sy as usize * w + sx as usize;
    // the click may sit on a letter: take the nearest light pixel around it
    let seed = if dark[start] {
        // ring by ring, up to the size of a large letter
        (1..=24isize)
            .find_map(|r| {
                (-r..=r)
                    .flat_map(|dy| (-r..=r).map(move |dx| (dx, dy)))
                    .filter(|&(dx, dy)| dx.abs() == r || dy.abs() == r)
                    .map(|(dx, dy)| (sx + dx, sy + dy))
                    .filter(|&(x, y)| x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h)
                    .map(|(x, y)| y as usize * w + x as usize)
                    .find(|&i| !dark[i])
            })
            .ok_or(WandError::NotLight)?
    } else {
        start
    };
    // flood fill (4-connected)
    let mut fill = vec![false; w * h];
    let mut stack = vec![seed];
    fill[seed] = true;
    let mut count = 0usize;
    let mut touches_edge = 0usize;
    while let Some(i) = stack.pop() {
        count += 1;
        let (x, y) = (i % w, i / w);
        if x == 0 || y == 0 || x == w - 1 || y == h - 1 {
            touches_edge += 1;
        }
        let mut push = |j: usize| {
            if !fill[j] && !dark[j] {
                fill[j] = true;
                stack.push(j);
            }
        };
        if x > 0 {
            push(i - 1);
        }
        if x + 1 < w {
            push(i + 1);
        }
        if y > 0 {
            push(i - w);
        }
        if y + 1 < h {
            push(i + w);
        }
    }
    if count * 3 > w * h || touches_edge > (w + h) / 20 {
        return Err(WandError::Leaks);
    }
    if count < 64 {
        return Err(WandError::TooSmall);
    }
    // back out over what the gap closing took away, and over the line when asked
    let grow = gap as usize + if include_line { line_width(img, &fill, w, h, light).min(12) } else { 0 };
    if grow > 0 {
        fill = dilate(&fill, w, h, grow);
    }
    let contour = trace(&fill, w, h);
    if contour.len() < 8 {
        return Err(WandError::TooSmall);
    }
    let mut eps = 1.2;
    let mut poly = simplify(&contour, eps);
    while poly.len() > 120 && eps < 20.0 {
        eps *= 1.5;
        poly = simplify(&contour, eps);
    }
    Ok(poly)
}

/// Square dilation by `r` pixels (separable running maximum).
fn dilate(m: &[bool], w: usize, h: usize, r: usize) -> Vec<bool> {
    let mut tmp = vec![false; w * h];
    for y in 0..h {
        let row = &m[y * w..(y + 1) * w];
        let mut last: isize = -(r as isize) - 1;
        // distance to the nearest set pixel on the left, then on the right
        for x in 0..w {
            if row[x] {
                last = x as isize;
            }
            if x as isize - last <= r as isize {
                tmp[y * w + x] = true;
            }
        }
        let mut next: isize = w as isize + r as isize + 1;
        for x in (0..w).rev() {
            if row[x] {
                next = x as isize;
            }
            if next - x as isize <= r as isize {
                tmp[y * w + x] = true;
            }
        }
    }
    let mut out = vec![false; w * h];
    for x in 0..w {
        let mut last: isize = -(r as isize) - 1;
        for y in 0..h {
            if tmp[y * w + x] {
                last = y as isize;
            }
            if y as isize - last <= r as isize {
                out[y * w + x] = true;
            }
        }
        let mut next: isize = h as isize + r as isize + 1;
        for y in (0..h).rev() {
            if tmp[y * w + x] {
                next = y as isize;
            }
            if next - y as isize <= r as isize {
                out[y * w + x] = true;
            }
        }
    }
    out
}

/// How thick the dark line around the filled area is: the median run of dark pixels going
/// outwards from the fill's edge, sampled along rows and columns.
fn line_width(img: &image::RgbaImage, fill: &[bool], w: usize, h: usize, light: u8) -> usize {
    let dark = |x: usize, y: usize| {
        let p = img.get_pixel(x as u32, y as u32);
        ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) < light as u32
    };
    let mut runs = Vec::new();
    for y in (0..h).step_by(3) {
        // rightmost filled pixel of the row, then the dark run after it
        if let Some(x) = (0..w).rev().find(|&x| fill[y * w + x]) {
            let run = (x + 1..w).take_while(|&k| dark(k, y)).count();
            if run > 0 {
                runs.push(run);
            }
        }
        if let Some(x) = (0..w).find(|&x| fill[y * w + x]) {
            let run = (0..x).rev().take_while(|&k| dark(k, y)).count();
            if run > 0 {
                runs.push(run);
            }
        }
    }
    if runs.is_empty() {
        return 0;
    }
    runs.sort();
    runs[runs.len() / 2]
}

/// The outer edge of the set pixels around the first set pixel in reading order (Moore
/// neighbour tracing), as pixel corner points.
fn trace(m: &[bool], w: usize, h: usize) -> Vec<P> {
    let at = |x: isize, y: isize| x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h && m[y as usize * w + x as usize];
    let Some(first) = m.iter().position(|&b| b) else { return Vec::new() };
    let (sx, sy) = ((first % w) as isize, (first / w) as isize);
    // clockwise neighbours starting west
    const D: [(isize, isize); 8] = [(-1, 0), (-1, -1), (0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1)];
    let mut out = vec![[sx as f64, sy as f64]];
    let (mut x, mut y) = (sx, sy);
    // we came from the west (the pixel left of the first one is empty)
    let mut back = 0usize;
    let limit = 4 * (w + h) * 8;
    for _ in 0..limit {
        let mut found = None;
        for k in 1..=8 {
            let d = (back + k) % 8;
            let (nx, ny) = (x + D[d].0, y + D[d].1);
            if at(nx, ny) {
                found = Some((nx, ny, d));
                break;
            }
        }
        let Some((nx, ny, d)) = found else { break };
        // the next search starts from the neighbour just before the one found
        back = (d + 4 + 1) % 8;
        x = nx;
        y = ny;
        if x == sx && y == sy {
            break;
        }
        out.push([x as f64, y as f64]);
    }
    // pixel centres
    out.into_iter().map(|p| [p[0] + 0.5, p[1] + 0.5]).collect()
}

/// Douglas–Peucker on a closed outline.
fn simplify(pts: &[P], eps: f64) -> Vec<P> {
    if pts.len() < 4 {
        return pts.to_vec();
    }
    // split at the point farthest from the first, so both halves are open polylines
    let far = (0..pts.len()).max_by(|&a, &b| crate::geom::dist(pts[0], pts[a]).total_cmp(&crate::geom::dist(pts[0], pts[b]))).unwrap();
    let mut a = dp(&pts[..=far], eps);
    let mut tail: Vec<P> = pts[far..].to_vec();
    tail.push(pts[0]);
    let b = dp(&tail, eps);
    a.pop();
    a.extend(b);
    a.pop();
    a
}

fn dp(pts: &[P], eps: f64) -> Vec<P> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let (a, b) = (pts[0], pts[pts.len() - 1]);
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = (dx * dx + dy * dy).sqrt().max(1e-9);
    let (mut best, mut idx) = (0.0, 0);
    for (i, p) in pts.iter().enumerate().take(pts.len() - 1).skip(1) {
        let d = ((p[0] - a[0]) * dy - (p[1] - a[1]) * dx).abs() / len;
        if d > best {
            best = d;
            idx = i;
        }
    }
    if best <= eps {
        return vec![a, b];
    }
    let mut left = dp(&pts[..=idx], eps);
    let right = dp(&pts[idx..], eps);
    left.pop();
    left.extend(right);
    left
}

#[cfg(test)]
mod tests {
    use super::*;

    fn balloon(w: u32, h: u32, gap: bool) -> image::RgbaImage {
        // a white page with a black ellipse line and a few "letters" inside
        let mut img = image::RgbaImage::from_pixel(w, h, image::Rgba([255, 255, 255, 255]));
        let (cx, cy, rx, ry) = (w as f64 / 2.0, h as f64 / 2.0, w as f64 * 0.3, h as f64 * 0.25);
        for y in 0..h {
            for x in 0..w {
                let e = ((x as f64 - cx) / rx).powi(2) + ((y as f64 - cy) / ry).powi(2);
                let on_line = (0.92..1.08).contains(&e);
                let opening = gap && x as f64 > cx + rx * 0.9 && (y as f64 - cy).abs() < 1.0;
                let letter = (x as f64 - cx).abs() < 6.0 && (y as f64 - cy + 10.0).abs() < 14.0;
                if (on_line && !opening) || letter {
                    img.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
                }
            }
        }
        img
    }

    #[test]
    fn a_click_inside_a_balloon_gives_its_outline() {
        let img = balloon(400, 300, false);
        let poly = outline_at(&img, [140.0, 150.0], 150, 2, true).expect("an outline");
        let (lo, hi) = crate::geom::bounds(&poly);
        // the ellipse line runs from 80 to 320 across and 75 to 225 down (with its thickness)
        assert!((lo[0] - 80.0).abs() < 8.0 && (hi[0] - 320.0).abs() < 8.0, "{lo:?} {hi:?}");
        assert!((lo[1] - 75.0).abs() < 8.0 && (hi[1] - 225.0).abs() < 8.0, "{lo:?} {hi:?}");
        assert!(poly.len() >= 8 && poly.len() <= 120, "{} points", poly.len());
        // a click on the letter still finds the balloon
        assert!(outline_at(&img, [200.0, 140.0], 150, 2, true).is_ok());
    }

    #[test]
    fn small_gaps_are_closed_and_open_areas_refused() {
        let img = balloon(400, 300, true);
        assert!(outline_at(&img, [140.0, 150.0], 150, 2, true).is_ok(), "a 2 px opening is closed");
        assert_eq!(outline_at(&img, [140.0, 150.0], 150, 0, true), Err(WandError::Leaks), "without closing it leaks");
        assert_eq!(outline_at(&img, [10.0, 10.0], 150, 2, true), Err(WandError::Leaks), "outside every balloon");
    }
}
