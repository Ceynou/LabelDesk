//! Instance masks: one small greyscale picture per label (its text pixels, or what covers the
//! text), placed on the page by an offset. Editing works on a buffer covering the label; saving
//! crops it to its pixels and writes a content-addressed PNG (`masks/<label>-<role>-<hash>.png`),
//! so undo only has to restore the reference and earlier files stay valid.

use image::{GrayImage, Luma};

use crate::geom::P;
use crate::schema::{Annotation, MaskRef};

/// Mask roles people work with, with their names and overlay colours.
pub const ROLES: [(&str, &str, [u8; 3]); 4] = [
    ("ink", "Text pixels", [236, 64, 160]),
    ("area", "Shape area", [120, 200, 80]),
    ("occlusion", "What covers the text", [255, 152, 0]),
    ("text_region", "Text area", [0, 188, 212]),
];

/// The kinds of mask a text label can have (the order of keys 1–3 in the Mask tool). `area`
/// (a balloon's or panel's whole shape) is still read from older projects but not made any more.
pub const TEXT_ROLES: [&str; 3] = ["ink", "occlusion", "text_region"];

/// The kinds of mask offered, with their names and colours.
pub fn text_roles() -> impl Iterator<Item = &'static (&'static str, &'static str, [u8; 3])> {
    ROLES.iter().filter(|r| TEXT_ROLES.contains(&r.0))
}

/// The mask a label usually has: its text pixels, or for balloons and panels their area.
pub fn default_role(level: crate::schema::Level) -> &'static str {
    match level {
        crate::schema::Level::Panel | crate::schema::Level::Container => "area",
        _ => "ink",
    }
}

pub fn role_color(role: &str) -> [u8; 3] {
    ROLES.iter().find(|r| r.0 == role).map(|r| r.2).unwrap_or([200, 200, 200])
}

pub fn role_name(role: &str) -> &str {
    ROLES.iter().find(|r| r.0 == role).map(|r| r.1).unwrap_or(role)
}

/// An editable mask over a rectangle of the page.
#[derive(Clone, Debug)]
pub struct Buffer {
    pub origin: [u32; 2],
    pub img: GrayImage,
}

impl Buffer {
    /// A buffer covering the label (with a small margin) and its existing mask, inside the page.
    pub fn for_label(a: &Annotation, existing: Option<(&MaskRef, &GrayImage)>, page: (u32, u32)) -> Buffer {
        let (lo, hi) = a.geometry.bounds();
        let pad = 4.0;
        let mut x0 = (lo[0] - pad).floor().max(0.0) as u32;
        let mut y0 = (lo[1] - pad).floor().max(0.0) as u32;
        let mut x1 = ((hi[0] + pad).ceil() as u32).min(page.0);
        let mut y1 = ((hi[1] + pad).ceil() as u32).min(page.1);
        if let Some((m, _)) = existing {
            x0 = x0.min(m.offset[0]);
            y0 = y0.min(m.offset[1]);
            x1 = x1.max(m.offset[0] + m.size[0]).min(page.0);
            y1 = y1.max(m.offset[1] + m.size[1]).min(page.1);
        }
        let (w, h) = (x1.saturating_sub(x0).max(1), y1.saturating_sub(y0).max(1));
        let mut img = GrayImage::new(w, h);
        if let Some((m, src)) = existing {
            for (x, y, p) in src.enumerate_pixels() {
                let (gx, gy) = (m.offset[0] + x, m.offset[1] + y);
                if gx >= x0 && gy >= y0 && gx < x0 + w && gy < y0 + h && p[0] > 0 {
                    img.put_pixel(gx - x0, gy - y0, Luma([255]));
                }
            }
        }
        Buffer { origin: [x0, y0], img }
    }

    pub fn count(&self) -> usize {
        self.img.pixels().filter(|p| p[0] > 0).count()
    }

    /// Paint (or erase) a round brush along a stroke from `a` to `b`, page coordinates.
    pub fn stroke(&mut self, a: P, b: P, radius: f64, erase: bool) {
        let len = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
        let steps = (len / (radius * 0.4).max(0.5)).ceil().max(1.0) as usize;
        for k in 0..=steps {
            let t = k as f64 / steps as f64;
            self.stamp([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t], radius, erase);
        }
    }

