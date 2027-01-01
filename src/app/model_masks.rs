//! The page models that run in the background outside the AI worker:
//!
//! * **Hayai** (YOLO26m or YOLO26l segmentation) proposes the kinds of label it is chosen for
//!   (panels, balloons, text regions, sound effects) where nobody drew them — the pipeline's
//!   layout step.
//! * **BiRefNet** (manga-text-mask-birefnet, glyph) gives text labels their instance masks, at
//!   the end: it looks at a picture holding only the page's text boxes (everything else white),
//!   one text label's crop at a time, and the label keeps the letters inside its own shape.
//!
//! Everything arrives as proposals, one undo step per page. Masks a person drew or checked are
//! never replaced.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use super::*;
use crate::masks::{self, Buffer};
use crate::ocr::ModelRef;
use crate::zoo::{self, Instance, ZooId};

/// Which labels get masks on a page.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// These labels only.
    Labels(Vec<String>),
    /// Every text label of the page.
    Page,
}

type Config = BTreeMap<String, serde_json::Value>;

/// What Hayai found on one page.
#[derive(Clone)]
pub struct Found {
    pub sha256: String,
    pub options: zoo::Options,
    pub instances: Arc<Vec<Instance>>,
    pub model: ModelRef,
    pub config: Config,
}

/// What BiRefNet made for one page: (label, offset, mask the size of its crop).
pub struct TextMasks {
    pub sha256: String,
    pub model: ModelRef,
    pub config: Config,
    pub masks: Vec<(String, [u32; 2], image::GrayImage)>,
}

/// The text labels to mask on a page, with all its text boxes (what the picture keeps).
#[derive(Clone)]
pub struct MaskJob {
    pub targets: Vec<(String, Geometry)>,
    pub boxes: Vec<Geometry>,
}

enum Payload {
    Found(Found, Vec<String>),
    Masks(TextMasks),
}

pub struct Batch {
    page_id: String,
    result: Result<Payload, String>,
    /// The model it came from (for errors).
    id: ZooId,
}

pub struct ModelMasks {
    tx: Sender<Batch>,
    rx: Receiver<Batch>,
    /// Requests still running.
    pub busy: usize,
    /// "Page 3 of 12" while a model works.
    pub progress: Arc<Mutex<String>>,
    pub cancel: Arc<AtomicBool>,
}

impl Default for ModelMasks {
    fn default() -> Self {
        let (tx, rx) = channel();
        ModelMasks { tx, rx, busy: 0, progress: Arc::new(Mutex::new(String::new())), cancel: Arc::new(AtomicBool::new(false)) }
    }
}

/// The loaded models, kept between requests (loading takes a moment).
static HAYAI: Mutex<Option<(zoo::Options, ZooId, zoo::HayaiSeg)>> = Mutex::new(None);
static BIREFNET: Mutex<Option<(zoo::Options, zoo::BiRefNet)>> = Mutex::new(None);

fn detect(id: ZooId, o: &zoo::Options, img: &image::RgbaImage, sha256: &str) -> Result<Found, String> {
    let mut g = HAYAI.lock().unwrap_or_else(|e| e.into_inner());
    if g.as_ref().is_none_or(|(k, z, _)| k != o || *z != id) {
        *g = None;
        *g = Some((o.clone(), id, zoo::HayaiSeg::load_as(id, o)?));
    }
    let m = &mut g.as_mut().unwrap().2;
    let instances = m.detect(img)?;
    Ok(Found { sha256: sha256.into(), options: o.clone(), instances: Arc::new(instances), model: m.model.clone(), config: m.config() })
}

