//! Instance masks: the Mask tool on the page, its floating toolbar, the Mask tab and the overlay.
//!
//! Every tool works on an in-memory buffer covering the label; finishing a stroke, a fill, a lasso
//! or a box saves it as one undo step. The model (BiRefNet, on the text boxes alone) proposes masks in `model_masks.rs`.

use super::*;
use crate::assist::Pass;
use crate::icons::Icon;
use crate::masks::{self, Buffer};
use eframe::egui::{Pos2, Response, RichText, pos2};

/// What the pointer does on the label being masked.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MaskTool {
    Brush,
    Eraser,
    Fill,
    Lasso,
    Rect,
}

impl MaskTool {
    pub const ALL: [MaskTool; 5] = [MaskTool::Brush, MaskTool::Eraser, MaskTool::Fill, MaskTool::Lasso, MaskTool::Rect];

    pub fn name(self) -> &'static str {
        match self {
            MaskTool::Brush => "Brush",
            MaskTool::Eraser => "Eraser",
            MaskTool::Fill => "Fill",
            MaskTool::Lasso => "Lasso",
            MaskTool::Rect => "Box",
        }
    }

    pub fn key(self) -> Key {
        match self {
            MaskTool::Brush => Key::B,
            MaskTool::Eraser => Key::E,
            MaskTool::Fill => Key::G,
            MaskTool::Lasso => Key::L,
            MaskTool::Rect => Key::M,
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            MaskTool::Brush => Icon::Brush,
            MaskTool::Eraser => Icon::Eraser,
            MaskTool::Fill => Icon::Fill,
            MaskTool::Lasso => Icon::Lasso,
            MaskTool::Rect => Icon::Rect,
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            MaskTool::Brush => "Drag to paint. Right-drag or Alt+drag erases. Shift+click draws a straight line from the end of the last stroke.",
            MaskTool::Eraser => "Drag to erase. Right-drag or Alt+drag paints.",
            MaskTool::Fill => "Click a letter to fill its whole stroke. Right-click or Alt+click removes.",
            MaskTool::Lasso => "Draw around an area to fill it. Right-drag or Alt+drag removes it.",
            MaskTool::Rect => "Drag a rectangle to fill it. Right-drag or Alt+drag removes it.",
        }
    }

    fn paints_with_brush(self) -> bool {
        matches!(self, MaskTool::Brush | MaskTool::Eraser)
    }
}

/// Where a label's masks stand.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MaskState {
    None,
    Proposed,
    Unchecked,
    Checked,
    NotNeeded,
}

impl MaskState {
    pub fn of(a: &Annotation) -> MaskState {
        match a.checks.get("masks").map(|c| c.state) {
            Some(CheckState::Confirmed) => MaskState::Checked,
            Some(CheckState::NotApplicable) => MaskState::NotNeeded,
            _ if a.masks.is_empty() => MaskState::None,
            _ if a.provenance.fields.get("masks") == Some(&FieldState::Proposed) => MaskState::Proposed,
            _ => MaskState::Unchecked,
        }
    }

    pub fn text(self) -> &'static str {
        match self {
            MaskState::None => "no mask yet",
            MaskState::Proposed => "proposed, not checked",
            MaskState::Unchecked => "not checked yet",
            MaskState::Checked => "checked",
            MaskState::NotNeeded => "no mask needed",
        }
    }

    pub fn color(self) -> Color32 {
        match self {
            MaskState::None => MUTED,
            MaskState::Proposed | MaskState::Unchecked => WARN,
            MaskState::Checked => GOOD,
            MaskState::NotNeeded => MUTED,
        }
    }
}

/// Which labels the Mask tab lists (and N / Shift+N walk through).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ListFilter {
    All,
    ToCheck,
    Missing,
    Done,
}

impl ListFilter {
    const ALL: [ListFilter; 4] = [ListFilter::All, ListFilter::ToCheck, ListFilter::Missing, ListFilter::Done];

    fn name(self) -> &'static str {
        match self {
            ListFilter::All => "All",
            ListFilter::ToCheck => "To check",
            ListFilter::Missing => "No mask",
            ListFilter::Done => "Done",
        }
    }

    fn keeps(self, s: MaskState) -> bool {
        match self {
            ListFilter::All => true,
            ListFilter::ToCheck => matches!(s, MaskState::Proposed | MaskState::Unchecked),
            ListFilter::Missing => s == MaskState::None,
            ListFilter::Done => matches!(s, MaskState::Checked | MaskState::NotNeeded),
        }
    }
}

pub struct Edit {
    pub id: String,
    pub role: String,
    pub buf: Buffer,
    /// The mask reference the buffer started from (an undo elsewhere makes it stale).
    based_on: Option<String>,
    stroking: bool,
    last: Option<P>,
    version: u64,
}

pub struct MaskUi {
    pub role: String,
    pub sub: MaskTool,
    /// Brush radius in picture pixels.
    pub radius: f32,
    /// Draw every label's masks, not only the one being edited.
    pub show_all: bool,
    /// How strongly masks are drawn over the picture.
    pub opacity: f32,
    /// Darken the page around the label being masked.
    pub dim: bool,
    /// Pick the usual role when another label is chosen (text pixels, or a balloon's area).
    pub auto_role: bool,
    pub filter: ListFilter,
    pub edit: Option<Edit>,
    /// The lasso or box being drawn, in page coordinates, and whether it removes.
    pub path: Vec<P>,
    path_erase: bool,
    /// Where the last brush stroke ended, for Shift+click straight lines.
    line_from: Option<(String, P)>,
    /// The side tab to go back to when leaving the Mask tool.
    pub prev_tab: Option<Tab>,
    last_target: Option<String>,
    images: HashMap<String, Arc<image::GrayImage>>,
    textures: HashMap<String, TextureHandle>,
    edit_tex: Option<(u64, TextureHandle)>,
    version: u64,
}