    pub fn stamp(&mut self, c: P, radius: f64, erase: bool) {
        let (w, h) = self.img.dimensions();
        let (cx, cy) = (c[0] - self.origin[0] as f64, c[1] - self.origin[1] as f64);
        let r = radius.max(0.5);
        let (x0, x1) = ((cx - r).floor().max(0.0) as u32, ((cx + r).ceil().max(0.0) as u32).min(w));
        let (y0, y1) = ((cy - r).floor().max(0.0) as u32, ((cy + r).ceil().max(0.0) as u32).min(h));
        let v = if erase { 0 } else { 255 };
        for y in y0..y1 {
            for x in x0..x1 {
                let (dx, dy) = (x as f64 + 0.5 - cx, y as f64 + 0.5 - cy);
                if dx * dx + dy * dy <= r * r {
                    self.img.put_pixel(x, y, Luma([v]));
                }
            }
        }
    }

    /// Keep only the pixels inside the label's shape.
    pub fn clip_to(&mut self, a: &Annotation) {
        let o = self.origin;
        for (x, y, p) in self.img.enumerate_pixels_mut() {
            if p[0] > 0 && !a.geometry.contains([(o[0] + x) as f64 + 0.5, (o[1] + y) as f64 + 0.5], 0.5) {
                *p = Luma([0]);
            }
        }
    }

    pub fn clear(&mut self) {
        for p in self.img.pixels_mut() {
            *p = Luma([0]);
        }
    }