/// Each target's crop of the text-only picture, through BiRefNet.
pub fn text_masks(o: &zoo::Options, img: &image::RgbaImage, sha256: &str, job: &MaskJob) -> Result<TextMasks, String> {
    let mut g = BIREFNET.lock().unwrap_or_else(|e| e.into_inner());
    if g.as_ref().is_none_or(|(k, _)| k != o) {
        *g = None;
        *g = Some((o.clone(), zoo::BiRefNet::load(o)?));
    }
    let m = &mut g.as_mut().unwrap().1;
    let only = zoo::text_only(img, &job.boxes);
    let (w, h) = only.dimensions();
    let mut out = Vec::new();
    for (id, geom) in &job.targets {
        let (lo, hi) = geom.bounds();
        // a little white around the label, so letters on its edge are seen whole
        let pad = 8.0;
        let (x0, y0) = ((lo[0] - pad).floor().clamp(0.0, w as f64) as u32, (lo[1] - pad).floor().clamp(0.0, h as f64) as u32);
        let (x1, y1) = ((hi[0] + pad).ceil().clamp(0.0, w as f64) as u32, (hi[1] + pad).ceil().clamp(0.0, h as f64) as u32);
        if x1 <= x0 + 1 || y1 <= y0 + 1 {
            continue;
        }
        let crop = image::imageops::crop_imm(&only, x0, y0, x1 - x0, y1 - y0).to_image();
        out.push((id.clone(), [x0, y0], m.mask(&crop)?));
    }
    let mut config = m.config();
    config.insert("task".into(), "text-pixel masks of text labels, on a picture of the text boxes alone".into());
    Ok(TextMasks { sha256: sha256.into(), model: m.model.clone(), config, masks: out })
}

/// A mask a person made, checked or declined: never replaced by a model.
pub fn person_owned(a: &Annotation, role: &str) -> bool {
    if a.checks.get("masks").is_some_and(|c| matches!(c.state, CheckState::Confirmed | CheckState::NotApplicable)) {
        return true;
    }
    a.masks.iter().any(|m| m.role == role) && matches!(a.provenance.fields.get("masks"), Some(FieldState::Manual | FieldState::Corrected | FieldState::Verified | FieldState::Accepted | FieldState::ChangedAfterVerification))
}

/// Hayai's findings of the chosen classes as predictions for [`ai::apply_run`]: panels first,
/// then balloons, then text, so parents exist before what they hold.
fn predictions(found: &[Instance], classes: &[String]) -> Vec<Prediction> {
    let rank = |l: &str| match l {
        "panel" => 0,
        "bubble" => 1,
        _ => 2,
    };
    let mut order: Vec<&Instance> = found.iter().filter(|f| classes.iter().any(|c| *c == f.label)).collect();
    order.sort_by(|a, b| rank(&a.label).cmp(&rank(&b.label)).then(b.score.total_cmp(&a.score)));
    order
        .into_iter()
        .enumerate()
        .map(|(i, f)| {
            let (level, class) = match f.label.as_str() {
                "panel" => (Level::Panel, None),
                "bubble" => (Level::Container, None),
                "onomatopoeia" => (Level::Region, Some("sfx".to_string())),
                _ => (Level::Region, None),
            };
            Prediction { index: i, quad: ai::box_quad(&f.bbox), detection_score: Some(ai::r4(f.score)), level: Some(level), class, label: Some(f.label.clone()), polygon: f.polygon(), ..Default::default() }
        })
        .collect()
}

#[derive(Default)]
pub struct Outcome {
    pub masks: usize,
    pub added: usize,
    pub kept: usize,
    pub errors: Vec<String>,
}

/// Hayai's labels of `classes` where nobody drew them.
pub fn apply_found(page: &mut PageFile, cfg: &ProjectConfig, user: &str, now: &str, found: &Found, classes: &[String]) -> Outcome {
    let mut config = found.config.clone();
    config.insert("task".into(), format!("find {}", classes.join(", ")).into());
    let run = InferenceRun { id: util::new_id("run"), at: now.into(), by: user.into(), model: found.model.clone(), config, scope: RunScope::Page, image_sha256: found.sha256.clone(), predictions: predictions(&found.instances, classes) };
    Outcome { added: ai::apply_run(page, run, cfg).added, ..Default::default() }
}