impl Default for MaskUi {
    fn default() -> Self {
        MaskUi {
            role: "ink".into(),
            sub: MaskTool::Brush,
            radius: 3.0,
            show_all: false,
            opacity: 0.55,
            dim: true,
            auto_role: true,
            filter: ListFilter::All,
            edit: None,
            path: Vec::new(),
            path_erase: false,
            line_from: None,
            prev_tab: None,
            last_target: None,
            images: HashMap::new(),
            textures: HashMap::new(),
            edit_tex: None,
            version: 0,
        }
    }
}

/// What hides the page outside the label being masked.
const ISOLATE: Color32 = Color32::from_rgb(46, 48, 54);

impl App {
    /// The label masks are edited for: the reviewed label in the Masks pass, else the selection
    /// (with the Mask tool or the Mask tab). Only text takes masks.
    pub fn mask_target(&self) -> Option<String> {
        let id = if self.review_pass() == Some(Pass::Masks) {
            self.review_target()
        } else if self.review.is_none() && (self.tool == Tool::Mask || self.tab == Tab::Mask) {
            self.selection.first().cloned()
        } else {
            None
        }?;
        let page = self.cur()?;
        page.get(&id).filter(|a| crate::assist::takes_masks(page, a)).map(|a| a.id.clone())
    }

    /// The pointer paints on the page (Mask tool, or the Masks review pass).
    pub fn mask_painting(&self) -> bool {
        ((self.tool == Tool::Mask && self.review.is_none()) || self.review_pass() == Some(Pass::Masks)) && self.mask_target().is_some()
    }

    /// Follow the chosen label: forget a half-drawn lasso and pick its usual role.
    fn mask_sync(&mut self) {
        let t = self.mask_target();
        if t == self.masks.last_target {
            return;
        }
        self.masks.path.clear();
        self.masks.last_target = t.clone();
        if !self.masks.auto_role {
            return;
        }
        if let Some(a) = t.and_then(|id| self.ann(&id)) {
            let usual = masks::default_role(a.level);
            self.masks.role = if a.masks.is_empty() || a.masks.iter().any(|m| m.role == usual) { usual.to_string() } else { a.masks[0].role.clone() };
        }
    }

    fn mask_file(&mut self, path: &str) -> Option<Arc<image::GrayImage>> {
        if let Some(m) = self.masks.images.get(path) {
            return Some(m.clone());
        }
        let root = self.store.as_ref()?.root.clone();
        let img = Arc::new(image::open(root.join(path)).ok()?.to_luma8());
        self.masks.images.insert(path.to_string(), img.clone());
        Some(img)
    }

    /// The editing buffer for a label's mask of the current role, made when needed.
    fn ensure_edit(&mut self, id: &str) -> Option<()> {
        let role = self.masks.role.clone();
        let a = self.ann(id)?.clone();
        let current = a.masks.iter().find(|m| m.role == role).cloned();
        let fresh = self.masks.edit.as_ref().is_some_and(|e| e.id == id && e.role == role && e.based_on == current.as_ref().map(|m| m.sha256.clone()));
        if fresh {
            return Some(());
        }
        let (w, h) = self.cur().map(|p| (p.image.width, p.image.height))?;
        let existing = current.as_ref().and_then(|m| self.mask_file(&m.path).map(|img| (m.clone(), img)));
        let buf = Buffer::for_label(&a, existing.as_ref().map(|(m, img)| (m, img.as_ref())), (w, h));
        self.masks.version += 1;
        self.masks.edit = Some(Edit { id: id.into(), role, buf, based_on: current.map(|m| m.sha256), stroking: false, last: None, version: self.masks.version });
        Some(())
    }

    /// Save the buffer as the label's mask (one undo step). An empty buffer removes the mask.
    pub fn save_mask_edit(&mut self) {
        // only the text is masked: nothing outside the label's own shape is kept
        let label = self.masks.edit.as_ref().and_then(|e| self.ann(&e.id).cloned());
        let Some(e) = self.masks.edit.as_mut() else { return };
        if let Some(a) = &label {
            e.buf.clip_to(a);
        }
        e.stroking = false;
        e.last = None;
        let (id, role) = (e.id.clone(), e.role.clone());
        let cropped = e.buf.cropped();
        let new_ref = match &cropped {
            Some((off, img)) => match masks::encode(&id, &role, img) {
                Ok((path, sha, png)) => {
                    let Some(root) = self.store.as_ref().map(|s| s.root.clone()) else { return };
                    if let Err(err) = util::atomic_write(&root.join(&path), &png) {
                        self.error(format!("Could not save the mask: {err}"));
                        return;
                    }
                    self.masks.images.insert(path.clone(), Arc::new(img.clone()));
                    Some(MaskRef { role: role.clone(), path, sha256: sha, offset: *off, size: [img.width(), img.height()] })
                }
                Err(err) => {
                    self.error(format!("Could not save the mask: {err}"));
                    return;
                }
            },
            None => None,
        };
        let sha = new_ref.as_ref().map(|m| m.sha256.clone());
        let Some(a) = self.cur_mut().and_then(|p| p.get_mut(&id)) else { return };
        let before = a.masks.clone();
        a.masks.retain(|m| m.role != role);
        if let Some(m) = new_ref {
            a.masks.push(m);
        }
        if a.masks != before {
            let next = match a.provenance.fields.get("masks") {
                Some(FieldState::Proposed | FieldState::Accepted) => FieldState::Corrected,
                Some(s) => *s,
                None => FieldState::Manual,
            };
            a.provenance.fields.insert("masks".into(), next);
            a.checks.remove("masks");
        }
        if let Some(e) = self.masks.edit.as_mut() {
            e.based_on = sha;
        }
        self.commit();
    }

    /// Run an operation on the target's mask buffer and save it.
    pub fn mask_op(&mut self, f: impl FnOnce(&mut Buffer, &Annotation, &mut App) -> String) {
        let Some(id) = self.mask_target() else { return };
        if self.ensure_edit(&id).is_none() {
            return;
        }
        let Some(a) = self.ann(&id).cloned() else { return };
        let mut e = self.masks.edit.take().unwrap();
        let msg = f(&mut e.buf, &a, self);
        self.masks.version += 1;
        e.version = self.masks.version;
        self.masks.edit = Some(e);
        self.save_mask_edit();
        if !msg.is_empty() {
            self.message = Some((msg, 0.0, false));
        }
    }