    /// Grow (`true`) or shrink by one pixel (3×3 neighbourhood).
    pub fn morph(&mut self, grow: bool) {
        let src = self.img.clone();
        let (w, h) = src.dimensions();
        for y in 0..h {
            for x in 0..w {
                let mut any = false;
                let mut all = true;
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                        let on = nx >= 0 && ny >= 0 && (nx as u32) < w && (ny as u32) < h && src.get_pixel(nx as u32, ny as u32)[0] > 0;
                        any |= on;
                        all &= on;
                    }
                }
                let v = if grow { any } else { all };
                self.img.put_pixel(x, y, Luma([if v { 255 } else { 0 }]));
            }
        }
    }

    /// Ink found in the picture inside the label's shape: Otsu's threshold on brightness, and the
    /// smaller side (dark text on light paper, or light text on dark) taken as ink.
    pub fn from_picture(&mut self, page: &image::RgbaImage, a: &Annotation) -> usize {
        let o = self.origin;
        let (w, h) = self.img.dimensions();
        let mut inside = Vec::new();
        let mut hist = [0u64; 256];
        for y in 0..h {
            for x in 0..w {
                let (gx, gy) = (o[0] + x, o[1] + y);
                if gx >= page.width() || gy >= page.height() || !a.geometry.contains([gx as f64 + 0.5, gy as f64 + 0.5], 0.5) {
                    continue;
                }
                let p = page.get_pixel(gx, gy);
                let l = ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8;
                hist[l as usize] += 1;
                inside.push((x, y, l));
            }
        }
        if inside.is_empty() {
            return 0;
        }
        let t = otsu(&hist);
        let dark = inside.iter().filter(|p| p.2 <= t).count();
        let ink_is_dark = dark * 2 <= inside.len();
        self.clear();
        let mut n = 0;
        for (x, y, l) in inside {
            if (l <= t) == ink_is_dark {
                self.img.put_pixel(x, y, Luma([255]));
                n += 1;
            }
        }
        n
    }

    /// Fill (or erase) everything inside a closed outline drawn on the page.
    pub fn fill_polygon(&mut self, pts: &[P], erase: bool) -> usize {
        if pts.len() < 3 {
            return 0;
        }
        let o = self.origin;
        let v = if erase { 0 } else { 255 };
        let (lo, hi) = crate::geom::bounds(pts);
        let (w, h) = self.img.dimensions();
        let x0 = (lo[0] - o[0] as f64).floor().clamp(0.0, w as f64) as u32;
        let x1 = (hi[0] - o[0] as f64).ceil().clamp(0.0, w as f64) as u32;
        let y0 = (lo[1] - o[1] as f64).floor().clamp(0.0, h as f64) as u32;
        let y1 = (hi[1] - o[1] as f64).ceil().clamp(0.0, h as f64) as u32;
        let mut n = 0;
        for y in y0..y1 {
            for x in x0..x1 {
                let c = [(o[0] + x) as f64 + 0.5, (o[1] + y) as f64 + 0.5];
                if crate::geom::point_in_poly(c, pts) {
                    self.img.put_pixel(x, y, Luma([v]));
                    n += 1;
                }
            }
        }
        n
    }

    /// Fill (or erase) the connected patch under `seed`: the ink stroke it is on (dark text on
    /// light paper, or light on dark, as in [`Buffer::from_picture`]), or, on paper, the paper
    /// area around it up to the surrounding lines (the inside of a balloon). Stays inside the
    /// buffer. Returns how many pixels changed state.
    pub fn flood(&mut self, page: &image::RgbaImage, a: &Annotation, seed: P, erase: bool) -> usize {
        let o = self.origin;
        let (w, h) = self.img.dimensions();
        let (sx, sy) = (seed[0].floor() as i64 - o[0] as i64, seed[1].floor() as i64 - o[1] as i64);
        if sx < 0 || sy < 0 || sx >= w as i64 || sy >= h as i64 {
            return 0;
        }
        let lum = |x: u32, y: u32| -> u8 {
            let (gx, gy) = ((o[0] + x).min(page.width() - 1), (o[1] + y).min(page.height() - 1));
            let p = page.get_pixel(gx, gy);
            ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8
        };
        // ink / paper split from the label's own pixels
        let mut hist = [0u64; 256];
        for y in 0..h {
            for x in 0..w {
                if a.geometry.contains([(o[0] + x) as f64 + 0.5, (o[1] + y) as f64 + 0.5], 0.5) {
                    hist[lum(x, y) as usize] += 1;
                }
            }
        }
        if hist.iter().sum::<u64>() == 0 {
            for y in 0..h {
                for x in 0..w {
                    hist[lum(x, y) as usize] += 1;
                }
            }
        }
        let t = otsu(&hist);
        let total: u64 = hist.iter().sum();
        let dark: u64 = hist[..=t as usize].iter().sum();
        let ink_dark = dark * 2 <= total;
        let is_ink = |x: u32, y: u32| (lum(x, y) <= t) == ink_dark;
        let want = is_ink(sx as u32, sy as u32);
        let v = if erase { 0 } else { 255 };
        let mut seen = vec![false; (w * h) as usize];
        let mut stack = vec![(sx as u32, sy as u32)];
        seen[(sy as u32 * w + sx as u32) as usize] = true;
        let mut n = 0;
        while let Some((x, y)) = stack.pop() {
            if (self.img.get_pixel(x, y)[0] > 0) != !erase {
                n += 1;
            }
            self.img.put_pixel(x, y, Luma([v]));
            // strokes join diagonally; paper only through edges (so it stops at thin lines)
            let steps: &[(i64, i64)] = if want { &[(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)] } else { &[(0, -1), (-1, 0), (1, 0), (0, 1)] };
            for (dx, dy) in steps {
                let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                    continue;
                }
                let (nx, ny) = (nx as u32, ny as u32);
                let i = (ny * w + nx) as usize;
                if !seen[i] && is_ink(nx, ny) == want {
                    seen[i] = true;
                    stack.push((nx, ny));
                }
            }
        }
        n
    }

    /// Replace the buffer with another mask placed at `origin` on the page, keeping only what
    /// lies inside `clip` (a label's shape) when given. Returns the pixels set.
    pub fn paste(&mut self, src: &GrayImage, origin: [u32; 2], clip: Option<&Annotation>) -> usize {
        let o = self.origin;
        let mut n = 0;
        for (x, y, p) in self.img.enumerate_pixels_mut() {
            let (gx, gy) = (o[0] + x, o[1] + y);
            let on = gx >= origin[0]
                && gy >= origin[1]
                && gx - origin[0] < src.width()
                && gy - origin[1] < src.height()
                && src.get_pixel(gx - origin[0], gy - origin[1])[0] > 0
                && clip.is_none_or(|a| a.geometry.contains([gx as f64 + 0.5, gy as f64 + 0.5], 0.5));
            *p = Luma([if on { 255 } else { 0 }]);
            n += on as usize;
        }
        n
    }

    /// Copy the page text mask inside the label's shape.
    pub fn from_page_mask(&mut self, mask: &GrayImage, a: &Annotation) -> usize {
        let o = self.origin;
        let mut n = 0;
        for (x, y, p) in self.img.enumerate_pixels_mut() {
            let (gx, gy) = (o[0] + x, o[1] + y);
            let on = gx < mask.width() && gy < mask.height() && mask.get_pixel(gx, gy)[0] > 0 && a.geometry.contains([gx as f64 + 0.5, gy as f64 + 0.5], 0.5);
            *p = Luma([if on { 255 } else { 0 }]);
            n += on as usize;
        }
        n
    }

    /// The smallest picture holding every mask pixel, with its page offset (`None` when empty).
    pub fn cropped(&self) -> Option<([u32; 2], GrayImage)> {
        let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
        for (x, y, p) in self.img.enumerate_pixels() {
            if p[0] > 0 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
        if x0 == u32::MAX {
            return None;
        }
        let part = image::imageops::crop_imm(&self.img, x0, y0, x1 - x0, y1 - y0).to_image();
        Some(([self.origin[0] + x0, self.origin[1] + y0], part))
    }
}

