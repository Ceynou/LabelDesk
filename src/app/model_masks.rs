//! Hayai (YOLO26m segmentation) in the background. The whole page goes to the model; each panel,
//! balloon, text block and sound effect comes back with its own pixel mask. A run does what it
//! is asked (`Use`): propose the chosen classes as new labels where nobody drew them (the
//! pre-annotation's layout step), and/or give text labels their text-pixel masks (at the end,
//! once everything else is annotated). Everything arrives as proposals, one undo step per page.
//! Masks a person drew or checked are never replaced.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};

use super::*;
use crate::masks::{self, Buffer};
use crate::ocr::ModelRef;
use crate::zoo::{self, Instance, ZooId};

/// What to mask on a page.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// These labels only.
    Labels(Vec<String>),
    /// Every label of the page.
    Page,
}

type Config = BTreeMap<String, serde_json::Value>;

/// What a Hayai run is for.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Use {
    /// Hayai's classes proposed as new labels where none is drawn yet (`panel`, `bubble`,
    /// `text`, `onomatopoeia`).
    pub propose: Vec<String>,
    /// Give the target text labels their text-pixel masks.
    pub masks: bool,
}

impl Use {
    /// Text-pixel masks for text labels, nothing else.
    pub fn masks() -> Use {
        Use { propose: Vec::new(), masks: true }
    }
    /// Labels for these classes, no masks.
    pub fn find(classes: &[&str]) -> Use {
        Use { propose: classes.iter().map(|c| c.to_string()).collect(), masks: false }
    }
}

/// What the model found on one page.
#[derive(Clone)]
pub struct Found {
    pub sha256: String,
    pub options: zoo::Options,
    pub instances: Arc<Vec<Instance>>,
    pub model: ModelRef,
    pub config: Config,
}

pub struct Batch {
    page_id: String,
    target: Target,
    use_: Use,
    found: Result<Found, String>,
}

pub struct ModelMasks {
    tx: Sender<Batch>,
    rx: Receiver<Batch>,
    /// Requests still running.
    pub busy: usize,
    /// "Page 3 of 12" while the model works.
    pub progress: Arc<Mutex<String>>,
    pub cancel: Arc<AtomicBool>,
    /// The last result per page, so masking one more label does not run the model again.
    pub found: HashMap<String, Found>,
}

impl Default for ModelMasks {
    fn default() -> Self {
        let (tx, rx) = channel();
        ModelMasks { tx, rx, busy: 0, progress: Arc::new(Mutex::new(String::new())), cancel: Arc::new(AtomicBool::new(false)), found: HashMap::new() }
    }
}

/// The loaded model, kept between requests (loading takes a moment).
static MODEL: Mutex<Option<(zoo::Options, zoo::HayaiSeg)>> = Mutex::new(None);

fn detect(o: &zoo::Options, path: &std::path::Path, sha256: &str) -> Result<Found, String> {
    let img = crate::util::open_image(path)?.to_rgba8();
    let mut g = MODEL.lock().unwrap_or_else(|e| e.into_inner());
    if g.as_ref().is_none_or(|(k, _)| k != o) {
        *g = None;
        *g = Some((o.clone(), zoo::HayaiSeg::load(o)?));
    }
    let m = &mut g.as_mut().unwrap().1;
    let instances = m.detect(&img)?;
    Ok(Found { sha256: sha256.into(), options: o.clone(), instances: Arc::new(instances), model: m.model.clone(), config: m.config() })
}

/// A mask a person made, checked or declined: never replaced by the model.
pub fn person_owned(a: &Annotation, role: &str) -> bool {
    if a.checks.get("masks").is_some_and(|c| matches!(c.state, CheckState::Confirmed | CheckState::NotApplicable)) {
        return true;
    }
    a.masks.iter().any(|m| m.role == role) && matches!(a.provenance.fields.get("masks"), Some(FieldState::Manual | FieldState::Corrected | FieldState::Verified | FieldState::Accepted | FieldState::ChangedAfterVerification))
}

/// Which of Hayai's classes give a label its mask: only text gets masks.
fn wanted(level: Level) -> &'static [&'static str] {
    match level {
        Level::Region | Level::Line | Level::Word | Level::Char => &["text", "onomatopoeia"],
        _ => &[],
    }
}