    pub fn mask_from_picture(&mut self) {
        let Some(pid) = self.cur_id() else { return };
        let Some(img) = self.page_image(&pid) else { return };
        self.mask_op(|b, a, _| format!("{} pixel(s) taken as text from the picture (Ctrl+Z undoes)", b.from_picture(&img, a)));
    }

    pub fn mask_from_page_mask(&mut self) {
        let Some(pid) = self.cur_id() else { return };
        let Some(m) = self.text_mask(&pid) else {
            self.error("This page has no text mask yet: AI → Mark the text pixels of this page");
            return;
        };
        self.mask_op(|b, a, _| format!("{} pixel(s) copied from the page's text mask", b.from_page_mask(&m, a)));
    }

    fn mask_flood(&mut self, seed: P, erase: bool) {
        let Some(pid) = self.cur_id() else { return };
        let Some(img) = self.page_image(&pid) else { return };
        self.mask_op(|b, a, _| if b.flood(&img, a, seed, erase) == 0 { "Nothing changed there".into() } else { String::new() });
    }

    /// Text pixels from the picture for every text label of the page that has no mask yet
    /// (lines and words, and regions without lines), as proposals in one undo step.
    pub fn masks_from_picture_page(&mut self, ctx: &egui::Context) {
        let Some(pid) = self.cur_id() else { return };
        let Some(img) = self.page_image(&pid) else { return };
        let Some(root) = self.store.as_ref().map(|s| s.root.clone()) else { return };
        let r = self.op(move |p, _, _, _| {
            let size = (p.image.width, p.image.height);
            let ids: Vec<String> = p
                .annotations
                .iter()
                .filter(|a| matches!(a.level, Level::Line | Level::Word) || (a.level == Level::Region && !p.annotations.iter().any(|l| l.level == Level::Line && l.parent.as_deref() == Some(a.id.as_str()))))
                .filter(|a| a.masks.iter().all(|m| m.role != "ink") && MaskState::of(a) == MaskState::None)
                .map(|a| a.id.clone())
                .collect();
            let (mut made, mut errors) = (0, Vec::new());
            for id in ids {
                let Some(a) = p.get(&id) else { continue };
                let mut b = Buffer::for_label(a, None, size);
                b.from_picture(&img, a);
                let Some((off, m)) = b.cropped() else { continue };
                match masks::encode(&id, "ink", &m).and_then(|(path, sha, png)| util::atomic_write(&root.join(&path), &png).map(|_| (path, sha)).map_err(|e| e.to_string())) {
                    Ok((path, sha)) => {
                        let a = p.get_mut(&id).unwrap();
                        a.masks.push(MaskRef { role: "ink".into(), path, sha256: sha, offset: off, size: [m.width(), m.height()] });
                        a.provenance.fields.insert("masks".into(), FieldState::Proposed);
                        made += 1;
                    }
                    Err(e) => errors.push(e),
                }
            }
            (made, errors)
        });
        if let Some((made, errors)) = r {
            if let Some(e) = errors.first() {
                self.error(format!("Could not save a mask: {e}"));
            }
            self.masks.show_all = true;
            self.flash(format!("{made} text mask(s) taken from the picture, as proposals (Ctrl+Z undoes)"), ctx);
        }
    }

    /// Mark the target's mask as checked (or as not needed).
    pub fn mask_verdict(&mut self, state: CheckState) {
        let Some(id) = self.mask_target() else { return };
        self.op(move |p, _, user, now| {
            if let Some(a) = p.get_mut(&id) {
                crate::assist::set_check(a, "masks", state, user, now, "checked against the picture", false);
                if state == CheckState::Confirmed && a.provenance.fields.get("masks") == Some(&FieldState::Proposed) {
                    a.provenance.fields.insert("masks".into(), FieldState::Accepted);
                }
            }
        });
    }

    /// The labels the Mask tab lists (the text: lines, words, regions without lines), in a steady
    /// order: by level, each from top to bottom.
    pub fn mask_list(&self) -> Vec<(String, Level, MaskState)> {
        let Some(p) = self.cur() else { return Vec::new() };
        let mut v: Vec<(&Annotation, MaskState)> = p.annotations.iter().filter(|a| crate::assist::takes_masks(p, a) && self.visible(a)).map(|a| (a, MaskState::of(a))).filter(|(_, s)| self.masks.filter.keeps(*s)).collect();
        v.sort_by(|(a, _), (b, _)| {
            let (pa, pb) = (a.geometry.bounds().0, b.geometry.bounds().0);
            a.level.cmp(&b.level).then(pa[1].total_cmp(&pb[1])).then(pa[0].total_cmp(&pb[0]))
        });
        v.into_iter().map(|(a, s)| (a.id.clone(), a.level, s)).collect()
    }

    /// Go to the next (or previous) label of the list.
    pub fn mask_next(&mut self, forward: bool) {
        let list = self.mask_list();
        if list.is_empty() {
            self.message = Some(("No label left in this list".into(), 0.0, false));
            return;
        }
        let cur = self.selection.first().and_then(|s| list.iter().position(|l| &l.0 == s));
        let i = match (cur, forward) {
            (Some(i), true) => (i + 1) % list.len(),
            (Some(i), false) => (i + list.len() - 1) % list.len(),
            (None, true) => 0,
            (None, false) => list.len() - 1,
        };
        self.selection = vec![list[i].0.clone()];
        self.center_selection = true;
    }

    /// Enter: the masks are right (or none is needed), then the next label.
    pub fn mask_confirm_next(&mut self) {
        let Some(id) = self.mask_target() else { return };
        let has = self.ann(&id).is_some_and(|a| !a.masks.is_empty());
        self.mask_verdict(if has { CheckState::Confirmed } else { CheckState::NotApplicable });
        self.mask_next(true);
    }

