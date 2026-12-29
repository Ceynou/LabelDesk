//! Paint first, box after. With the Mask tool, no label chosen and "Paint first" on, the brush
//! paints a free mask on the page; **Make a box from it** then adds a label of the drawing
//! level fitted to the painted pixels, with the painting as its text-pixel mask.

use super::*;
use crate::masks::{self, Buffer};
use eframe::egui::{Response, TextureHandle, TextureOptions, pos2};

#[derive(Default)]
pub struct Loose {
    /// "Paint first" is on.
    pub on: bool,
    pub buf: Option<Buffer>,
    version: u64,
    last: Option<P>,
    stroking: bool,
    tex: Option<(u64, TextureHandle)>,
}

impl App {
    /// Painting goes to the free mask (no label chosen, "Paint first" on).
    pub fn loose_active(&self) -> bool {
        self.loose.on && self.tool == Tool::Mask && self.review.is_none() && self.mask_target().is_none() && self.cur().is_some()
    }

    /// Pointer input for the free mask. Returns true while it owns the pointer.
    pub fn loose_input(&mut self, ui: &Ui, resp: &Response, cur: Option<P>) -> bool {
        if !self.loose_active() {
            self.loose.stroking = false;
            return false;
        }
        let (pd, sd, alt, cmd) = ui.input(|i| (i.pointer.primary_down(), i.pointer.secondary_down(), i.modifiers.alt, i.modifiers.command));
        if cmd && !self.loose.stroking {
            return false; // Ctrl+click still picks a label
        }
        let down = resp.is_pointer_button_down_on() && (pd || sd);
        match (down, cur) {
            (true, Some(c)) => {
                let Some((w, h)) = self.cur().map(|p| (p.image.width, p.image.height)) else { return false };
                let buf = self.loose.buf.get_or_insert_with(|| Buffer { origin: [0, 0], img: image::GrayImage::new(w.max(1), h.max(1)) });
                let erase = (self.masks.sub == super::mask_edit::MaskTool::Eraser) != (sd || alt);
                let from = self.loose.last.unwrap_or(c);
                buf.stroke(from, c, self.masks.radius as f64, erase);
                self.loose.last = Some(c);
                self.loose.stroking = true;
                self.loose.version += 1;
                true
            }
            _ if self.loose.stroking => {
                self.loose.stroking = false;
                self.loose.last = None;
                true
            }
            _ => false,
        }
    }

    pub fn draw_loose(&mut self, ctx: &egui::Context, painter: &egui::Painter, img_rect: Rect) {
        let Some(buf) = &self.loose.buf else { return };
        if !self.loose.on || self.tool != Tool::Mask {
            return;
        }
        if self.loose.tex.as_ref().is_none_or(|(v, _)| *v != self.loose.version) {
            let col = masks::role_color("ink");
            let (w, h) = buf.img.dimensions();
            let px: Vec<Color32> = buf.img.pixels().map(|p| if p[0] > 0 { Color32::from_rgba_unmultiplied(col[0], col[1], col[2], 150) } else { Color32::TRANSPARENT }).collect();
            let t = ctx.load_texture("loose-mask", egui::ColorImage::new([w as usize, h as usize], px), TextureOptions::NEAREST);
            self.loose.tex = Some((self.loose.version, t));
        }
        let t = &self.loose.tex.as_ref().unwrap().1;
        painter.image(t.id(), img_rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    }

    /// The painted pixels' box, a pixel larger on each side, or `None` when nothing is painted.
    pub fn loose_bounds(&self) -> Option<[u32; 4]> {
        let buf = self.loose.buf.as_ref()?;
        let (w, h) = buf.img.dimensions();
        let mut b = [u32::MAX, u32::MAX, 0, 0];
        for (x, y, p) in buf.img.enumerate_pixels() {
            if p[0] > 0 {
                b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
            }
        }
        (b[0] != u32::MAX).then(|| [b[0].saturating_sub(1), b[1].saturating_sub(1), (b[2] + 2).min(w), (b[3] + 2).min(h)])
    }

    /// A label of the drawing level around what was painted, with the painting as its mask.
    pub fn box_from_loose(&mut self, ctx: &egui::Context) {
        let Some(b) = self.loose_bounds() else {
            self.error("Paint over the text first.");
            return;
        };
        let Some(buf) = self.loose.buf.take() else { return };
        let level = if matches!(self.draw_level, Level::Region | Level::Line | Level::Word) { self.draw_level } else { Level::Line };
        let keep = (self.draw_level, self.draw_class.clone());
        self.draw_level = level;
        let id = self.new_annotation(Geometry::Box { x: b[0] as f64, y: b[1] as f64, w: (b[2] - b[0]) as f64, h: (b[3] - b[1]) as f64, rotation_deg: 0.0 });
        (self.draw_level, self.draw_class) = keep;
        let Some(id) = id else { return };
        let crop = image::imageops::crop_imm(&buf.img, b[0], b[1], b[2] - b[0], b[3] - b[1]).to_image();
        let Some(root) = self.store.as_ref().map(|s| s.root.clone()) else { return };
        match masks::encode(&id, "ink", &crop).and_then(|(path, sha, png)| util::atomic_write(&root.join(&path), &png).map(|_| (path, sha)).map_err(|e| e.to_string())) {
            Ok((path, sha)) => {
                let m = MaskRef { role: "ink".into(), path, sha256: sha, offset: [b[0], b[1]], size: [crop.width(), crop.height()] };
                let id2 = id.clone();
                self.op(move |p, _, _, _| {
                    if let Some(a) = p.get_mut(&id2) {
                        a.masks.push(m);
                        a.provenance.fields.insert("masks".into(), FieldState::Manual);
                    }
                });
            }
            Err(e) => self.error(format!("Could not save the mask: {e}")),
        }
        self.loose.version += 1;
        self.selection = vec![id];
        self.flash(format!("{} made from the painting, with it as its mask (Ctrl+Z undoes)", level.name()), ctx);
    }

    /// The floating bar's row for painting first.
    pub fn loose_bar(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.loose.on, "Paint first, box after").on_hover_text("Paint over a text with the brush (right-drag erases); then make the box from what you painted. Ctrl+click still picks a label.");
            if self.loose.on {
                let level = if matches!(self.draw_level, Level::Region | Level::Line | Level::Word) { self.draw_level } else { Level::Line };
                let has = self.loose_bounds().is_some();
                if ui.add_enabled(has, egui::Button::new(format!("Make a {} box from it", level.name().to_lowercase()))).on_hover_text("The label gets the drawing level chosen in the left toolbar (a line unless it is a region or word)").clicked() {
                    self.box_from_loose(&ctx);
                }
                if ui.add_enabled(has, egui::Button::new("Clear")).clicked() {
                    self.loose.buf = None;
                    self.loose.version += 1;
                }
            }
        });
    }
}