/// A text-pixel mask for each text label from what Hayai found: the text and sound-effect pixels
/// inside the label's own shape. Labels nothing matched are left out.
pub fn match_instances(page: &PageFile, found: &[Instance], ids: &[String]) -> Vec<(String, &'static str, Buffer)> {
    let size = (page.image.width, page.image.height);
    let mut out = Vec::new();
    for id in ids {
        let Some(a) = page.get(id) else { continue };
        let classes = wanted(a.level);
        if classes.is_empty() {
            continue;
        }
        let role = "ink";
        let b = a.geometry.bounds();
        let mut buf = Buffer::for_label(a, None, size);
        let n = {
            let o = buf.origin;
            let (w, h) = buf.img.dimensions();
            let mut n = 0;
            for f in found.iter().filter(|f| classes.contains(&f.label.as_str())) {
                if f.bbox[2] < b.0[0] || f.bbox[0] > b.1[0] || f.bbox[3] < b.0[1] || f.bbox[1] > b.1[1] {
                    continue;
                }
                for y in 0..h {
                    for x in 0..w {
                        let (gx, gy) = (o[0] + x, o[1] + y);
                        if buf.img.get_pixel(x, y)[0] == 0 && f.covers(gx, gy) && a.geometry.contains([gx as f64 + 0.5, gy as f64 + 0.5], 0.5) {
                            buf.img.put_pixel(x, y, image::Luma([255]));
                            n += 1;
                        }
                    }
                }
            }
            n
        };
        if n > 0 {
            out.push((id.clone(), role, buf));
        }
    }
    out
}

/// Hayai's findings as predictions for [`ai::apply_run`]: panels first, then balloons, then
/// text, so parents exist before what they hold.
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