    /// Pointer input on the page while masking. Returns true while it owns the pointer; a press
    /// away from the label is left to the page (a click picks another label, a drag pans).
    pub fn mask_input(&mut self, ui: &Ui, resp: &Response, cur: Option<P>, press: Option<P>) -> bool {
        self.mask_sync();
        if !self.mask_painting() {
            self.masks.path.clear();
            return false;
        }
        let Some(id) = self.mask_target() else { return false };
        let (pd, sd, alt, shift, cmd) = ui.input(|i| (i.pointer.primary_down(), i.pointer.secondary_down(), i.modifiers.alt, i.modifiers.shift, i.modifiers.command));
        let down = resp.is_pointer_button_down_on() && (pd || sd);
        let stroking = self.masks.edit.as_ref().is_some_and(|e| e.stroking);
        let drawing = !self.masks.path.is_empty();
        let near = |app: &App, c: P| {
            app.ann(&id).is_some_and(|a| {
                let (lo, hi) = a.geometry.bounds();
                let m = app.masks.radius as f64 + 8.0;
                c[0] >= lo[0] - m && c[0] <= hi[0] + m && c[1] >= lo[1] - m && c[1] <= hi[1] + m
            })
        };
        let starts_here = press.or(cur).is_some_and(|c| near(self, c));
        // Ctrl+click always picks a label, even on top of the one being masked
        if cmd && !stroking && !drawing {
            return false;
        }
        let flip = sd || alt;
        match self.masks.sub {
            sub if sub.paints_with_brush() => {
                if !stroking && !(down && starts_here) {
                    return false;
                }
                match (down, cur) {
                    (true, Some(c)) => {
                        if self.ensure_edit(&id).is_none() {
                            return true;
                        }
                        let erase = (sub == MaskTool::Eraser) != flip;
                        let r = self.masks.radius as f64;
                        let line = if !stroking && shift { self.masks.line_from.as_ref().filter(|(l, _)| *l == id).map(|(_, p)| *p) } else { None };
                        self.masks.version += 1;
                        let g = self.masks.version;
                        let e = self.masks.edit.as_mut().unwrap();
                        let from = line.or(e.last).unwrap_or(c);
                        e.buf.stroke(from, c, r, erase);
                        e.last = Some(c);
                        e.stroking = true;
                        e.version = g;
                    }
                    _ if stroking => {
                        let last = self.masks.edit.as_ref().and_then(|e| e.last);
                        self.save_mask_edit();
                        self.masks.line_from = last.map(|p| (id.clone(), p));
                    }
                    _ => {}
                }
                true
            }
            MaskTool::Fill => {
                if (resp.clicked() || resp.secondary_clicked()) && cur.is_some_and(|c| near(self, c)) {
                    self.mask_flood(cur.unwrap(), resp.secondary_clicked() || alt);
                    return true;
                }
                down && starts_here
            }
            sub => {
                if !drawing && !(down && starts_here) {
                    return false;
                }
                if down {
                    let Some(c) = cur else { return true };
                    if self.masks.path.is_empty() {
                        self.masks.path_erase = flip;
                        self.masks.path.push(press.unwrap_or(c));
                    }
                    if sub == MaskTool::Lasso {
                        let step = 1.5 / self.view.zoom.max(0.01) as f64;
                        if self.masks.path.last().is_none_or(|l| geom::dist(*l, c) >= step) {
                            self.masks.path.push(c);
                        }
                    } else {
                        self.masks.path.truncate(1);
                        self.masks.path.push(c);
                    }
                    return true;
                }
                // released: fill what was drawn
                let path = std::mem::take(&mut self.masks.path);
                let pts = if sub == MaskTool::Rect && path.len() == 2 {
                    let (a, b) = (path[0], path[1]);
                    vec![a, [b[0], a[1]], b, [a[0], b[1]]]
                } else {
                    path
                };
                let erase = self.masks.path_erase;
                if pts.len() >= 3 {
                    self.mask_op(move |b, _, _| if b.fill_polygon(&pts, erase) == 0 { "Nothing changed: draw over the label".into() } else { String::new() });
                }
                true
            }
        }
    }