/// BiRefNet's masks for a page's text labels: each keeps the letters inside its own shape,
/// written into the project's masks folder.
pub fn apply_masks(page: &mut PageFile, user: &str, now: &str, root: &std::path::Path, tm: &TextMasks) -> Outcome {
    let mut out = Outcome::default();
    let size = (page.image.width, page.image.height);
    let mut made = Vec::new();
    for (id, origin, img) in &tm.masks {
        let Some(a) = page.get(id) else { continue };
        if !crate::assist::takes_masks(page, a) {
            continue;
        }
        if person_owned(a, "ink") {
            out.kept += 1;
            continue;
        }
        let mut buf = Buffer::for_label(a, None, size);
        if buf.paste(img, *origin, Some(a)) == 0 {
            continue;
        }
        let Some((off, crop)) = buf.cropped() else { continue };
        match masks::encode(id, "ink", &crop).and_then(|(path, sha, png)| util::atomic_write(&root.join(&path), &png).map(|_| (path, sha)).map_err(|e| e.to_string())) {
            Ok((path, sha)) => made.push((id.clone(), MaskRef { role: "ink".into(), path, sha256: sha, offset: off, size: [crop.width(), crop.height()] })),
            Err(e) => out.errors.push(format!("Could not save a mask: {e}")),
        }
    }
    for (id, m) in made {
        let Some(a) = page.get_mut(&id) else { continue };
        a.masks.retain(|x| x.role != m.role);
        a.masks.push(m);
        a.provenance.fields.insert("masks".into(), FieldState::Proposed);
        a.checks.remove("masks");
        out.masks += 1;
    }
    let mut config = tm.config.clone();
    config.insert("masks_made".into(), out.masks.into());
    page.inference_runs.push(InferenceRun { id: util::new_id("run"), at: now.into(), by: user.into(), model: tm.model.clone(), config, scope: RunScope::Page, image_sha256: tm.sha256.clone(), predictions: Vec::new() });
    out
}

/// The text labels of a page to mask for `target` (checked masks are kept), with its text boxes.
pub fn mask_job(page: &PageFile, target: &Target) -> MaskJob {
    let wanted = |a: &Annotation| {
        crate::assist::takes_masks(page, a)
            && !person_owned(a, "ink")
            && match target {
                Target::Labels(ids) => ids.contains(&a.id),
                Target::Page => true,
            }
    };
    MaskJob {
        targets: page.annotations.iter().filter(|a| wanted(a)).map(|a| (a.id.clone(), a.geometry.clone())).collect(),
        boxes: page.annotations.iter().filter(|a| matches!(a.level, Level::Region | Level::Line | Level::Word | Level::Char)).map(|a| a.geometry.clone()).collect(),
    }
}

impl App {
    /// BiRefNet's text masks for `ids` (or every text label when `None`) on this page.
    pub fn masks_from_model(&mut self, ids: Option<Vec<String>>, ctx: &egui::Context) {
        let Some(pid) = self.cur_id() else { return };
        let target = match ids {
            Some(ids) if ids.is_empty() => {
                self.error("Select the text labels to mask first.");
                return;
            }
            Some(ids) => Target::Labels(ids),
            None => Target::Page,
        };
        self.start_text_masks(vec![pid], target, ctx);
    }

    /// Text masks on every page of the project (each page is one undo step).
    pub fn masks_from_model_all(&mut self, ctx: &egui::Context) {
        let pages: Vec<String> = self.pages().iter().map(|p| p.page_id.clone()).collect();
        self.start_text_masks(pages, Target::Page, ctx);
    }

    fn model_ready(&mut self, id: ZooId) -> bool {
        if let Err(e) = self.models_ui.ready(id, &self.settings.models) {
            self.error(format!("{}: {e}. AI → Models… has it.", id.name()));
            return false;
        }
        if self.model_masks.busy > 0 {
            self.error("A page model is still working; wait for it to finish (or stop it in the Mask tab).");
            return false;
        }
        true
    }

    /// Run `work` on each page's picture in the background, one result per page.
    fn start_page_work(&mut self, id: ZooId, pages: Vec<(String, PathBuf, String)>, work: impl Fn(&image::RgbaImage, &str, usize) -> Result<Payload, String> + Send + 'static, ctx: &egui::Context) {
        if pages.is_empty() {
            return;
        }
        let n = pages.len();
        self.model_masks.busy += 1;
        self.model_masks.cancel.store(false, Ordering::SeqCst);
        let (tx, progress, cancel, repaint) = (self.model_masks.tx.clone(), self.model_masks.progress.clone(), self.model_masks.cancel.clone(), ctx.clone());
        let levels = self.cfg().picture;
        *progress.lock().unwrap() = "Loading the model…".into();
        std::thread::spawn(move || {
            for (k, (pid, path, sha)) in pages.into_iter().enumerate() {
                if cancel.load(Ordering::SeqCst) {
                    break;
                }
                if n > 1 {
                    *progress.lock().unwrap() = format!("Page {} of {n}…", k + 1);
                }
                let result = crate::util::open_image(&path)
                    .map(|i| {
                        let mut img = i.to_rgba8();
                        levels.apply(&mut img);
                        img
                    })
                    .and_then(|img| work(&img, &sha, k));
                let failed = result.is_err();
                let _ = tx.send(Batch { page_id: pid, result, id });
                repaint.request_repaint();
                if failed {
                    break; // the model itself failed: the other pages would too
                }
            }
            progress.lock().unwrap().clear();
            let _ = tx.send(Batch { page_id: String::new(), result: Err(String::new()), id });
            repaint.request_repaint();
        });
        self.flash(format!("{} is looking at {n} page(s) in the background…", id.name()), ctx);
    }