/// Apply what the model found to a page: new labels for the classes asked for, then (when asked)
/// a text-pixel mask for every target text label, written into the project's masks folder.
pub fn apply(page: &mut PageFile, cfg: &ProjectConfig, user: &str, now: &str, root: &std::path::Path, found: &Found, target: &Target, use_: &Use) -> Outcome {
    let mut out = Outcome::default();
    let mut config = found.config.clone();
    let mut task = Vec::new();
    if !use_.propose.is_empty() {
        task.push(format!("find {}", use_.propose.join(", ")));
    }
    if use_.masks {
        task.push("text-pixel masks of text labels".to_string());
    }
    config.insert("task".into(), task.join("; ").into());
    let mut ids: Vec<String> = match target {
        Target::Labels(ids) => ids.clone(),
        Target::Page => page.annotations.iter().filter(|a| crate::assist::takes_masks(page, a)).map(|a| a.id.clone()).collect(),
    };
    let run = InferenceRun { id: util::new_id("run"), at: now.into(), by: user.into(), model: found.model.clone(), config: config.clone(), scope: RunScope::Page, image_sha256: found.sha256.clone(), predictions: Vec::new() };
    if !use_.propose.is_empty() {
        let run = InferenceRun { predictions: predictions(&found.instances, &use_.propose), ..run };
        out.added = ai::apply_run(page, run, cfg).added;
        if let Some(r) = page.inference_runs.last() {
            let new: Vec<String> = r.predictions.iter().filter_map(|p| p.annotation_id.clone()).filter(|id| !ids.contains(id)).collect();
            ids.extend(new);
        }
    } else {
        page.inference_runs.push(run);
    }
    if !use_.masks {
        return out;
    }
    ids.retain(|id| page.get(id).is_some_and(|a| crate::assist::takes_masks(page, a)));
    let before = ids.len();
    ids.retain(|id| page.get(id).is_some_and(|a| !person_owned(a, "ink")));
    out.kept = before - ids.len();
    let mut made = Vec::new();
    for (id, role, buf) in match_instances(page, &found.instances, &ids) {
        let Some((off, img)) = buf.cropped() else { continue };
        match masks::encode(&id, role, &img).and_then(|(path, sha, png)| util::atomic_write(&root.join(&path), &png).map(|_| (path, sha)).map_err(|e| e.to_string())) {
            Ok((path, sha)) => made.push((id, MaskRef { role: role.into(), path, sha256: sha, offset: off, size: [img.width(), img.height()] })),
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
    if let Some(r) = page.inference_runs.last_mut() {
        r.config.insert("masks_made".into(), out.masks.into());
    }
    out
}

impl App {
    /// Run Hayai on the current page and give text-pixel masks to `ids` (or every text label
    /// when `None`).
    pub fn masks_from_model(&mut self, ids: Option<Vec<String>>, ctx: &egui::Context) {
        let Some(pid) = self.cur_id() else { return };
        let target = match ids {
            Some(ids) if ids.is_empty() => {
                self.error("Select the labels to mask first.");
                return;
            }
            Some(ids) => Target::Labels(ids),
            None => Target::Page,
        };
        self.start_masks(vec![pid], target, Use::masks(), ctx);
    }

    /// Text-pixel masks on every page of the project (each page is one undo step).
    pub fn masks_from_model_all(&mut self, ctx: &egui::Context) {
        let pages: Vec<String> = self.pages().iter().map(|p| p.page_id.clone()).collect();
        self.start_masks(pages, Target::Page, Use::masks(), ctx);
    }

    /// Hayai's panels, balloons, text regions and sound effects (`classes`) as new labels on
    /// these pages, without masks.
    pub fn find_with_hayai(&mut self, pages: Vec<String>, classes: &[&str], ctx: &egui::Context) {
        self.start_masks(pages, Target::Page, Use::find(classes), ctx);
    }

    pub(super) fn start_masks(&mut self, pages: Vec<String>, target: Target, use_: Use, ctx: &egui::Context) {
        let id = ZooId::HayaiSeg;
        if let Err(e) = self.models_ui.ready(id, &self.settings.models) {
            self.error(format!("{}: {e}. AI → Models… can download it.", id.name()));
            return;
        }
        if self.model_masks.busy > 0 {
            self.error("The mask model is still working; wait for it to finish (or stop it in the Mask tab).");
            return;
        }
        let o = self.settings.models.clone();
        let Some(s) = self.store.as_ref() else { return };
        let mut jobs: Vec<(String, PathBuf, String)> = Vec::new();
        for pid in pages {
            let Some(e) = s.entry(&pid) else { continue };
            // already found on this very picture with the same settings: use it again
            if let Some(f) = self.model_masks.found.get(&pid).filter(|f| f.sha256 == e.sha256 && f.options == o) {
                let _ = self.model_masks.tx.send(Batch { page_id: pid.clone(), target: target.clone(), use_: use_.clone(), found: Ok(f.clone()) });
                continue;
            }
            jobs.push((pid, s.image_path(e), e.sha256.clone()));
        }
        if jobs.is_empty() {
            ctx.request_repaint();
            return;
        }
        let n = jobs.len();
        self.model_masks.busy += 1;
        self.model_masks.cancel.store(false, Ordering::SeqCst);
        let (tx, progress, cancel, repaint) = (self.model_masks.tx.clone(), self.model_masks.progress.clone(), self.model_masks.cancel.clone(), ctx.clone());
        *progress.lock().unwrap() = "Loading the model…".into();
        std::thread::spawn(move || {
            for (k, (pid, path, sha)) in jobs.into_iter().enumerate() {
                if cancel.load(Ordering::SeqCst) {
                    break;
                }
                if n > 1 {
                    *progress.lock().unwrap() = format!("Page {} of {n}…", k + 1);
                }
                let found = detect(&o, &path, &sha);
                let failed = found.is_err();
                let _ = tx.send(Batch { page_id: pid, target: target.clone(), use_: use_.clone(), found });
                repaint.request_repaint();
                if failed {
                    break; // the model itself failed: the other pages would too
                }
            }
            progress.lock().unwrap().clear();
            let _ = tx.send(Batch { page_id: String::new(), target: Target::Page, use_: Use::default(), found: Err(String::new()) });
            repaint.request_repaint();
        });
        self.flash(format!("{} is looking at {n} page(s) in the background…", id.name()), ctx);
    }

    pub fn poll_model_masks(&mut self, ctx: &egui::Context) {
        while let Ok(b) = self.model_masks.rx.try_recv() {
            if b.page_id.is_empty() {
                self.model_masks.busy = self.model_masks.busy.saturating_sub(1);
                continue;
            }
            let found = match b.found {
                Ok(f) => f,
                Err(e) => {
                    self.models_ui.failed.insert(ZooId::HayaiSeg, e.clone());
                    self.error(format!("{}: {e}", ZooId::HayaiSeg.name()));
                    continue;
                }
            };
            self.model_masks.found.insert(b.page_id.clone(), found.clone());
            let Some(root) = self.store.as_ref().map(|s| s.root.clone()) else { continue };
            let Some(idx) = self.store.as_ref().and_then(|s| s.index_of(&b.page_id)) else { continue };
            let (target, use_) = (b.target, b.use_);
            let masks = use_.masks;
            let Some(out) = self.op_on(idx, move |p, cfg, user, now| apply(p, cfg, user, now, &root, &found, &target, &use_)) else { continue };
            for e in &out.errors {
                self.error(e.clone());
            }
            if masks {
                self.masks.show_all = true;
                let kept = if out.kept > 0 { format!(", {} kept as people made or checked them", out.kept) } else { String::new() };
                self.flash(format!("{} text mask(s) proposed{kept} — check them in the Mask tab or the Masks review pass (Ctrl+Z undoes)", out.masks), ctx);
            } else {
                self.flash(format!("{} proposed {} label(s) on {} (Ctrl+Z undoes)", ZooId::HayaiSeg.name(), out.added, b.page_id), ctx);
            }
        }
    }

    /// Stop a run over several pages after the current page.
    pub fn stop_model_masks(&mut self) {
        self.model_masks.cancel.store(true, Ordering::SeqCst);
    }
}