    /// Masks over the page, the darkened surroundings, and the tool's outline under the pointer.
    pub fn draw_masks(&mut self, ctx: &egui::Context, painter: &egui::Painter, img_rect: Rect, iw: f64, pointer: Option<Pos2>) {
        self.mask_sync();
        let target = self.mask_target();
        if target.is_none() && !self.masks.show_all {
            return;
        }
        let s = img_rect.width() / iw.max(1.0) as f32;
        let to = |p: [u32; 2]| img_rect.min + vec2(p[0] as f32 * s, p[1] as f32 * s);
        let tof = |p: P| img_rect.min + vec2(p[0] as f32 * s, p[1] as f32 * s);
        let painting = self.mask_painting();
        // a virtual picture of the text alone: everything outside the label's own shape is hidden
        let isolate = painting && self.masks.dim;
        if isolate {
            if let Some(a) = target.as_ref().and_then(|id| self.ann(id)).cloned() {
                let (lo, hi) = a.geometry.bounds();
                let r = Rect::from_min_max(tof(lo), tof(hi)).intersect(img_rect);
                painter.rect_filled(Rect::from_min_max(img_rect.min, pos2(img_rect.max.x, r.min.y)), 0.0, ISOLATE);
                painter.rect_filled(Rect::from_min_max(pos2(img_rect.min.x, r.max.y), img_rect.max), 0.0, ISOLATE);
                painter.rect_filled(Rect::from_min_max(pos2(img_rect.min.x, r.min.y), pos2(r.min.x, r.max.y)), 0.0, ISOLATE);
                painter.rect_filled(Rect::from_min_max(pos2(r.max.x, r.min.y), pos2(img_rect.max.x, r.max.y)), 0.0, ISOLATE);
                // inside its box but outside its shape (tilted boxes, polygons)
                if !matches!(a.geometry, Geometry::Box { rotation_deg, .. } if rotation_deg == 0.0) {
                    if let Some((t, b)) = self.isolate_texture(ctx, &a) {
                        painter.image(t.id(), Rect::from_min_max(tof([b[0] as f64, b[1] as f64]), tof([b[2] as f64, b[3] as f64])), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    }
                }
            }
        }
        let tint = Color32::WHITE.gamma_multiply(self.masks.opacity.clamp(0.05, 1.0));
        let list: Vec<(String, MaskRef)> = self
            .cur()
            .map(|p| p.annotations.iter().filter(|a| (self.masks.show_all && !isolate) || Some(&a.id) == target.as_ref()).filter(|a| self.visible(a)).flat_map(|a| a.masks.iter().map(move |m| (a.id.clone(), m.clone()))).collect())
            .unwrap_or_default();
        let editing = self.masks.edit.as_ref().map(|e| (e.id.clone(), e.role.clone()));
        for (id, m) in list {
            if editing.as_ref() == Some(&(id.clone(), m.role.clone())) {
                continue; // the buffer is drawn instead
            }
            let Some(t) = self.mask_texture_of(ctx, &m) else { continue };
            let r = Rect::from_min_max(to(m.offset), to([m.offset[0] + m.size[0], m.offset[1] + m.size[1]]));
            painter.image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), tint);
        }
        if let Some(e) = &self.masks.edit {
            let on_page = self.cur().is_some_and(|p| p.get(&e.id).is_some());
            if on_page && (Some(&e.id) == target.as_ref() || self.masks.show_all) {
                if self.masks.edit_tex.as_ref().is_none_or(|(g, _)| *g != e.version) {
                    let t = ctx.load_texture("mask-edit", colorize(&e.buf.img, &e.role), TextureOptions::NEAREST);
                    self.masks.edit_tex = Some((e.version, t));
                }
                let e = self.masks.edit.as_ref().unwrap();
                let (w, h) = e.buf.img.dimensions();
                let r = Rect::from_min_max(to(e.buf.origin), to([e.buf.origin[0] + w, e.buf.origin[1] + h]));
                let t = &self.masks.edit_tex.as_ref().unwrap().1;
                painter.image(t.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), tint);
            }
        }
        if !painting {
            return;
        }
        let flip = ctx.input(|i| i.pointer.secondary_down() || i.modifiers.alt);
        let role_col = rgb(masks::role_color(&self.masks.role));
        // the lasso or box being drawn
        if self.masks.path.len() >= 2 {
            let col = if self.masks.path_erase { Color32::WHITE } else { role_col };
            let pts: Vec<Pos2> = if self.masks.sub == MaskTool::Rect {
                let (a, b) = (self.masks.path[0], self.masks.path[1]);
                [a, [b[0], a[1]], b, [a[0], b[1]]].into_iter().map(tof).collect()
            } else {
                self.masks.path.iter().map(|p| tof(*p)).collect()
            };
            painter.add(egui::Shape::closed_line(pts.clone(), Stroke::new(3.0, Color32::from_black_alpha(170))));
            painter.add(egui::Shape::closed_line(pts, Stroke::new(1.5, col)));
        }
        let Some(p) = pointer else { return };
        if self.masks.sub.paints_with_brush() {
            let erase = (self.masks.sub == MaskTool::Eraser) != flip;
            let col = if erase { Color32::WHITE } else { role_col };
            let r = (self.masks.radius * s).max(2.0);
            painter.circle_stroke(p, r, Stroke::new(1.5, col));
            painter.circle_stroke(p, r + 1.5, Stroke::new(1.0, Color32::from_black_alpha(160)));
            if erase {
                painter.line_segment([p - vec2(r * 0.5, 0.0), p + vec2(r * 0.5, 0.0)], Stroke::new(1.0, col));
            }
            ctx.set_cursor_icon(egui::CursorIcon::None);
        } else {
            // a small badge next to the crosshair says what a click does
            let col = if flip { Color32::WHITE } else { role_col };
            painter.circle_filled(p + vec2(10.0, 10.0), 4.0, col);
            painter.circle_stroke(p + vec2(10.0, 10.0), 5.0, Stroke::new(1.0, Color32::from_black_alpha(170)));
            if flip {
                painter.line_segment([p + vec2(7.0, 10.0), p + vec2(13.0, 10.0)], Stroke::new(1.5, Color32::BLACK));
            }
            ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        }
    }

    /// The cover for a label's box outside its shape: opaque where the shape is not,
    /// transparent where it is. Returns it with the box it covers (page pixels).
    fn isolate_texture(&mut self, ctx: &egui::Context, a: &Annotation) -> Option<(TextureHandle, [u32; 4])> {
        let (lo, hi) = a.geometry.bounds();
        let b = [lo[0].floor().max(0.0) as u32, lo[1].floor().max(0.0) as u32, hi[0].ceil().max(0.0) as u32, hi[1].ceil().max(0.0) as u32];
        let (w, h) = (b[2].saturating_sub(b[0]), b[3].saturating_sub(b[1]));
        if w == 0 || h == 0 {
            return None;
        }
        let key = format!("iso:{}:{:?}", a.id, a.geometry);
        if let Some(t) = self.masks.textures.get(&key) {
            return Some((t.clone(), b));
        }
        // at most about 1500 px on the long side: the edge stays sharp enough at any zoom
        let step = ((w.max(h) as f64 / 1500.0).ceil() as u32).max(1);
        let (tw, th) = (w.div_ceil(step), h.div_ceil(step));
        let mut img = egui::ColorImage::new([tw as usize, th as usize], vec![Color32::TRANSPARENT; (tw * th) as usize]);
        for y in 0..th {
            for x in 0..tw {
                let p = [(b[0] + x * step) as f64 + step as f64 / 2.0, (b[1] + y * step) as f64 + step as f64 / 2.0];
                if !a.geometry.contains(p, 0.0) {
                    img.pixels[(y * tw + x) as usize] = ISOLATE;
                }
            }
        }
        let t = ctx.load_texture(format!("isolate-{key}"), img, TextureOptions::NEAREST);
        self.masks.textures.insert(key, t.clone());
        Some((t, b))
    }

    fn mask_texture_of(&mut self, ctx: &egui::Context, m: &MaskRef) -> Option<TextureHandle> {
        let key = format!("{}:{}", m.role, m.path);
        if let Some(t) = self.masks.textures.get(&key) {
            return Some(t.clone());
        }
        let img = self.mask_file(&m.path)?;
        let t = ctx.load_texture(format!("imask-{key}"), colorize(&img, &m.role), TextureOptions::NEAREST);
        self.masks.textures.insert(key, t.clone());
        Some(t)
    }

    /// Tool buttons, kind-of-mask chips and brush size: on the page's floating bar (one row), in
    /// the Mask tab and in the Masks review pass.
    fn mask_tool_row(&mut self, ui: &mut Ui, compact: bool) {
        let a = self.mask_target().and_then(|id| self.ann(&id)).cloned();
        let tools = |app: &mut App, ui: &mut Ui| {
            for t in MaskTool::ALL {
                let tip = format!("{}  ({:?})\n{}", t.name(), t.key(), t.hint());
                if crate::icons::button(ui, t.icon(), if compact { 26.0 } else { 28.0 }, app.masks.sub == t, &tip).clicked() {
                    app.masks.sub = t;
                    app.masks.path.clear();
                }
            }
            if app.masks.sub.paints_with_brush() {
                ui.add(egui::DragValue::new(&mut app.masks.radius).range(0.5..=60.0).speed(0.1).max_decimals(1).suffix(" px")).on_hover_text("Brush size ( [ and ] )");
            }
        };
        // a coloured dot says which colour each kind is drawn in; the name stays readable
        let roles = |app: &mut App, ui: &mut Ui| {
            for (k, (role, name, col)) in masks::text_roles().enumerate() {
                let has = a.as_ref().is_some_and(|a| a.masks.iter().any(|m| m.role == *role));
                let selected = app.masks.role == *role;
                let mut job = egui::text::LayoutJob::default();
                let fmt = |size: f32, color: Color32| egui::TextFormat { font_id: egui::FontId::proportional(size), color, ..Default::default() };
                job.append(if has { "●" } else { "○" }, 0.0, fmt(if compact { 15.0 } else { 13.0 }, rgb(*col)));
                if !compact {
                    job.append(name, 4.0, fmt(12.5, ui.visuals().text_color()));
                }
                let r = ui.add(egui::Button::selectable(selected, job));
                let tip = format!("{name}  ({}){}", k + 1, if has { " · this label has one" } else { "" });
                if r.on_hover_text(tip).clicked() {
                    app.masks.role = role.to_string();
                }
            }
        };
        if compact {
            ui.horizontal(|ui| {
                tools(self, ui);
                ui.separator();
                roles(self, ui);
                ui.label(RichText::new(masks::role_name(&self.masks.role)).color(rgb(masks::role_color(&self.masks.role))).size(11.5));
            });
        } else {
            ui.horizontal_wrapped(|ui| tools(self, ui));
            ui.horizontal_wrapped(|ui| roles(self, ui));
        }
    }

    /// The floating bar over the page while the Mask tool is on: two short rows, so it hides
    /// little of the page.
    pub fn mask_toolbar(&mut self, ctx: &egui::Context, canvas: Rect, badge: Rect) {
        if self.tool != Tool::Mask || self.review.is_some() || self.cur().is_none() {
            return;
        }
        egui::Area::new(egui::Id::unique("mask-toolbar")).order(egui::Order::Foreground).pivot(egui::Align2::LEFT_TOP).fixed_pos(pos2((canvas.center().x - 230.0).max(badge.right() + 10.0), canvas.top() + 6.0)).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(5.0, 3.0);
                let target = self.mask_target();
                match target.as_ref().and_then(|id| self.ann(id)).cloned() {
                    None => {
                        ui.label(RichText::new("Mask tool: click a text label to mask it").strong());
                        ui.label(RichText::new("Or Mask tab → Find masks.  Esc leaves the tool.").color(MUTED).size(11.5));
                        self.loose_bar(ui);
                    }
                    Some(a) => {
                        let st = MaskState::of(&a);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(a.level.name()).strong().size(12.5));
                            let t = a.text();
                            if !t.trim().is_empty() {
                                ui.label(RichText::new(t.chars().take(14).collect::<String>()).color(MUTED).size(12.0));
                            }
                            ui.label(RichText::new(st.text()).color(st.color()).size(11.5));
                            ui.separator();
                            if ui.small_button("◀").on_hover_text("Previous label  (Shift+N)").clicked() {
                                self.mask_next(false);
                            }
                            if ui.small_button("▶").on_hover_text("Next label  (N)").clicked() {
                                self.mask_next(true);
                            }
                            let right = !a.masks.is_empty();
                            let label = if right { "Right, next ⏎" } else { "None needed, next ⏎" };
                            let tip = if right { "The masks are right; go to the next label  (Enter)" } else { "This label needs no mask; go to the next one  (Enter)" };
                            if ui.add(egui::Button::new(RichText::new(label).color(Color32::WHITE).size(12.0)).fill(if right { Color32::from_rgb(46, 125, 80) } else { Color32::from_rgb(90, 94, 104) })).on_hover_text(tip).clicked() {
                                self.mask_confirm_next();
                            }
                        });
                        self.mask_tool_row(ui, true);
                    }
                }
            });
        });
    }

    /// A label's masks: what it has, the tools, quick fills and the verdict. Shared by the Mask
    /// tab and the Masks review pass.
    pub fn mask_controls(&mut self, ui: &mut Ui) {
        let Some(id) = self.mask_target() else {
            ui.label(RichText::new("Select a label (or pick one in the list below) to see and edit its masks.").color(MUTED));
            return;
        };
        let Some(a) = self.ann(&id).cloned() else { return };
        self.mask_tool_row(ui, false);
        if self.tool != Tool::Mask && self.review_pass() != Some(Pass::Masks) {
            ui.horizontal(|ui| {
                ui.label(RichText::new("The tools paint on the page with the Mask tool.").color(WARN).size(11.5));
                if ui.small_button(format!("Turn it on  ({})", self.settings.shortcut("tool_mask"))).clicked() {
                    self.set_tool(Tool::Mask);
                }
            });
        }
        let current = a.masks.iter().find(|m| m.role == self.masks.role).cloned();
        let editing = self.masks.edit.as_ref().filter(|e| e.id == id && e.role == self.masks.role).map(|e| e.buf.count());
        let (lo, hi) = a.geometry.bounds();
        let area = ((hi[0] - lo[0]) * (hi[1] - lo[1])).max(1.0);
        let pixels = editing.or_else(|| current.as_ref().and_then(|m| self.mask_file(&m.path)).map(|img| img.pixels().filter(|p| p[0] > 0).count()));
        let st = MaskState::of(&a);
        ui.label(
            RichText::new(match pixels {
                Some(n) if current.is_some() || n > 0 => format!("{}: {n} pixel(s), {:.0}% of the label's box · {}", masks::role_name(&self.masks.role), n as f64 / area * 100.0, st.text()),
                _ => format!("No {} mask · {}", masks::role_name(&self.masks.role).to_lowercase(), st.text()),
            })
            .color(st.color())
            .size(11.5),
        );
        let has_page_mask = self.cur_id().is_some_and(|p| self.text_mask(&p).is_some());
        let mut op: Option<&str> = None;
        ui.label(RichText::new("Fill it from").color(MUTED).size(11.0));
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(self.model_masks.busy == 0, egui::Button::new("The model")).on_hover_text("BiRefNet marks the letters of this label, looking at the text boxes alone (a proposal)").clicked() {
                op = Some("model");
            }
            if ui.button("The picture").on_hover_text("Takes the ink inside the label's shape (dark text on light paper, or light on dark)").clicked() {
                op = Some("picture");
            }
            if ui.add_enabled(has_page_mask, egui::Button::new("The page text mask")).on_hover_text("The part of the page's AI text mask inside this label").clicked() {
                op = Some("page");
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("Grow 1 px").clicked() {
                op = Some("grow");
            }
            if ui.button("Shrink 1 px").clicked() {
                op = Some("shrink");
            }
            if ui.button("Clip to the shape").on_hover_text("Remove what lies outside the label's outline").clicked() {
                op = Some("clip");
            }
            if ui.add_enabled(current.is_some() || editing.is_some_and(|n| n > 0), egui::Button::new("Clear")).clicked() {
                op = Some("clear");
            }
        });
        let mut verdict = None;
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(!a.masks.is_empty(), egui::Button::new(RichText::new("Masks are right").color(Color32::WHITE)).fill(Color32::from_rgb(46, 125, 80))).clicked() {
                verdict = Some(CheckState::Confirmed);
            }
            if ui.button("No mask needed").clicked() {
                verdict = Some(CheckState::NotApplicable);
            }
        });
        ui.label(RichText::new(self.masks.sub.hint()).color(MUTED).size(10.5));
        match op {
            Some("model") => {
                let ctx = ui.ctx().clone();
                self.masks_from_model(Some(vec![id.clone()]), &ctx);
            }
            Some("picture") => self.mask_from_picture(),
            Some("page") => self.mask_from_page_mask(),
            Some("grow") => self.mask_op(|b, _, _| {
                b.morph(true);
                String::new()
            }),
            Some("shrink") => self.mask_op(|b, _, _| {
                b.morph(false);
                String::new()
            }),
            Some("clip") => self.mask_op(|b, a, _| {
                b.clip_to(a);
                String::new()
            }),
            Some("clear") => self.mask_op(|b, _, _| {
                b.clear();
                String::new()
            }),
            _ => {}
        }
        if let Some(v) = verdict {
            self.mask_verdict(v);
        }
    }

    /// Making masks for many labels at once: the model, or the picture.
    fn mask_generate(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let id = crate::zoo::ZooId::BiRefNet;
        let ready = self.models_ui.ready(id, &self.settings.models);
        ui.label(RichText::new("Find masks").strong());
        ui.label(RichText::new(format!("{} marks the letters of each text label, looking at a picture of the text boxes alone (everything else white); each label keeps what is inside its own shape. Best done once everything else is annotated.", id.name())).color(MUTED).size(11.0));
        if let Err(e) = &ready {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("Not ready: {e}")).color(WARN).size(11.0));
                if ui.small_button("Models…").clicked() {
                    self.models_ui.open = true;
                }
            });
        }
        if self.model_masks.busy > 0 {
            ui.horizontal(|ui| {
                ui.spinner();
                let p = self.model_masks.progress.lock().unwrap().clone();
                ui.label(if p.is_empty() { "Working…".to_string() } else { p });
                if ui.small_button("Stop").on_hover_text("Stops after the page being looked at").clicked() {
                    self.stop_model_masks();
                }
            });
        }
        let free = self.model_masks.busy == 0 && ready.is_ok();
        let nsel = self.selection.len();
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(free, egui::Button::new("On this page")).on_hover_text("Every text label of this page gets its text pixels where the model found some").clicked() {
                self.masks_from_model(None, &ctx);
            }
            if ui.add_enabled(free && nsel > 0, egui::Button::new(format!("For the {nsel} selected"))).clicked() {
                let ids = self.selection.clone();
                self.masks_from_model(Some(ids), &ctx);
            }
            if ui.add_enabled(free, egui::Button::new("On every page")).on_hover_text("Each page is one undo step").clicked() {
                self.masks_from_model_all(&ctx);
            }
        });
        if ui.button("Text pixels from the picture for every text label").on_hover_text("No model needed: the ink inside each line (or region without lines) that has no mask yet, as proposals").clicked() {
            self.masks_from_picture_page(&ctx);
        }
    }

    /// The Mask tab of the side panel.
    pub(super) fn tab_mask(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let on = self.tool == Tool::Mask;
            let txt = if on { "Mask tool is on" } else { "Paint masks" };
            if ui.add(egui::Button::new(RichText::new(format!("{txt}  ({})", self.settings.shortcut("tool_mask"))).color(if on { Color32::WHITE } else { ui.visuals().text_color() })).fill(if on { ACCENT } else { ui.visuals().widgets.inactive.bg_fill })).clicked() {
                self.set_tool(if on { Tool::Select } else { Tool::Mask });
            }
        });
        ui.label(RichText::new("Instance masks mark, for one text label (line, word, or region without lines), which of its pixels are text or what covers it. Best done last, once everything else is annotated; while you paint, only the label itself shows. They are saved as small pictures in the project's masks folder.").color(MUTED).size(11.0));
        ui.separator();
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            self.mask_generate(ui);
        });
        ui.add_space(4.0);
        ui.label(RichText::new("This label").strong());
        self.mask_controls(ui);
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Labels").strong());
            for f in ListFilter::ALL {
                if ui.selectable_label(self.masks.filter == f, f.name()).clicked() {
                    self.masks.filter = f;
                }
            }
        });
        let list = self.mask_list();
        let total = self.cur().map(|p| p.annotations.iter().filter(|a| !matches!(a.level, Level::Page | Level::Char)).count()).unwrap_or(0);
        let done = self.cur().map(|p| p.annotations.iter().filter(|a| !matches!(a.level, Level::Page | Level::Char) && matches!(MaskState::of(a), MaskState::Checked | MaskState::NotNeeded)).count()).unwrap_or(0);
        ui.label(RichText::new(format!("{done} of {total} label(s) done on this page · N / Shift+N next / previous · Enter: right, next")).color(MUTED).size(10.5));
        let mut pick = None;
        egui::ScrollArea::vertical().id_salt("mask-list").max_height(220.0).show(ui, |ui| {
            for (id, level, st) in &list {
                let Some(a) = self.ann(id) else { continue };
                let roles: String = a.masks.iter().map(|m| m.role.as_str()).collect::<Vec<_>>().join(", ");
                let text: String = a.text().chars().take(14).collect();
                let selected = self.selection.first() == Some(id);
                let line = RichText::new(format!("{}  {}{}", level.name(), if text.trim().is_empty() { String::new() } else { format!("「{text}」 ") }, if roles.is_empty() { String::new() } else { format!("· {roles}") }));
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), egui::Sense::hover());
                    ui.painter().circle_filled(r.center(), 4.0, st.color());
                    if ui.selectable_label(selected, line).on_hover_text(st.text()).clicked() {
                        pick = Some(id.clone());
                    }
                });
            }
            if list.is_empty() {
                ui.label(RichText::new("Nothing in this list.").color(MUTED));
            }
        });
        if let Some(id) = pick {
            self.selection = vec![id];
            self.center_selection = true;
        }
        ui.separator();
        ui.label(RichText::new("Display").strong());
        ui.checkbox(&mut self.masks.show_all, "Show every label's masks");
        ui.checkbox(&mut self.masks.dim, "Show only the text being masked").on_hover_text("A virtual picture of the label alone: everything outside its shape is hidden while you paint, and nothing outside it is kept in its mask");
        ui.checkbox(&mut self.masks.auto_role, "Pick the usual kind of mask for each label").on_hover_text("Text pixels, unless the label already has another kind");
        ui.add(egui::Slider::new(&mut self.masks.opacity, 0.1..=1.0).text("Opacity").max_decimals(2));
    }

    /// The screenshot of the Mask tool: text pixels from the picture, one line chosen, zoomed in.
    pub fn shot_masks(&mut self, ctx: &egui::Context) {
        if self.review.is_some() {
            self.exit_review();
        }
        self.masks_from_picture_page(ctx);
        let line = self.cur().and_then(|p| p.annotations.iter().find(|a| a.level == Level::Line && a.text() == "いらっしゃいませ").map(|a| a.id.clone()));
        if let Some(id) = line {
            self.selection = vec![id];
        }
        self.set_tool(Tool::Mask);
        self.masks.sub = MaskTool::Fill;
        self.view.zoom = 1.6;
        self.view.fitted = false;
        self.center_selection = true;
    }

    /// Keys while masking: [ ] brush size everywhere; with the Mask tool also the tools
    /// (B E G L M), X brush ↔ eraser, 1–3 kind of mask, N / Shift+N next / previous label,
    /// Enter right-and-next, Esc to drop a lasso or leave the tool.
    pub fn mask_keys(&mut self, ctx: &egui::Context) {
        let tool = self.tool == Tool::Mask && self.review.is_none();
        if tool && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            if !self.masks.path.is_empty() {
                self.masks.path.clear();
            } else {
                self.set_tool(Tool::Select);
            }
            return;
        }
        if tool {
            for t in MaskTool::ALL {
                if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, t.key())) {
                    self.masks.sub = t;
                    self.masks.path.clear();
                }
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::X)) {
                self.masks.sub = if self.masks.sub == MaskTool::Brush { MaskTool::Eraser } else { MaskTool::Brush };
            }
            for (k, key) in [Key::Num1, Key::Num2, Key::Num3].into_iter().enumerate() {
                if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key)) {
                    self.masks.role = masks::TEXT_ROLES[k].to_string();
                }
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::N)) {
                self.mask_next(false);
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::N)) {
                self.mask_next(true);
            }
            if self.mask_target().is_some() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
                self.mask_confirm_next();
            }
        }
        if self.mask_target().is_none() {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::OpenBracket)) {
            self.masks.radius = (self.masks.radius / 1.25).max(0.5);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::CloseBracket)) {
            self.masks.radius = (self.masks.radius * 1.25).min(60.0);
        }
    }
}

fn colorize(img: &image::GrayImage, role: &str) -> egui::ColorImage {
    let c = masks::role_color(role);
    let on = Color32::from_rgb(c[0], c[1], c[2]);
    let (w, h) = (img.width() as usize, img.height() as usize);
    let px: Vec<Color32> = img.pixels().map(|p| if p[0] > 0 { on } else { Color32::TRANSPARENT }).collect();
    egui::ColorImage { size: [w, h], source_size: vec2(w as f32, h as f32), pixels: px }
}
