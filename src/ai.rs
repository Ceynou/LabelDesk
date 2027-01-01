//! AI pre-annotation: a background worker that runs model adapters, and the rules that turn its
//! raw predictions into editable proposals without ever overwriting human work.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use unicode_segmentation::UnicodeSegmentation;

use crate::geom::{self, P};
use crate::ocr::{self, ModelRef, OcrAdapter};
use crate::schema::*;
use crate::util;
use crate::zoo::{self, ZooId};

#[derive(Clone, Debug)]
pub enum JobKind {
    Page,
    Region { min: P, max: P },
    /// Read one annotation again. `rectified`: flatten `quad` to `target_size` first.
    Recognize { annotation_id: String, quad: [P; 4], target_size: [u32; 2], rectified: bool },
    /// Read an already flattened picture (rectification preview).
    RecognizeImage { annotation_id: String, image: Arc<image::RgbaImage>, quad: [P; 4], target_size: [u32; 2] },
    /// AnimeText: text blocks of the page.
    Blocks,
    /// charspot on text blocks: lines with their characters inside each block.
    ReadBlocks { blocks: Vec<(String, [P; 4])> },
    /// charspot on one line: its characters (and its text when it has none).
    Characters { annotation_id: String, quad: [P; 4], target_size: [u32; 2], rectified: bool },
    /// A second, independent reading of lines another model read: (annotation, quad, size,
    /// flatten). One run for the whole page; where the readings differ the second one becomes
    /// an alternative.
    SecondReading { items: Vec<(String, [P; 4], [u32; 2], bool)> },
    /// The text check: each group is one text (a region's lines in reading order) as
    /// (annotation, its text, its quad). Needs no picture.
    TextCheck { groups: Vec<Vec<(String, String, [P; 4])>> },
}

/// The `config.task` of a second-reading run.
pub const SECOND_READING: &str = "second reading";
/// The `config.task` of a text-check run; `config.flags` holds the doubtful characters by
/// annotation id.
pub const TEXT_CHECK: &str = "text check";