    fn page_files(&self, pages: &[String]) -> Vec<(String, PathBuf, String)> {
        let Some(s) = self.store.as_ref() else { return Vec::new() };
        pages.iter().filter_map(|pid| s.entry(pid).map(|e| (pid.clone(), s.image_path(e), e.sha256.clone()))).collect()
    }

    /// Hayai (`id`: YOLO26m or YOLO26l) proposes `classes` as new labels on these pages.
    pub fn find_with_hayai(&mut self, id: ZooId, pages: Vec<String>, classes: &[&str], ctx: &egui::Context) {
        if !self.model_ready(id) {
            return;
        }
        let (o, classes): (zoo::Options, Vec<String>) = (self.settings.models.clone(), classes.iter().map(|c| c.to_string()).collect());
        let files = self.page_files(&pages);
        self.start_page_work(id, files, move |img, sha, _| detect(id, &o, img, sha).map(|f| Payload::Found(f, classes.clone())), ctx);
    }

    /// BiRefNet's text masks on these pages, for `target`.
    pub(super) fn start_text_masks(&mut self, pages: Vec<String>, target: Target, ctx: &egui::Context) {
        let id = ZooId::BiRefNet;
        if !self.model_ready(id) {
            return;
        }
        let mut jobs = Vec::new();
        for pid in &pages {
            let Some(page) = self.store.as_ref().and_then(|s| s.index_of(pid)).and_then(|i| self.pages().get(i)) else { continue };
            let job = mask_job(page, &target);
            if !job.targets.is_empty() {
                jobs.push((pid.clone(), job));
            }
        }
        if jobs.is_empty() {
            self.flash("No text label to mask here (lines, words, or regions without lines; checked masks are kept)", ctx);
            return;
        }
        let o = self.settings.models.clone();
        let files = self.page_files(&jobs.iter().map(|j| j.0.clone()).collect::<Vec<_>>());
        let jobs: Vec<MaskJob> = jobs.into_iter().map(|j| j.1).collect();
        self.start_page_work(id, files, move |img, sha, k| text_masks(&o, img, sha, &jobs[k]).map(Payload::Masks), ctx);
    }

    pub fn poll_model_masks(&mut self, ctx: &egui::Context) {
        while let Ok(b) = self.model_masks.rx.try_recv() {
            if b.page_id.is_empty() {
                self.model_masks.busy = self.model_masks.busy.saturating_sub(1);
                continue;
            }
            let payload = match b.result {
                Ok(p) => p,
                Err(e) => {
                    self.models_ui.failed.insert(b.id, e.clone());
                    self.error(format!("{}: {e}", b.id.name()));
                    continue;
                }
            };
            let Some(root) = self.store.as_ref().map(|s| s.root.clone()) else { continue };
            let Some(idx) = self.store.as_ref().and_then(|s| s.index_of(&b.page_id)) else { continue };
            match payload {
                Payload::Found(found, classes) => {
                    let Some(out) = self.op_on(idx, move |p, cfg, user, now| apply_found(p, cfg, user, now, &found, &classes)) else { continue };
                    self.flash(format!("{} proposed {} label(s) on {} (Ctrl+Z undoes)", b.id.name(), out.added, b.page_id), ctx);
                }
                Payload::Masks(tm) => {
                    let Some(out) = self.op_on(idx, move |p, _, user, now| apply_masks(p, user, now, &root, &tm)) else { continue };
                    for e in &out.errors {
                        self.error(e.clone());
                    }
                    self.masks.show_all = true;
                    let kept = if out.kept > 0 { format!(", {} kept as people made or checked them", out.kept) } else { String::new() };
                    self.flash(format!("{} text mask(s) proposed{kept} — check them in the Mask tab or the Masks review pass (Ctrl+Z undoes)", out.masks), ctx);
                }
            }
        }
    }

    /// Stop a run over several pages after the current page.
    pub fn stop_model_masks(&mut self) {
        self.model_masks.cancel.store(true, Ordering::SeqCst);
    }
}