/// Otsu's threshold of a brightness histogram.
pub fn otsu(hist: &[u64; 256]) -> u8 {
    let total: u64 = hist.iter().sum();
    let sum: f64 = hist.iter().enumerate().map(|(i, n)| i as f64 * *n as f64).sum();
    let (mut sum_b, mut w_b, mut best, mut t) = (0.0, 0u64, -1.0, 0u8);
    for (i, n) in hist.iter().enumerate() {
        w_b += n;
        if w_b == 0 {
            continue;
        }
        let w_f = total - w_b;
        if w_f == 0 {
            break;
        }
        sum_b += i as f64 * *n as f64;
        let (m_b, m_f) = (sum_b / w_b as f64, (sum - sum_b) / w_f as f64);
        let between = w_b as f64 * w_f as f64 * (m_b - m_f).powi(2);
        if between > best {
            best = between;
            t = i as u8;
        }
    }
    t
}

/// PNG bytes and the content-addressed path for a label's mask.
pub fn encode(label: &str, role: &str, img: &GrayImage) -> Result<(String, String, Vec<u8>), String> {
    let mut png = Vec::new();
    image::DynamicImage::ImageLuma8(img.clone()).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
    let sha = crate::util::sha256_bytes(&png);
    let path = format!("masks/{label}-{role}-{}.png", &sha[..12]);
    Ok((path, sha, png))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{Geometry, Level};

    fn label() -> Annotation {
        Annotation::new("a1".into(), Level::Line, "p", Geometry::Box { x: 10.0, y: 10.0, w: 20.0, h: 10.0, rotation_deg: 0.0 }, "t", "t")
    }

    #[test]
    fn paint_crop_grow_shrink() {
        let a = label();
        let mut b = Buffer::for_label(&a, None, (100, 100));
        assert_eq!(b.origin, [6, 6]);
        assert!(b.cropped().is_none());
        b.stroke([15.0, 15.0], [25.0, 15.0], 1.5, false);
        let (off, img) = b.cropped().unwrap();
        assert!(off[0] >= 13 && off[0] <= 14 && img.width() >= 12, "{off:?} {:?}", img.dimensions());
        let n = b.count();
        b.morph(true);
        assert!(b.count() > n);
        b.morph(false);
        b.morph(false);
        assert!(b.count() < n);
        b.stamp([20.0, 15.0], 30.0, true);
        assert_eq!(b.count(), 0, "erasing");
    }

    #[test]
    fn lasso_and_fill() {
        let a = label();
        let mut page = image::RgbaImage::from_pixel(100, 100, image::Rgba([250, 250, 250, 255]));
        for x in 14..18 {
            for y in 12..18 {
                page.put_pixel(x, y, image::Rgba([10, 10, 10, 255]));
            }
        }
        page.put_pixel(25, 15, image::Rgba([10, 10, 10, 255]));
        let mut b = Buffer::for_label(&a, None, (100, 100));
        // a click on the stroke takes just that stroke
        assert_eq!(b.flood(&page, &a, [15.5, 14.5], false), 24);
        assert_eq!(b.count(), 24);
        // shift-click removes it again
        b.flood(&page, &a, [15.5, 14.5], true);
        assert_eq!(b.count(), 0);
        // a lasso square
        let n = b.fill_polygon(&[[10.0, 10.0], [20.0, 10.0], [20.0, 20.0], [10.0, 20.0]], false);
        assert_eq!(n, 100);
        b.fill_polygon(&[[10.0, 10.0], [15.0, 10.0], [15.0, 20.0], [10.0, 20.0]], true);
        assert_eq!(b.count(), 50);
        assert_eq!(default_role(crate::schema::Level::Container), "area");
    }

    #[test]
    fn ink_from_the_picture_is_the_minority_inside_the_shape() {
        let a = label();
        let mut page = image::RgbaImage::from_pixel(100, 100, image::Rgba([250, 250, 245, 255]));
        for x in 14..18 {
            for y in 12..18 {
                page.put_pixel(x, y, image::Rgba([10, 10, 10, 255]));
            }
        }
        // dark outside the shape is not ink of this label
        page.put_pixel(5, 5, image::Rgba([0, 0, 0, 255]));
        let mut b = Buffer::for_label(&a, None, (100, 100));
        assert_eq!(b.from_picture(&page, &a), 24);
        let (off, img) = b.cropped().unwrap();
        assert_eq!((off, img.dimensions()), ([14, 12], (4, 6)));
        // light text on a dark sign
        let inv = image::RgbaImage::from_fn(100, 100, |x, y| {
            let p = page.get_pixel(x, y);
            image::Rgba([255 - p[0], 255 - p[1], 255 - p[2], 255])
        });
        assert_eq!(b.from_picture(&inv, &a), 24);
        let (path, _, _) = encode("a1", "ink", &img).unwrap();
        assert!(path.starts_with("masks/a1-ink-") && path.ends_with(".png"));
    }
}