impl JobKind {
    /// The model this job needs, when it is not PP-OCR.
    pub fn zoo_model(&self, reader: Reader) -> Option<ZooId> {
        match self {
            JobKind::Blocks => Some(ZooId::AnimeText),
            JobKind::TextCheck { .. } => Some(ZooId::ModernBertChar),
            JobKind::ReadBlocks { .. } | JobKind::Characters { .. } => Some(ZooId::Charspot),
            JobKind::Recognize { .. } | JobKind::RecognizeImage { .. } | JobKind::SecondReading { .. } if reader == Reader::Charspot => Some(ZooId::Charspot),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Job {
    pub page_id: String,
    pub image_path: PathBuf,
    pub image_sha256: String,
    pub kind: JobKind,
    pub pinned: Option<ModelRef>,
    pub user: String,
    /// Model choices of this computer (variants, where each model runs, runtime paths).
    pub zoo: zoo::Options,
    pub reader: Reader,
    /// Levels applied to the picture before the model reads it.
    pub levels: PictureLevels,
}

/// The job's picture, as the models see it (the project's levels applied).
fn job_image(job: &Job) -> Result<image::RgbaImage, String> {
    let mut img = crate::util::open_image(&job.image_path)?.to_rgba8();
    job.levels.apply(&mut img);
    Ok(img)
}

pub enum Event {
    /// `mask`: the text mask of the page (text mask runs).
    Done { page_id: String, run: InferenceRun, mask: Option<Arc<image::GrayImage>> },
    Failed { page_id: String, error: String },
    ModelReady(ModelRef),
    ZooReady(ZooId, ModelRef),
}

pub struct Worker {
    tx: Sender<Job>,
    pub rx: Receiver<Event>,
    pending: Arc<AtomicUsize>,
    cancel: Arc<AtomicBool>,
    pub current: Arc<Mutex<String>>,
}

/// Loaded models other than PP-OCR, kept between jobs while their options stay the same.
#[derive(Default)]
pub struct ZooCache {
    anime: Option<(zoo::Options, zoo::AnimeText)>,
    charspot: Option<(zoo::Options, zoo::Charspot)>,
    check: Option<(zoo::Options, crate::textcheck::TextChecker)>,
}

macro_rules! cached {
    ($slot:expr, $o:expr, $ty:ty, $id:expr, $ready:expr) => {{
        if $slot.as_ref().map(|(k, _)| k != $o).unwrap_or(true) {
            $slot = None;
            let m = <$ty>::load($o)?;
            $ready($id, m.model.clone());
            $slot = Some(($o.clone(), m));
        }
        &mut $slot.as_mut().unwrap().1
    }};
}

impl Worker {
    pub fn start(repaint: impl Fn() + Send + 'static) -> Self {
        let (tx, jobs) = channel::<Job>();
        let (etx, rx) = channel::<Event>();
        let pending = Arc::new(AtomicUsize::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let current = Arc::new(Mutex::new(String::new()));
        let (p2, c2, cur2) = (pending.clone(), cancel.clone(), current.clone());
        std::thread::Builder::new()
            .name("ocr-worker".into())
            .spawn(move || {
                let mut adapter: Option<Box<dyn OcrAdapter>> = None;
                let mut cache = ZooCache::default();
                while let Ok(job) = jobs.recv() {
                    if c2.load(Ordering::SeqCst) {
                        if p2.fetch_sub(1, Ordering::SeqCst) == 1 {
                            c2.store(false, Ordering::SeqCst);
                        }
                        continue;
                    }
                    *cur2.lock().unwrap() = job.page_id.clone();
                    ocr::set_ort_path(job.zoo.runtime().ort);
                    if job.kind.zoo_model(job.reader).is_some() {
                        let ready = |id: ZooId, m: ModelRef| {
                            let _ = etx.send(Event::ZooReady(id, m));
                        };
                        let ev = match run_zoo(&mut cache, &job, &ready) {
                            Ok((run, mask)) => Event::Done { page_id: job.page_id.clone(), run, mask },
                            Err(error) => Event::Failed { page_id: job.page_id.clone(), error },
                        };
                        let _ = etx.send(ev);
                    } else {
                        let need_load = match (&adapter, &job.pinned) {
                            (None, _) => true,
                            (Some(a), Some(p)) => a.model().artifacts != p.artifacts || a.model().revision != p.revision,
                            _ => false,
                        };
                        if need_load {
                            adapter = None;
                            match ocr::load_adapter(job.pinned.as_ref()) {
                                Ok(a) => {
                                    let _ = etx.send(Event::ModelReady(a.model().clone()));
                                    adapter = Some(a);
                                }
                                Err(e) => {
                                    let _ = etx.send(Event::Failed { page_id: job.page_id.clone(), error: e });
                                }
                            }
                        }
                        if let Some(a) = adapter.as_mut() {
                            a.tune(&job.zoo.tune);
                            let ev = match run_job(a.as_mut(), &job) {
                                Ok(run) => Event::Done { page_id: job.page_id.clone(), run, mask: None },
                                Err(error) => Event::Failed { page_id: job.page_id.clone(), error },
                            };
                            let _ = etx.send(ev);
                        }
                    }
                    cur2.lock().unwrap().clear();
                    p2.fetch_sub(1, Ordering::SeqCst);
                    repaint();
                }
            })
            .expect("worker thread");
        Worker { tx, rx, pending, cancel, current }
    }

    pub fn submit(&self, job: Job) {
        self.pending.fetch_add(1, Ordering::SeqCst);
        let _ = self.tx.send(job);
    }

    pub fn pending(&self) -> usize {
        self.pending.load(Ordering::SeqCst)
    }

    /// Drop queued jobs (the one running finishes).
    pub fn cancel(&self) {
        if self.pending() > 0 {
            self.cancel.store(true, Ordering::SeqCst);
        }
    }
}

/// Run a job synchronously (the worker uses this; tests call it directly).
pub fn run_job(a: &mut dyn OcrAdapter, job: &Job) -> Result<InferenceRun, String> {
    let mut config = a.config();
    let mut predictions = Vec::new();
    let scope;
    match &job.kind {
        JobKind::Page | JobKind::Region { .. } => {
            let img = job_image(job)?;
            let (offset, view) = match &job.kind {
                JobKind::Region { min, max } => {
                    scope = RunScope::Region { min: *min, max: *max };
                    let c = geom::crop(&img, *min, *max).ok_or("empty region")?;
                    ([min[0].floor().max(0.0), min[1].floor().max(0.0)], c)
                }
                _ => {
                    scope = RunScope::Page;
                    ([0.0, 0.0], img.clone())
                }
            };
            config.insert("rec_crop".into(), "axis-aligned bounding box of the detected quadrilateral".into());
            let dets = a.detect(&view)?;
            for (i, d) in dets.iter().enumerate() {
                let quad = d.quad.map(|p| [p[0] + offset[0], p[1] + offset[1]]);
                let (lo, hi) = geom::bounds(&quad);
                let rec = match geom::crop(&img, lo, hi) {
                    Some(c) => a.recognize(&c).ok(),
                    None => None,
                };
                predictions.push(Prediction {
                    index: i,
                    quad: quad.map(|p| [geom::r2(p[0]), geom::r2(p[1])]),
                    text: rec.as_ref().map(|r| r.text.clone()).unwrap_or_default(),
                    detection_score: Some((d.score * 1e4).round() / 1e4),
                    recognition_score: rec.map(|r| (r.score * 1e4).round() / 1e4),
                    ..Default::default()
                });
            }
        }
        JobKind::Recognize { annotation_id, quad, target_size, rectified } => {
            let img = job_image(job)?;
            let crop = annotation_crop(&img, quad, *target_size, *rectified)?;
            let transform = if *rectified { "rectified" } else { "axis_aligned_crop" };
            scope = RunScope::Annotation { annotation_id: annotation_id.clone(), transform: transform.into(), quad: *quad, target_size: *target_size };
            let r = a.recognize(&crop)?;
            predictions.push(prediction_single(*quad, r.text, r.score));
        }
        JobKind::RecognizeImage { annotation_id, image, quad, target_size } => {
            scope = RunScope::Annotation { annotation_id: annotation_id.clone(), transform: "rectified".into(), quad: *quad, target_size: *target_size };
            let r = a.recognize(image)?;
            predictions.push(prediction_single(*quad, r.text, r.score));
        }
        JobKind::SecondReading { items } => {
            let img = job_image(job)?;
            scope = RunScope::Page;
            config.insert("task".into(), SECOND_READING.into());
            for (i, (id, quad, size, rectified)) in items.iter().enumerate() {
                let Ok(crop) = annotation_crop(&img, quad, *size, *rectified) else { continue };
                let r = a.recognize(&crop)?;
                predictions.push(Prediction { index: i, annotation_id: Some(id.clone()), label: Some(SECOND_READING.into()), ..prediction_single(*quad, r.text, r.score) });
            }
        }
        _ => return Err("this job needs another model".into()),
    }
    Ok(InferenceRun { id: util::new_id("run"), at: util::now(), by: job.user.clone(), model: a.model().clone(), config, scope, image_sha256: job.image_sha256.clone(), predictions })
}

fn annotation_crop(img: &image::RgbaImage, quad: &[P; 4], target: [u32; 2], rectified: bool) -> Result<image::RgbaImage, String> {
    if rectified {
        geom::warp_quad(img, quad, target[0], target[1]).ok_or_else(|| "could not flatten".to_string())
    } else {
        let (lo, hi) = geom::bounds(quad);
        geom::crop(img, lo, hi).ok_or_else(|| "empty crop".to_string())
    }
}

fn prediction_single(quad: [P; 4], text: String, score: f64) -> Prediction {
    Prediction { index: 0, quad, text, recognition_score: Some((score * 1e4).round() / 1e4), status: PredictionStatus::Alternative, ..Default::default() }
}

/// The slant of a line from its characters' centres, in degrees, when it is clear (at least
/// three characters, 1° or more): the angle of a box frame that runs along it.
pub fn line_tilt(boxes: &[[f64; 4]], vertical: bool) -> Option<f64> {
    if boxes.len() < 3 {
        return None;
    }
    let pts: Vec<(f64, f64)> = boxes.iter().map(|b| {
        let (cx, cy) = ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
        if vertical { (cy, cx) } else { (cx, cy) }
    }).collect();
    // least squares: across = slope * along + c
    let n = pts.len() as f64;
    let (ma, mc) = (pts.iter().map(|p| p.0).sum::<f64>() / n, pts.iter().map(|p| p.1).sum::<f64>() / n);
    let var = pts.iter().map(|p| (p.0 - ma).powi(2)).sum::<f64>();
    if var < 1e-6 {
        return None;
    }
    let slope = pts.iter().map(|p| (p.0 - ma) * (p.1 - mc)).sum::<f64>() / var;
    let deg = if vertical { -slope.atan().to_degrees() } else { slope.atan().to_degrees() };
    (deg.abs() >= 1.0 && deg.abs() <= 30.0).then_some(deg)
}

pub fn box_quad(b: &[f64; 4]) -> [P; 4] {
    [[b[0], b[1]], [b[2], b[1]], [b[2], b[3]], [b[0], b[3]]].map(|p| [geom::r2(p[0]), geom::r2(p[1])])
}

pub fn r4(x: f64) -> f64 {
    (x * 1e4).round() / 1e4
}

/// Run a job that needs one of the zoo models. Returns the run and, for text masks, the mask.
pub fn run_zoo(cache: &mut ZooCache, job: &Job, ready: &dyn Fn(ZooId, ModelRef)) -> Result<(InferenceRun, Option<Arc<image::GrayImage>>), String> {
    let o = &job.zoo;
    if let JobKind::TextCheck { groups } = &job.kind {
        let name = |e: String| format!("{}: {e}", ZooId::ModernBertChar.name());
        let run = (|| {
            let m = cached!(cache.check, o, crate::textcheck::TextChecker, ZooId::ModernBertChar, ready);
            text_check(m, groups, job)
        })()
        .map_err(name)?;
        return Ok((run, None));
    }
    let img = job_image(job)?;
    let mut predictions = Vec::new();
    let mask = None;
    let (model, mut config, scope) = match &job.kind {
        JobKind::Blocks => {
            let m = cached!(cache.anime, o, zoo::AnimeText, ZooId::AnimeText, ready);
            for (i, f) in m.detect(&img)?.into_iter().enumerate() {
                predictions.push(Prediction { index: i, quad: box_quad(&f.bbox), detection_score: Some(r4(f.score)), level: Some(Level::Region), label: Some(f.label), ..Default::default() });
            }
            (m.model.clone(), m.config(), RunScope::Page)
        }
        JobKind::ReadBlocks { blocks } => {
            let m = cached!(cache.charspot, o, zoo::Charspot, ZooId::Charspot, ready);
            let mut i = 0usize;
            for (block_id, quad) in blocks {
                // an upright block is cut out; a turned or distorted one is flattened first and
                // what is found in it is mapped back through the same perspective
                let upright = crate::assist::is_upright_quad(quad);
                let (lo, hi) = geom::bounds(quad);
                let (crop, to_page): (image::RgbaImage, Box<dyn Fn(P) -> P>) = if upright {
                    let Some(crop) = geom::crop(&img, lo, hi) else { continue };
                    let off = [lo[0].floor().max(0.0), lo[1].floor().max(0.0)];
                    (crop, Box::new(move |p: P| [p[0] + off[0], p[1] + off[1]]))
                } else {
                    let q = if geom::quad_order_ok(quad) { *quad } else { geom::order_quad(*quad) };
                    let (w, h) = geom::proposed_size(&q);
                    let Some(flat) = geom::warp_quad(&img, &q, w, h) else { continue };
                    let (fw, fh) = (flat.width() as f64, flat.height() as f64);
                    let Some(hm) = geom::homography(&[[0.0, 0.0], [fw, 0.0], [fw, fh], [0.0, fh]], &q) else { continue };
                    (flat, Box::new(move |p: P| geom::apply_h(&hm, p)))
                };
                let map_box = |b: [f64; 4]| -> [P; 4] { [to_page([b[0], b[1]]), to_page([b[2], b[1]]), to_page([b[2], b[3]]), to_page([b[0], b[3]])].map(|p| [geom::r2(p[0]), geom::r2(p[1])]) };
                let chars = m.read(&crop)?;
                let (vertical, lines) = zoo::group_lines(&chars, m.line_gap);
                for (li, line) in lines.iter().enumerate() {
                    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
                    for &k in line {
                        let c = chars[k].bbox;
                        b = [b[0].min(c[0]), b[1].min(c[1]), b[2].max(c[2]), b[3].max(c[3])];
                    }
                    let lb = [b[0] - 1.0, b[1] - 1.0, b[2] + 1.0, b[3] + 1.0];
                    // a slanted line gets a box along it
                    let tilted = line_tilt(line.iter().map(|&k| chars[k].bbox).collect::<Vec<_>>().as_slice(), vertical).and_then(|deg| {
                        let pts: Vec<P> = line.iter().flat_map(|&k| map_box(chars[k].bbox)).collect();
                        crate::assist::oriented_box(&pts, deg, 1.0).and_then(|g| g.corners())
                    });
                    let text: String = line.iter().map(|&k| chars[k].text.as_str()).collect();
                    let score = line.iter().map(|&k| chars[k].score).sum::<f64>() / line.len() as f64;
                    let line_index = i;
                    predictions.push(Prediction {
                        index: i,
                        quad: tilted.map(|q| q.map(|p| [geom::r2(p[0]), geom::r2(p[1])])).unwrap_or_else(|| map_box(lb)),
                        text,
                        recognition_score: Some(r4(score)),
                        level: Some(Level::Line),
                        label: Some(format!("line {} of block, {}", li + 1, if vertical { "vertical" } else { "horizontal" })),
                        parent_id: Some(block_id.clone()),
                        ..Default::default()
                    });
                    i += 1;
                    for &k in line {
                        let c = &chars[k];
                        predictions.push(Prediction { index: i, quad: map_box(c.bbox), text: c.text.clone(), detection_score: Some(r4(c.score)), level: Some(Level::Char), parent: Some(line_index), ..Default::default() });
                        i += 1;
                    }
                }
            }
            let c = m.config();
            (m.model.clone(), c, RunScope::Page)
        }
        JobKind::Characters { annotation_id, quad, target_size, rectified } => {
            let m = cached!(cache.charspot, o, zoo::Charspot, ZooId::Charspot, ready);
            let crop = annotation_crop(&img, quad, *target_size, *rectified)?;
            let (cw, ch) = crop.dimensions();
            let (lo, _) = geom::bounds(quad);
            let to_page: Box<dyn Fn(P) -> P> = if *rectified {
                let rect = [[0.0, 0.0], [cw as f64, 0.0], [cw as f64, ch as f64], [0.0, ch as f64]];
                let h = geom::homography(&rect, quad).ok_or("could not map the line")?;
                Box::new(move |p| geom::apply_h(&h, p))
            } else {
                let off = [lo[0].floor().max(0.0), lo[1].floor().max(0.0)];
                Box::new(move |p| [p[0] + off[0], p[1] + off[1]])
            };
            for (i, c) in m.read(&crop)?.into_iter().enumerate() {
                let b = c.bbox;
                let q = [to_page([b[0], b[1]]), to_page([b[2], b[1]]), to_page([b[2], b[3]]), to_page([b[0], b[3]])].map(|p| [geom::r2(p[0]), geom::r2(p[1])]);
                predictions.push(Prediction { index: i, quad: q, text: c.text, detection_score: Some(r4(c.score)), level: Some(Level::Char), parent_id: Some(annotation_id.clone()), ..Default::default() });
            }
            let transform = if *rectified { "rectified" } else { "axis_aligned_crop" };
            (m.model.clone(), m.config(), RunScope::Annotation { annotation_id: annotation_id.clone(), transform: transform.into(), quad: *quad, target_size: *target_size })
        }
        JobKind::Recognize { annotation_id, quad, target_size, rectified } => {
            let m = cached!(cache.charspot, o, zoo::Charspot, ZooId::Charspot, ready);
            let crop = annotation_crop(&img, quad, *target_size, *rectified)?;
            let chars = m.read(&crop)?;
            let text: String = chars.iter().map(|c| c.text.as_str()).collect();
            let score = if chars.is_empty() { 0.0 } else { chars.iter().map(|c| c.score).sum::<f64>() / chars.len() as f64 };
            predictions.push(prediction_single(*quad, text, score));
            let transform = if *rectified { "rectified" } else { "axis_aligned_crop" };
            (m.model.clone(), m.config(), RunScope::Annotation { annotation_id: annotation_id.clone(), transform: transform.into(), quad: *quad, target_size: *target_size })
        }
        JobKind::RecognizeImage { annotation_id, image, quad, target_size } => {
            let m = cached!(cache.charspot, o, zoo::Charspot, ZooId::Charspot, ready);
            let chars = m.read(image)?;
            let text: String = chars.iter().map(|c| c.text.as_str()).collect();
            let score = if chars.is_empty() { 0.0 } else { chars.iter().map(|c| c.score).sum::<f64>() / chars.len() as f64 };
            predictions.push(prediction_single(*quad, text, score));
            (m.model.clone(), m.config(), RunScope::Annotation { annotation_id: annotation_id.clone(), transform: "rectified".into(), quad: *quad, target_size: *target_size })
        }
        JobKind::SecondReading { items } => {
            let m = cached!(cache.charspot, o, zoo::Charspot, ZooId::Charspot, ready);
            for (i, (id, quad, size, rectified)) in items.iter().enumerate() {
                let Ok(crop) = annotation_crop(&img, quad, *size, *rectified) else { continue };
                let chars = m.read(&crop)?;
                let text: String = chars.iter().map(|c| c.text.as_str()).collect();
                let score = if chars.is_empty() { 0.0 } else { chars.iter().map(|c| c.score).sum::<f64>() / chars.len() as f64 };
                predictions.push(Prediction { index: i, annotation_id: Some(id.clone()), label: Some(SECOND_READING.into()), ..prediction_single(*quad, text, score) });
            }
            let mut c = m.config();
            c.insert("task".into(), SECOND_READING.into());
            (m.model.clone(), c, RunScope::Page)
        }
        JobKind::Page | JobKind::Region { .. } => return Err("this job runs with PP-OCR".into()),
        JobKind::TextCheck { .. } => unreachable!("handled above"),
    };
    config.insert("runtime".into(), model.runtime.clone().into());
    let run = InferenceRun { id: util::new_id("run"), at: util::now(), by: job.user.clone(), model, config, scope, image_sha256: job.image_sha256.clone(), predictions };
    Ok((run, mask))
}

/// Check the texts of a page: one prediction per line (its checked text), the doubtful
/// characters in `config.flags`.
pub fn text_check(m: &mut crate::textcheck::TextChecker, groups: &[Vec<(String, String, [P; 4])>], job: &Job) -> Result<InferenceRun, String> {
    let mut predictions = Vec::new();
    let mut flags = serde_json::Map::new();
    for g in groups {
        let texts: Vec<&str> = g.iter().map(|x| x.1.as_str()).collect();
        let checked = m.check(&texts)?;
        for ((id, _, quad), c) in g.iter().zip(checked) {
            let reason = if c.flags.is_empty() {
                "plausible".to_string()
            } else {
                c.flags.iter().map(|f| match &f.suggest {
                    Some(x) => format!("“{}” → “{x}”", f.found),
                    None => format!("“{}”", f.found),
                }).collect::<Vec<_>>().join(", ")
            };
            let low = c.flags.iter().map(|f| f.p_found).fold(f64::NAN, f64::min);
            if !c.flags.is_empty() {
                flags.insert(id.clone(), serde_json::to_value(&c.flags).unwrap_or_default());
            }
            predictions.push(Prediction {
                index: predictions.len(),
                quad: *quad,
                text: c.text,
                recognition_score: low.is_finite().then_some(low),
                status: PredictionStatus::Proposed,
                annotation_id: Some(id.clone()),
                label: Some(TEXT_CHECK.into()),
                reason,
                ..Default::default()
            });
        }
    }
    let mut config = m.config();
    config.insert("task".into(), TEXT_CHECK.into());
    config.insert("flags".into(), serde_json::Value::Object(flags));
    config.insert("runtime".into(), m.model.runtime.clone().into());
    Ok(InferenceRun { id: util::new_id("run"), at: util::now(), by: job.user.clone(), model: m.model.clone(), config, scope: RunScope::Page, image_sha256: job.image_sha256.clone(), predictions })
}

pub fn ai_author(m: &ModelRef) -> String {
    format!("ai:{}@{}", m.name, m.version)
}

/// Overlap measure that also catches a small box inside a big one.
fn overlap(a: (P, P), b: (P, P)) -> f64 {
    let ix = (a.1[0].min(b.1[0]) - a.0[0].max(b.0[0])).max(0.0);
    let iy = (a.1[1].min(b.1[1]) - a.0[1].max(b.0[1])).max(0.0);
    let inter = ix * iy;
    let area = |r: (P, P)| ((r.1[0] - r.0[0]) * (r.1[1] - r.0[1])).max(1e-9);
    (inter / area(a).min(area(b))).max(geom::iou(a, b))
}

pub struct Applied {
    pub added: usize,
    pub skipped: usize,
    pub alternatives: usize,
}

/// Levels an existing annotation must be at for a new proposal at `level` to count as a duplicate.
fn clashes_with(level: Level, other: Level) -> bool {
    match level {
        // PP-OCR lines (schema 1.2) also stop at existing regions
        Level::Line => matches!(other, Level::Line | Level::Word),
        l => l == other,
    }
}

/// Levels that can hold an annotation at `level`, innermost first.
fn parent_levels(level: Level) -> &'static [Level] {
    match level {
        Level::Panel => &[],
        Level::Container => &[Level::Panel],
        Level::Region => &[Level::Container, Level::Panel],
        _ => &[Level::Region, Level::Container, Level::Panel],
    }
}

/// Turn a finished run into proposals. Existing annotations are never replaced: overlapping
/// predictions are kept in the run as `skipped_overlap`, re-read text becomes an alternative.
pub fn apply_run(page: &mut PageFile, mut run: InferenceRun, cfg: &ProjectConfig) -> Applied {
    let mut res = Applied { added: 0, skipped: 0, alternatives: 0 };
    let author = ai_author(&run.model);
    let now = run.at.clone();
    if let RunScope::Annotation { annotation_id, .. } = &run.scope {
        if run.predictions.iter().all(|p| p.level.is_none()) {
            let id = annotation_id.clone();
            if let (Some(p), Some(a)) = (run.predictions.get_mut(0), page.annotations.iter_mut().find(|a| a.id == id)) {
                p.annotation_id = Some(id.clone());
                refresh_own_reading(a, &p.text, &run.model.name, &author, &now, &run.id);
                res.alternatives += propose_text(a, &p.text, &author, &now, &run.id, cfg, &p.quad);
                if res.alternatives == 0 && !p.text.is_empty() {
                    p.status = PredictionStatus::Proposed;
                }
            }
            page.inference_runs.push(run);
            return res;
        }
    }
    if run.config.get("task").and_then(|t| t.as_str()) == Some(TEXT_CHECK) {
        // only remembered: the audit shows the doubtful characters, nothing is changed
        page.inference_runs.push(run);
        return res;
    }
    if run.config.get("task").and_then(|t| t.as_str()) == Some(SECOND_READING) {
        // each reading goes to its own line: where it differs it becomes an alternative
        for p in run.predictions.iter_mut() {
            let Some(a) = p.annotation_id.as_ref().and_then(|id| page.annotations.iter_mut().find(|a| &a.id == id)) else { continue };
            if crate::assist::same_reading(&p.text, a.text()) {
                p.status = PredictionStatus::Proposed;
                p.reason = "agrees".into();
            } else {
                res.alternatives += propose_text(a, &p.text, &author, &now, &run.id, cfg, &p.quad);
            }
        }
        page.inference_runs.push(run);
        return res;
    }
    fit_line_text(page, &mut run, &author, &now, cfg, &mut res);
    let mut made: Vec<Option<String>> = vec![None; run.predictions.len()];
    for i in 0..run.predictions.len() {
        let p = run.predictions[i].clone();
        let level = p.level.unwrap_or(Level::Line);
        let b = match &p.polygon {
            Some(poly) => {
                let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
                for q in poly {
                    lo = [lo[0].min(q[0]), lo[1].min(q[1])];
                    hi = [hi[0].max(q[0]), hi[1].max(q[1])];
                }
                (lo, hi)
            }
            None => geom::bounds(&p.quad),
        };
        let parent = match (p.parent, &p.parent_id) {
            (Some(k), _) => match made.get(k).cloned().flatten() {
                Some(id) => Some(id),
                None => {
                    let pr = &mut run.predictions[i];
                    pr.status = PredictionStatus::SkippedOverlap;
                    pr.reason = "the line it belongs to was not added".into();
                    res.skipped += 1;
                    continue;
                }
            },
            (None, Some(id)) if page.get(id).is_some() => Some(id.clone()),
            _ => None,
        };
        let clash = page.annotations.iter().any(|a| {
            let same_family = level != Level::Char || a.parent == parent;
            // what this very run added only blocks a true duplicate (a stray small box of the
            // same run lying inside a line must not drop that line)
            let ours = a.provenance.ai.as_ref().is_some_and(|x| x.run_id == run.id);
            let o = if ours { geom::iou(a.geometry.bounds(), b) } else { overlap(a.geometry.bounds(), b) };
            same_family && (clashes_with(level, a.level) || (p.level.is_none() && a.level == Level::Region)) && o > 0.5
        });
        if clash {
            let pr = &mut run.predictions[i];
            pr.status = PredictionStatus::SkippedOverlap;
            res.skipped += 1;
            continue;
        }
        let id = util::new_id("a");
        let geometry = match &p.polygon {
            Some(poly) if poly.len() >= 3 => Geometry::Polygon { points: poly.clone() },
            _ => Geometry::Quad { points: p.quad },
        };
        let mut a = Annotation::new(id.clone(), level, &page.page_id, crate::assist::normalize_shape(geometry), &author, &now);
        let mut fields: std::collections::BTreeMap<String, FieldState> = [("geometry".to_string(), FieldState::Proposed)].into_iter().collect();
        if level.is_text() && (!p.text.is_empty() || p.level.is_none()) {
            let mut t = default_transcription(cfg, &p.quad);
            if level == Level::Char {
                if let Some(t0) = parent.as_ref().and_then(|pid| page.get(pid)).and_then(|l| l.transcription.clone()) {
                    t.writing_mode = t0.writing_mode;
                    t.direction = t0.direction;
                    t.language = t0.language.clone();
                    t.script = t0.script.clone();
                }
            }
            t.text = p.text.clone();
            a.transcription = Some(t);
            fields.insert("transcription".into(), FieldState::Proposed);
        }
        if let Some(c) = &p.class {
            a.classes.insert(c.clone());
            fields.insert("classes".into(), FieldState::Proposed);
        }
        a.provenance = Provenance {
            origin: Origin::Ai,
            ai: Some(AiOrigin {
                run_id: run.id.clone(),
                prediction: p.index,
                model: run.model.name.clone(),
                model_version: run.model.version.clone(),
                model_revision: run.model.revision.clone(),
                detection_score: p.detection_score,
                recognition_score: p.recognition_score,
            }),
            fields,
            heuristic: None,
        };
        a.review.state = if cfg.state_enabled(ReviewState::AiProposed) { ReviewState::AiProposed } else { ReviewState::Draft };
        // put it inside the given parent, or the smallest container that holds its centre
        let c = [(b.0[0] + b.1[0]) / 2.0, (b.0[1] + b.1[1]) / 2.0];
        a.parent = parent.clone().or_else(|| {
            let lv = parent_levels(level);
            page.annotations.iter().filter(|x| lv.contains(&x.level) && x.geometry.contains(c, 0.0)).min_by(|x, y| x.geometry.area().total_cmp(&y.geometry.area())).map(|x| x.id.clone())
        });
        if level == Level::Char || p.parent_id.is_some() && level == Level::Line {
            // the model read them in this order
            let n = page.annotations.iter().filter(|x| crate::assist::same_sequence(x, &a) && x.reading_order.is_some()).count();
            a.reading_order = Some(n as u32 + 1);
            a.reading = Some(ReadingInfo { source: Some(OrderSource::Suggested), ..Default::default() });
            a.provenance.fields.insert("reading_order".into(), FieldState::Inferred);
        }
        run.predictions[i].annotation_id = Some(id.clone());
        made[i] = Some(id);
        page.annotations.push(a);
        res.added += 1;
    }
    page.inference_runs.push(run);
    res
}

/// The same model reading a line again (after its box was fixed) replaces its own earlier
/// reading, as long as nobody edited or approved it; the earlier reading stays as an alternative.
fn refresh_own_reading(a: &mut Annotation, text: &str, model: &str, author: &str, now: &str, run_id: &str) {
    let own = a.provenance.ai.as_ref().is_some_and(|x| x.model == model);
    let untouched = matches!(a.provenance.fields.get("transcription"), Some(FieldState::Proposed));
    let approved = a.review.approvals.iter().any(|x| x.invalidated.is_none()) || a.review.gold.is_some();
    if !own || !untouched || approved || text.is_empty() || a.text() == text {
        return;
    }
    let Some(t) = a.transcription.as_mut() else { return };
    let old = std::mem::replace(&mut t.text, text.to_string());
    if !old.is_empty() && !t.alternatives.iter().any(|x| x.text == old) {
        t.alternatives.push(Alternative { text: old, by: author.into(), at: now.into(), note: format!("earlier reading, replaced by run {run_id}") });
    }
    t.alternatives.retain(|x| x.text != text);
    a.modified = Stamp { by: author.into(), at: now.into() };
    a.revision += 1;
}

/// Fill an empty transcription with `text` as a proposal, or offer it as an alternative.
/// Returns 1 when it became an alternative.
fn propose_text(a: &mut Annotation, text: &str, author: &str, now: &str, run_id: &str, cfg: &ProjectConfig, quad: &[P; 4]) -> usize {
    let empty = a.text().trim().is_empty();
    let approved = a.review.approvals.iter().any(|x| x.invalidated.is_none()) || a.review.gold.is_some();
    if empty && !approved && !text.is_empty() {
        let t = a.transcription.get_or_insert_with(|| default_transcription(cfg, quad));
        t.text = text.to_string();
        a.provenance.fields.insert("transcription".into(), FieldState::Proposed);
        a.modified = Stamp { by: author.into(), at: now.into() };
        a.revision += 1;
        0
    } else if !text.is_empty() && a.text() != text {
        let t = a.transcription.get_or_insert_with(|| default_transcription(cfg, quad));
        if !t.alternatives.iter().any(|x| x.text == text) {
            t.alternatives.push(Alternative { text: text.to_string(), by: author.into(), at: now.into(), note: format!("run {run_id}") });
        }
        1
    } else {
        0
    }
}

/// Characters found for an existing line: when the line already has text with as many
/// characters, the boxes keep the person's characters; an empty line gets the model's reading;
/// a different reading becomes an alternative. Untouched heuristic boxes of the line make way.
fn fit_line_text(page: &mut PageFile, run: &mut InferenceRun, author: &str, now: &str, cfg: &ProjectConfig, res: &mut Applied) {
    let RunScope::Annotation { annotation_id, .. } = &run.scope else { return };
    let id = annotation_id.clone();
    let idx: Vec<usize> = (0..run.predictions.len()).filter(|&i| run.predictions[i].level == Some(Level::Char) && run.predictions[i].parent_id.as_deref() == Some(id.as_str())).collect();
    if idx.is_empty() {
        return;
    }
    // the line's character boxes nobody touched make way for the new ones
    let untouched_ai = |c: &Annotation| c.provenance.origin == Origin::Ai && c.review.state == ReviewState::AiProposed && matches!(c.provenance.fields.get("geometry"), Some(FieldState::Proposed) | None);
    page.annotations.retain(|c| !(c.level == Level::Char && c.parent.as_deref() == Some(id.as_str()) && (crate::assist::untouched_proposal(c) || untouched_ai(c))));
    let model_text: String = idx.iter().map(|&i| run.predictions[i].text.as_str()).collect();
    let Some(line) = page.annotations.iter_mut().find(|a| a.id == id) else { return };
    refresh_own_reading(line, &model_text, &run.model.name, author, now, &run.id);
    let own: Vec<String> = line.text().graphemes(true).filter(|g| !g.trim().is_empty()).map(|s| s.to_string()).collect();
    if !own.is_empty() && own.len() == idx.len() {
        for (k, &i) in idx.iter().enumerate() {
            if run.predictions[i].text != own[k] {
                run.predictions[i].reason = format!("the model read “{}”; the line's own character is kept", run.predictions[i].text);
                run.predictions[i].text = own[k].clone();
            }
        }
        if model_text != own.concat() {
            res.alternatives += propose_text(line, &model_text, author, now, &run.id, cfg, &run.predictions[idx[0]].quad);
        }
    } else {
        let q = line.geometry.corners().unwrap_or(run.predictions[idx[0]].quad);
        res.alternatives += propose_text(line, &model_text, author, now, &run.id, cfg, &q);
    }
}

fn default_transcription(cfg: &ProjectConfig, quad: &[P; 4]) -> Transcription {
    let w = (geom::dist(quad[0], quad[1]) + geom::dist(quad[3], quad[2])) / 2.0;
    let h = (geom::dist(quad[0], quad[3]) + geom::dist(quad[1], quad[2])) / 2.0;
    let vertical = h > w * 1.2;
    Transcription {
        language: (!cfg.default_language.is_empty()).then(|| cfg.default_language.clone()),
        script: (!cfg.default_script.is_empty()).then(|| cfg.default_script.clone()),
        writing_mode: if vertical { WritingMode::VerticalRl } else { WritingMode::HorizontalTb },
        direction: if vertical { Direction::Ttb } else if cfg.default_direction == Direction::Rtl { Direction::Rtl } else { Direction::Ltr },
        ..Default::default()
    }
}

/// Attach a page's text mask to its text annotations: each line and region without an ink mask
/// gets the part of the mask inside its box, as a proposal. Returns (annotation id, PNG bytes,
/// offset, size) for the files to write, and updates the annotations' mask references.
pub fn attach_ink(page: &mut PageFile, mask: &image::GrayImage, run_id: &str) -> Vec<(String, Vec<u8>)> {
    let mut files = Vec::new();
    for a in page.annotations.iter_mut() {
        if !matches!(a.level, Level::Line | Level::Region | Level::Word) || a.masks.iter().any(|m| m.role == "ink") {
            continue;
        }
        let (lo, hi) = a.geometry.bounds();
        let Some(b) = zoo::ink_bounds(mask, lo, hi) else { continue };
        let (w, h) = (b[2] - b[0], b[3] - b[1]);
        let part = image::imageops::crop_imm(mask, b[0], b[1], w, h).to_image();
        // keep only ink inside the annotation's own shape
        let part = image::GrayImage::from_fn(w, h, |x, y| {
            let p = [(b[0] + x) as f64 + 0.5, (b[1] + y) as f64 + 0.5];
            if a.geometry.contains(p, 0.5) { *part.get_pixel(x, y) } else { image::Luma([0]) }
        });
        let mut png = Vec::new();
        if image::DynamicImage::ImageLuma8(part).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).is_err() {
            continue;
        }
        let path = format!("masks/{}-ink.png", a.id);
        let sha = {
            use sha2::Digest;
            format!("{:x}", sha2::Sha256::digest(&png))
        };
        a.masks.push(MaskRef { role: "ink".into(), path: path.clone(), sha256: sha, offset: [b[0], b[1]], size: [w, h] });
        a.provenance.fields.insert("masks".into(), FieldState::Proposed);
        let _ = run_id;
        files.push((path, png));
    }
    files
}

/// Character error rate between two strings, counted in grapheme clusters.
pub fn cer(reference: &str, hypothesis: &str) -> f64 {
    let r: Vec<&str> = reference.graphemes(true).collect();
    let h: Vec<&str> = hypothesis.graphemes(true).collect();
    if r.is_empty() {
        return if h.is_empty() { 0.0 } else { 1.0 };
    }
    let mut prev: Vec<usize> = (0..=h.len()).collect();
    for i in 1..=r.len() {
        let mut cur = vec![i; h.len() + 1];
        for j in 1..=h.len() {
            let sub = prev[j - 1] + usize::from(r[i - 1] != h[j - 1]);
            cur[j] = sub.min(prev[j] + 1).min(cur[j - 1] + 1);
        }
        prev = cur;
    }
    prev[h.len()] as f64 / r.len() as f64
}
