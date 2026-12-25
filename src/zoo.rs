//! The models beyond PP-OCR: where their files are, and how their pictures go in and their
//! answers come out.
//!
//! | Model | Does | Runs from |
//! |---|---|---|
//! | deepghs/AnimeText_yolo | text blocks | its ONNX files; ncnn after conversion |
//! | muscgab/manga-ocr-charspot-base | reads a text region crop: every character with its box and score, in reading order (lines follow from the boxes) | its ONNX file (processor only; `model.onnx` or `model_fast.onnx`) |
//! | mayocream/koharu-text-sam-ts-l | which pixels are text | ONNX made by the converter; ncnn after conversion |
//! | JustANormalTinkerer/hayai-yolo26m-segmentation-better | text, sound effects, balloons and panels, each with its pixel mask (instance masks) | its ONNX file; ncnn after conversion |
//! | muscgab/modernbert-large-japanese-manga-char | checks transcriptions (text only, see `textcheck`) | ONNX made by the converter (processor) |
//!
//! Every adapter only *proposes*: its output becomes predictions in an inference run, which
//! `ai::apply_run` turns into proposals people review.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::engine::{Backend, Engine, ModelFiles, RuntimePaths, Tensor};
use crate::geom::P;
use crate::ocr::{Artifact, ModelRef};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZooId {
    AnimeText,
    Charspot,
    KoharuTextMask,
    HayaiSeg,
    HayaiSegL,
    BiRefNet,
    ModernBertChar,
}

impl ZooId {
    pub const ALL: [ZooId; 7] = [ZooId::AnimeText, ZooId::Charspot, ZooId::HayaiSegL, ZooId::HayaiSeg, ZooId::BiRefNet, ZooId::KoharuTextMask, ZooId::ModernBertChar];
    /// One of the two Hayai segmentation models.
    pub fn is_hayai(self) -> bool {
        matches!(self, ZooId::HayaiSeg | ZooId::HayaiSegL)
    }
    /// Folder of the model's files inside its repository snapshot.
    pub fn subdir(self) -> &'static str {
        ""
    }
    pub fn key(self) -> &'static str {
        match self {
            ZooId::AnimeText => "animetext_yolo",
            ZooId::Charspot => "manga_ocr_charspot_base",
            ZooId::KoharuTextMask => "koharu_text_sam_ts_l",
            ZooId::HayaiSeg => "hayai_yolo26m_seg_better",
            ZooId::HayaiSegL => "hayai_yolo26l_seg",
            ZooId::BiRefNet => "manga_text_mask_birefnet",
            ZooId::ModernBertChar => "modernbert_large_japanese_manga_char",
        }
    }
    pub fn repo(self) -> &'static str {
        match self {
            ZooId::AnimeText => "deepghs/AnimeText_yolo",
            ZooId::Charspot => "muscgab/manga-ocr-charspot-base",
            ZooId::KoharuTextMask => "mayocream/koharu-text-sam-ts-l",
            ZooId::HayaiSeg => "JustANormalTinkerer/hayai-yolo26m-segmentation-better",
            ZooId::HayaiSegL => "JustANormalTinkerer/hayai-yolo26l-segmentation",
            ZooId::BiRefNet => "muscgab/manga-text-mask-birefnet",
            ZooId::ModernBertChar => "muscgab/modernbert-large-japanese-manga-char",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            ZooId::AnimeText => "AnimeText YOLO",
            ZooId::Charspot => "Manga OCR charspot (base)",
            ZooId::KoharuTextMask => "Koharu text masks (SAM-TS-L)",
            ZooId::HayaiSeg => "Hayai segmentation (YOLO26m)",
            ZooId::HayaiSegL => "Hayai segmentation (YOLO26l)",
            ZooId::BiRefNet => "Text masks (BiRefNet, glyph)",
            ZooId::ModernBertChar => "Text check (ModernBERT, Japanese manga characters)",
        }
    }
    pub fn does(self) -> &'static str {
        match self {
            ZooId::AnimeText => "Finds text blocks on a page.",
            ZooId::Charspot => "Reads each text region: its lines, every character with its own box and score, in reading order. Japanese. The main reader.",
            ZooId::KoharuTextMask => "Marks which pixels of a page are text (masks for occlusion, ink and cleaning).",
            ZooId::HayaiSeg => "Finds panels, balloons, text regions and sound effects on a page. Medium size, trained on real and synthetic pages (24k).",
            ZooId::HayaiSegL => "Finds panels, balloons, text regions and sound effects on a page. Large size (28M parameters), trained on Manga109-s; better boxes on its own benchmark, a bit slower.",
            ZooId::BiRefNet => "Marks the text pixels of each text label, looking at a picture of the text boxes alone (everything else white): the instance masks, done last.",
            ZooId::ModernBertChar => "Optional: checks transcriptions without looking at the picture. A language model trained on manga dialogue points out characters that look wrong in their sentence and suggests what it would put there. Japanese.",
        }
    }
    pub fn license(self) -> &'static str {
        match self {
            ZooId::AnimeText => "GPL-3.0",
            ZooId::Charspot => "Apache-2.0",
            ZooId::KoharuTextMask => "Apache-2.0",
            ZooId::HayaiSeg => "other (model card); exported with Ultralytics, AGPL-3.0",
            ZooId::HayaiSegL => "AGPL-3.0 (model card)",
            ZooId::BiRefNet => "DINOv3 licence (see its LICENSE.md)",
            ZooId::ModernBertChar => "Apache-2.0",
        }
    }
    pub fn capabilities(self) -> &'static [crate::models::Capability] {
        use crate::models::Capability as C;
        match self {
            ZooId::AnimeText => &[C::RegionDetection],
            ZooId::Charspot => &[C::CharDetection, C::Recognition, C::LineDetection],
            ZooId::KoharuTextMask => &[C::TextMask],
            ZooId::HayaiSeg | ZooId::HayaiSegL => &[C::RegionDetection, C::ContainerDetection, C::PanelDetection],
            ZooId::BiRefNet => &[C::TextMask],
            ZooId::ModernBertChar => &[C::TextCheck],
        }
    }
    /// Comes as PyTorch weights only: needs the converter before it can run.
    pub fn needs_export(self) -> bool {
        matches!(self, ZooId::KoharuTextMask | ZooId::ModernBertChar | ZooId::BiRefNet)
    }
    /// ncnn can run it after conversion (charspot keeps box decoding and reading order inside
    /// its ONNX graph, which ncnn can't express).
    pub fn ncnn_possible(self) -> bool {
        !matches!(self, ZooId::Charspot | ZooId::ModernBertChar | ZooId::BiRefNet)
    }
    /// Why ncnn can't run it.
    pub fn ncnn_note(self) -> &'static str {
        match self {
            ZooId::ModernBertChar => "ncnn: not needed (it reads text, not pictures); it runs on the processor, under a second per balloon",
            ZooId::BiRefNet => "ncnn: not offered; it runs on the processor, about a second per text label",
            _ => "ncnn: not possible for this model (decoding is inside its graph); it is fast on the processor",
        }
    }
    /// Input size the ncnn version is converted for.
    pub fn ncnn_input(self, _o: &Options) -> u32 {
        match self {
            ZooId::AnimeText => 640,
            ZooId::HayaiSeg | ZooId::HayaiSegL => HAYAI_SIDE,
            _ => 1024,
        }
    }
    /// Rough memory to run once, in MB (for warnings).
    pub fn memory_mb(self, _o: &Options) -> u64 {
        match self {
            ZooId::AnimeText => 600,
            ZooId::Charspot => 700,
            ZooId::KoharuTextMask => 3600,
            ZooId::HayaiSeg => 1200,
            ZooId::HayaiSegL => 2000,
            ZooId::BiRefNet => 1600,
            ZooId::ModernBertChar => 2200,
        }
    }
}

/// charspot's ONNX files (`config.json` → `onnx_variants`).
pub const CHARSPOT_VARIANTS: [(&str, &str, &str); 2] = [
    ("fp32", "model.onnx", "standard: most accurate"),
    ("fast", "model_fast.onnx", "fast: about 1.5× faster on processors without VNNI, slightly less accurate on hard text"),
];

pub const ANIME_VARIANTS: [(&str, &str); 5] = [
    ("n", "nano: fastest, F1 0.86"),
    ("s", "small: F1 0.88"),
    ("m", "medium: F1 0.89"),
    ("l", "large: F1 0.89"),
    ("x", "extra large: slowest, F1 0.90"),
];

/// Per-computer model choices (kept in the app settings, recorded in every run).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Options {
    #[serde(default = "default_variant")]
    pub anime_variant: String,
    /// Where each model runs (missing: the processor with ONNX Runtime).
    #[serde(default, deserialize_with = "lenient_backends")]
    pub backends: BTreeMap<ZooId, Backend>,
    /// Graphics card used by ncnn.
    #[serde(default)]
    pub gpu: usize,
    /// Explicit library paths; empty means "find them".
    #[serde(default)]
    pub ort_path: String,
    #[serde(default)]
    pub ncnn_path: String,
    /// Score above which AnimeText's blocks are proposed (empty: the model's own F1 threshold).
    #[serde(default)]
    pub anime_threshold: Option<f32>,
    /// Score above which Hayai's instances are kept.
    #[serde(default = "default_hayai")]
    pub hayai_threshold: f32,
    /// Python virtual environment used to convert PyTorch models (created there if missing).
    #[serde(default = "default_venv")]
    pub python_venv: String,
    /// Which of charspot's ONNX files runs (`fp32` or `fast`).
    #[serde(default = "default_charspot")]
    pub charspot_variant: String,
    /// The advanced settings of each model (Models window → Advanced settings).
    #[serde(default)]
    pub tune: Tuning,
}

/// Advanced settings of the models. Every run records the values it used.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Tuning {
    /// AnimeText: boxes overlapping more than this (IoU) are merged by non-maximum suppression.
    pub anime_iou: f64,
    /// Hayai: overlap above which boxes of one class are merged.
    pub hayai_iou: f64,
    /// Hayai: a score threshold per class (`panel`, `bubble`, `text`, `onomatopoeia`); missing
    /// classes use the general threshold.
    pub hayai_class: BTreeMap<String, f32>,
    /// Hayai: probability above which a pixel belongs to an instance's mask.
    pub hayai_mask: f32,
    /// Hayai: at most this many instances per page.
    pub hayai_max: usize,
    /// charspot: characters scored below this are dropped.
    pub charspot_min_score: f64,
    /// charspot: a new line starts where the next character jumps sideways by more than this
    /// share of a character.
    pub charspot_line_gap: f64,
    /// PP-OCR: use its language model to correct kana readings.
    pub ppocr_lm: bool,
    /// PP-OCR: weight of the language model.
    pub ppocr_lm_weight: f64,
    /// PP-OCR: readings kept at each step of the beam search.
    pub ppocr_beam: usize,
    /// Koharu text masks: probability above which a pixel is text.
    pub textmask_threshold: f32,
    /// BiRefNet text masks: probability above which a pixel is text.
    pub birefnet_threshold: f32,
    /// Text check: a character is doubtful below this likelihood (hidden) ...
    pub check_doubt: f64,
    /// ... when a letter is at least this many times as likely.
    pub check_ratio: f64,
    /// Text check: characters looked at closely from this replaced-token score ...
    pub check_rtd: f64,
    /// ... or below this likelihood unhidden.
    pub check_keep: f64,
}

impl Default for Tuning {
    fn default() -> Self {
        Tuning {
            anime_iou: 0.6,
            hayai_iou: 0.7,
            hayai_class: BTreeMap::new(),
            hayai_mask: 0.5,
            hayai_max: 300,
            charspot_min_score: 0.0,
            charspot_line_gap: 0.6,
            ppocr_lm: true,
            ppocr_lm_weight: 0.35,
            ppocr_beam: 10,
            textmask_threshold: 0.5,
            birefnet_threshold: 0.5,
            check_doubt: crate::textcheck::DOUBT_BELOW,
            check_ratio: crate::textcheck::SUGGEST_RATIO,
            check_rtd: crate::textcheck::RTD_LOOK,
            check_keep: crate::textcheck::KEEP_LOOK,
        }
    }
}

impl Tuning {
    /// Put one model's settings back to their defaults.
    pub fn reset(&mut self, id: Option<ZooId>) {
        let d = Tuning::default();
        match id {
            Some(ZooId::AnimeText) => self.anime_iou = d.anime_iou,
            Some(ZooId::HayaiSeg | ZooId::HayaiSegL) => {
                self.hayai_iou = d.hayai_iou;
                self.hayai_class = d.hayai_class;
                self.hayai_mask = d.hayai_mask;
                self.hayai_max = d.hayai_max;
            }
            Some(ZooId::Charspot) => {
                self.charspot_min_score = d.charspot_min_score;
                self.charspot_line_gap = d.charspot_line_gap;
            }
            Some(ZooId::KoharuTextMask) => self.textmask_threshold = d.textmask_threshold,
            Some(ZooId::BiRefNet) => self.birefnet_threshold = d.birefnet_threshold,
            Some(ZooId::ModernBertChar) => {
                self.check_doubt = d.check_doubt;
                self.check_ratio = d.check_ratio;
                self.check_rtd = d.check_rtd;
                self.check_keep = d.check_keep;
            }
            None => {
                self.ppocr_lm = d.ppocr_lm;
                self.ppocr_lm_weight = d.ppocr_lm_weight;
                self.ppocr_beam = d.ppocr_beam;
            }
        }
    }
}

/// The logit a probability threshold corresponds to.
pub fn logit(p: f32) -> f32 {
    let p = p.clamp(1e-4, 1.0 - 1e-4);
    (p / (1.0 - p)).ln()
}

fn default_charspot() -> String {
    "fp32".into()
}

/// The file of a charspot variant.
pub fn charspot_file(v: &str) -> &'static str {
    CHARSPOT_VARIANTS.iter().find(|x| x.0 == v).map(|x| x.1).unwrap_or("model.onnx")
}

fn default_hayai() -> f32 {
    0.25
}

/// Models this version no longer knows (from older settings) are skipped, not an error.
fn lenient_backends<'de, D: serde::Deserializer<'de>>(d: D) -> Result<BTreeMap<ZooId, Backend>, D::Error> {
    let raw: BTreeMap<String, Backend> = BTreeMap::deserialize(d)?;
    Ok(raw.into_iter().filter_map(|(k, v)| serde_json::from_value::<ZooId>(serde_json::Value::String(k)).ok().map(|id| (id, v))).collect())
}

pub fn default_venv() -> String {
    "~/.venv".into()
}

fn default_variant() -> String {
    "m".into()
}

impl Default for Options {
    fn default() -> Self {
        Options { anime_variant: default_variant(), backends: BTreeMap::new(), gpu: 0, ort_path: String::new(), ncnn_path: String::new(), anime_threshold: None, python_venv: default_venv(), hayai_threshold: default_hayai(), charspot_variant: default_charspot(), tune: Tuning::default() }
    }
}

impl Options {
    pub fn backend(&self, id: ZooId) -> Backend {
        if !id.ncnn_possible() {
            return Backend::Onnx;
        }
        self.backends.get(&id).copied().unwrap_or_default()
    }
    pub fn runtime(&self) -> RuntimePaths {
        let p = |s: &str| (!s.trim().is_empty()).then(|| PathBuf::from(s.trim()));
        RuntimePaths { ort: p(&self.ort_path), ncnn: p(&self.ncnn_path), gpu: self.gpu }
    }
    /// Folder name of the converted copy.
    pub fn variant(&self, id: ZooId) -> String {
        match id {
            ZooId::AnimeText => format!("yolo12{}_animetext", self.anime_variant),
            ZooId::KoharuTextMask => "r1024".into(),
            ZooId::Charspot => self.charspot_variant.clone(),
            ZooId::HayaiSeg | ZooId::HayaiSegL => format!("r{HAYAI_SIDE}"),
            ZooId::BiRefNet => "glyph".into(),
            ZooId::ModernBertChar => "fp32".into(),
        }
    }
}

// -------------------------------------------------------------------------------- locating

/// A model found in the local Hugging Face cache, with its converted copies.
#[derive(Clone, Debug)]
pub struct Located {
    pub id: ZooId,
    pub snapshot: PathBuf,
    pub revision: String,
    /// Original files (role, path).
    pub sources: Vec<(String, PathBuf)>,
    pub files: ModelFiles,
    /// Folder of LabelDesk's converted copies for this variant.
    pub converted: PathBuf,
}

fn snapshots(repo: &str) -> Vec<PathBuf> {
    let mut v = Vec::new();
    for cache in crate::ocr::hf_cache_dirs() {
        let dir = cache.join(format!("models--{}", repo.replace('/', "--"))).join("snapshots");
        if let Ok(rd) = std::fs::read_dir(dir) {
            let mut s: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
            // newest download first
            s.sort_by_key(|p| std::cmp::Reverse(std::fs::metadata(p).and_then(|m| m.modified()).ok()));
            v.extend(s);
        }
        if !v.is_empty() {
            break;
        }
    }
    v
}

pub fn converted_dir(id: ZooId, revision: &str, o: &Options) -> PathBuf {
    crate::runtime::data_dir().join("converted").join(id.key()).join(&revision[..revision.len().min(12)]).join(o.variant(id))
}

/// The files a model needs from its Hugging Face repository, by role.
pub fn needed(id: ZooId, o: &Options) -> Vec<(&'static str, String)> {
    match id {
        ZooId::AnimeText => vec![("weights", format!("{}/model.onnx", o.variant(id))), ("threshold", format!("{}/threshold.json", o.variant(id)))],
        ZooId::Charspot => vec![("weights", charspot_file(&o.charspot_variant).into()), ("vocabulary", "vocab.json".into()), ("config", "config.json".into())],
        ZooId::KoharuTextMask => vec![("weights", "model.safetensors".into()), ("config", "config.json".into())],
        ZooId::HayaiSeg | ZooId::HayaiSegL => vec![("weights", "model.onnx".into())],
        ZooId::BiRefNet => vec![("weights", "manga-text-mask-birefnet-glyph.safetensors".into()), ("config", "config.json".into()), ("code", "modeling.py".into())],
        ZooId::ModernBertChar => vec![("weights", "model.safetensors".into()), ("config", "config.json".into()), ("vocabulary", "vocab.txt".into()), ("rtd_head", "rtd_head.safetensors".into())],
    }
}

pub fn locate(id: ZooId, o: &Options) -> Result<Located, String> {
    let need = needed(id, o);
    let snaps = snapshots(id.repo());
    if snaps.is_empty() {
        return Err(format!("{} is not in the local Hugging Face cache: press Download in AI → Models… (or run `hf download {}`).", id.repo(), id.repo()));
    }
    for s in snaps {
        if !need.iter().all(|(_, f)| s.join(f).exists()) {
            continue;
        }
        let revision = s.file_name().unwrap_or_default().to_string_lossy().to_string();
        let converted = converted_dir(id, &revision, o);
        let mut files = ModelFiles::default();
        if id.needs_export() {
            files.onnx = Some(converted.join("model.onnx")).filter(|p| p.exists());
        } else {
            files.onnx = Some(s.join(&need[0].1));
        }
        let (p, b) = (converted.join("model.ncnn.param"), converted.join("model.ncnn.bin"));
        if p.exists() && b.exists() {
            files.ncnn = Some((p, b));
        }
        let sources = need.iter().map(|(r, f)| (r.to_string(), s.join(f))).collect();
        return Ok(Located { id, snapshot: s, revision, sources, files, converted });
    }
    let what = need.iter().map(|(_, f)| f.as_str()).collect::<Vec<_>>().join(", ");
    Err(format!("{} is in the cache, but not with {what}.", id.repo()))
}

/// The exact files a run used: originals plus the converted copy that ran.
pub fn model_ref(l: &Located, backend: Backend, runtime: &str) -> Result<ModelRef, String> {
    let rel = |p: &Path| p.strip_prefix(&l.snapshot).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_else(|_| p.strip_prefix(crate::runtime::data_dir()).map(|r| format!("labeldesk-data/{}", r.to_string_lossy().replace('\\', "/"))).unwrap_or_else(|_| p.display().to_string()));
    let mut artifacts = Vec::new();
    for (role, p) in &l.sources {
        artifacts.push(Artifact { role: role.clone(), file: rel(p), sha256: crate::runtime::sha256_cached(p)? });
    }
    match backend {
        Backend::Onnx => {
            if l.id.needs_export() {
                if let Some(p) = &l.files.onnx {
                    artifacts.push(Artifact { role: "converted_onnx".into(), file: rel(p), sha256: crate::runtime::sha256_cached(p)? });
                }
            }
        }
        _ => {
            if let Some((p, b)) = &l.files.ncnn {
                artifacts.push(Artifact { role: "ncnn_param".into(), file: rel(p), sha256: crate::runtime::sha256_cached(p)? });
                artifacts.push(Artifact { role: "ncnn_bin".into(), file: rel(b), sha256: crate::runtime::sha256_cached(b)? });
            }
        }
    }
    let config = l.sources.iter().find(|(r, _)| r == "config").map(|(_, p)| p.clone()).unwrap_or_else(|| l.snapshot.join("config.json"));
    let version = std::fs::read_to_string(config)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get("version").and_then(|x| x.as_str()).map(|s| s.to_string()))
        .unwrap_or_else(|| format!("rev {}", &l.revision[..l.revision.len().min(8)]));
    Ok(ModelRef {
        adapter: l.id.key().into(),
        name: format!("{}{}", l.id.repo().rsplit('/').next().unwrap_or(""), if l.id.subdir().is_empty() { String::new() } else { format!("-{}", l.id.subdir().trim_end_matches('/')) }),
        provider: format!("{} (Hugging Face)", l.id.repo().split('/').next().unwrap_or("")),
        repo: l.id.repo().into(),
        version,
        revision: l.revision.clone(),
        artifacts,
        runtime: runtime.into(),
    })
}

// ------------------------------------------------------------------------- shared helpers

fn rgb(p: &image::Rgba<u8>) -> [f32; 3] {
    // transparent pixels are composited on white
    let a = p[3] as f32 / 255.0;
    [0, 1, 2].map(|k| p[k] as f32 * a + 255.0 * (1.0 - a))
}

/// Planar RGB values of `img`, each mapped by `f`.
fn planar(img: &image::RgbaImage, f: impl Fn(usize, f32) -> f32) -> Vec<f32> {
    let (w, h) = img.dimensions();
    let plane = (w * h) as usize;
    let mut v = vec![0f32; plane * 3];
    for (i, p) in img.pixels().enumerate() {
        let c = rgb(p);
        for k in 0..3 {
            v[k * plane + i] = f(k, c[k]);
        }
    }
    v
}

fn iou(a: &[f64; 4], b: &[f64; 4]) -> f64 {
    let ix = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
    let iy = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    let inter = ix * iy;
    let area = |r: &[f64; 4]| ((r[2] - r[0]) * (r[3] - r[1])).max(0.0);
    inter / (area(a) + area(b) - inter).max(1e-9)
}

/// Greedy non-maximum suppression; returns kept indices, best first.
pub fn nms(boxes: &[[f64; 4]], scores: &[f64], thr: f64) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..boxes.len()).collect();
    idx.sort_by(|a, b| scores[*b].total_cmp(&scores[*a]));
    let mut keep: Vec<usize> = Vec::new();
    for i in idx {
        if keep.iter().all(|&k| iou(&boxes[k], &boxes[i]) <= thr) {
            keep.push(i);
        }
    }
    keep
}

/// A shape a model found, in page pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// `[x0, y0, x1, y1]`.
    pub bbox: [f64; 4],
    pub score: f64,
    /// The model's own class name.
    pub label: String,
    /// Outline from the model's mask, when it is not simply the box.
    pub polygon: Option<Vec<P>>,
}

fn read_json(p: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()
}

// ------------------------------------------------------------------------------ AnimeText

pub struct AnimeText {
    pub engine: Box<dyn Engine>,
    pub model: ModelRef,
    pub size: u32,
    pub threshold: f32,
    pub iou: f64,
}

impl AnimeText {
    pub fn load(o: &Options) -> Result<Self, String> {
        let l = locate(ZooId::AnimeText, o)?;
        let backend = o.backend(ZooId::AnimeText);
        let engine = crate::engine::load(&l.files, backend, &o.runtime())?;
        let model = model_ref(&l, backend, &engine.label())?;
        let own = read_json(&l.snapshot.join(o.variant(ZooId::AnimeText)).join("threshold.json")).and_then(|v| v.get("threshold").and_then(|t| t.as_f64())).unwrap_or(0.3) as f32;
        Ok(AnimeText { engine, model, size: 640, threshold: o.anime_threshold.unwrap_or(own), iou: o.tune.anime_iou })
    }

    pub fn config(&self) -> BTreeMap<String, serde_json::Value> {
        let mut m = BTreeMap::new();
        m.insert("input".into(), format!("letterbox to {0}x{0}, grey 114 padding, RGB / 255", self.size).into());
        m.insert("score_threshold".into(), (self.threshold as f64).into());
        m.insert("nms_iou".into(), self.iou.into());
        m
    }

    pub fn detect(&mut self, img: &image::RgbaImage) -> Result<Vec<Found>, String> {
        let (w, h) = img.dimensions();
        let s = self.size as f64;
        let r = (s / w as f64).min(s / h as f64);
        let (nw, nh) = (((w as f64 * r).round() as u32).max(1), ((h as f64 * r).round() as u32).max(1));
        let (dx, dy) = ((s - nw as f64) / 2.0, (s - nh as f64) / 2.0);
        let (left, top) = ((dx - 0.1).round().max(0.0) as u32, (dy - 0.1).round().max(0.0) as u32);
        let small = image::imageops::resize(img, nw, nh, image::imageops::FilterType::Triangle);
        let mut canvas = image::RgbaImage::from_pixel(self.size, self.size, image::Rgba([114, 114, 114, 255]));
        image::imageops::overlay(&mut canvas, &small, left as i64, top as i64);
        let data = planar(&canvas, |_, v| v / 255.0);
        let out = self.engine.run(3, self.size as usize, self.size as usize, data)?;
        let t = out.first().ok_or("the model returned nothing")?;
        let d = t.dims();
        let (rows, n, transposed) = match d.as_slice() {
            [5, n] => (5, *n, false),
            [n, 5] => (5, *n, true),
            _ => return Err(format!("unexpected AnimeText output {:?}", t.shape)),
        };
        let at = |k: usize, j: usize| if transposed { t.data[j * rows + k] } else { t.data[k * n + j] };
        let mut boxes = Vec::new();
        let mut scores = Vec::new();
        for j in 0..n {
            let sc = at(4, j);
            if sc < self.threshold {
                continue;
            }
            let (cx, cy, bw, bh) = (at(0, j) as f64, at(1, j) as f64, at(2, j) as f64, at(3, j) as f64);
            let map = |x: f64, pad: f64, max: u32| ((x - pad) / r).clamp(0.0, max as f64);
            boxes.push([map(cx - bw / 2.0, left as f64, w), map(cy - bh / 2.0, top as f64, h), map(cx + bw / 2.0, left as f64, w), map(cy + bh / 2.0, top as f64, h)]);
            scores.push(sc as f64);
        }
        Ok(nms(&boxes, &scores, self.iou)
            .into_iter()
            .take(300)
            .filter(|&i| boxes[i][2] - boxes[i][0] >= 2.0 && boxes[i][3] - boxes[i][1] >= 2.0)
            .map(|i| Found { bbox: boxes[i].map(|v| (v * 100.0).round() / 100.0), score: scores[i], label: "text_block".into(), polygon: None })
            .collect())
    }
}

// ------------------------------------------------------------------------------- charspot

/// One character read by charspot, in crop pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct SpotChar {
    pub text: String,
    pub bbox: [f64; 4],
    pub score: f64,
}

pub struct Charspot {
    pub engine: Box<dyn Engine>,
    pub model: ModelRef,
    vocab: Vec<String>,
    /// The decoding settings inside the graph, from `config.json` (for the run's record).
    decode: String,
    variant: String,
    min_score: f64,
    pub line_gap: f64,
}

const CELL: f64 = 16.0;
const BUDGET: f64 = 256.0;

/// Largest scale whose 14-px grid fits the cell budget (the model's own search), as
/// (scale, grid rows, grid columns).
pub fn pad_grid(h: u32, w: u32) -> (f64, u32, u32) {
    let (mut lo, mut hi) = (1e-4f64, 1000.0f64);
    for _ in 0..60 {
        let mid = (lo + hi) / 2.0;
        if (h as f64 * mid / 14.0).ceil() * (w as f64 * mid / 14.0).ceil() <= BUDGET {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (lo * CELL / 14.0, (h as f64 * lo / 14.0).ceil() as u32, (w as f64 * lo / 14.0).ceil() as u32)
}

impl Charspot {
    pub fn load(o: &Options) -> Result<Self, String> {
        let l = locate(ZooId::Charspot, o)?;
        let engine = crate::engine::load(&l.files, Backend::Onnx, &o.runtime())?;
        let model = model_ref(&l, Backend::Onnx, &engine.label())?;
        let dir = l.snapshot.join(ZooId::Charspot.subdir());
        let v = read_json(&dir.join("vocab.json")).ok_or("vocab.json could not be read")?;
        let mut vocab: Vec<String> = v.get("characters").and_then(|c| c.as_array()).ok_or("vocab.json has no characters")?.iter().map(|c| c.as_str().unwrap_or("").to_string()).collect();
        let cfg = read_json(&dir.join("config.json")).unwrap_or_default();
        let n_cls = cfg.get("n_cls").and_then(|x| x.as_u64()).unwrap_or(vocab.len() as u64) as usize;
        let d = cfg.get("decode").cloned().unwrap_or_default();
        let num = |k: &str| d.get(k).and_then(|x| x.as_f64()).map(|x| format!("{x}")).unwrap_or_else(|| "?".into());
        let decode = format!("inside the model: heat {}, NMS {}, furigana above {} dropped, learned reading order", num("heat_threshold"), num("nms_iou"), num("ruby_threshold"));
        vocab.resize(n_cls.max(vocab.len()), String::new());
        // tate-chu-yoko "!?" glyphs follow the characters (the model's own table)
        for a in ["!", "?"] {
            for b in ["!", "?"] {
                vocab.push(format!("{a}{b}"));
            }
        }
        for a in ["!", "?"] {
            for b in ["!", "?"] {
                for c in ["!", "?"] {
                    vocab.push(format!("{a}{b}{c}"));
                }
            }
        }
        Ok(Charspot { engine, model, vocab, decode, variant: o.charspot_variant.clone(), min_score: o.tune.charspot_min_score, line_gap: o.tune.charspot_line_gap })
    }

    pub fn config(&self) -> BTreeMap<String, serde_json::Value> {
        let mut m = BTreeMap::new();
        m.insert("input".into(), "aspect kept, at most 256 cells of 16 px, bicubic, padded with the median border colour, raw 0-255 RGB".into());
        m.insert("decoding".into(), self.decode.clone().into());
        m.insert("variant".into(), charspot_file(&self.variant).into());
        m.insert("min_char_score".into(), self.min_score.into());
        m.insert("lines".into(), format!("a new line starts where the next character jumps sideways by more than {} of a character, or goes back", self.line_gap).into());
        m
    }

    /// Read a crop: characters in reading order, boxes in crop pixels.
    pub fn read(&mut self, crop: &image::RgbaImage) -> Result<Vec<SpotChar>, String> {
        let (w, h) = crop.dimensions();
        if w == 0 || h == 0 {
            return Err("empty crop".into());
        }
        let (s, gh, gw) = pad_grid(h, w);
        let rw = ((w as f64 * s).round() as u32).clamp(1, gw * 16);
        let rh = ((h as f64 * s).round() as u32).clamp(1, gh * 16);
        let flat = image::RgbaImage::from_fn(w, h, |x, y| {
            let c = rgb(crop.get_pixel(x, y));
            image::Rgba([c[0] as u8, c[1] as u8, c[2] as u8, 255])
        });
        let small = image::imageops::resize(&flat, rw, rh, image::imageops::FilterType::CatmullRom);
        let mut border: [Vec<u8>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        let mut push = |p: &image::Rgba<u8>| (0..3).for_each(|k| border[k].push(p[k]));
        for x in 0..rw {
            push(small.get_pixel(x, 0));
            push(small.get_pixel(x, rh - 1));
        }
        for y in 0..rh {
            push(small.get_pixel(0, y));
            push(small.get_pixel(rw - 1, y));
        }
        let median = |v: &mut Vec<u8>| -> u8 {
            v.sort_unstable();
            let n = v.len();
            if n % 2 == 1 { v[n / 2] } else { ((v[n / 2 - 1] as u16 + v[n / 2] as u16) / 2) as u8 }
        };
        let fill = [median(&mut border[0]), median(&mut border[1]), median(&mut border[2])];
        let (cw, ch) = (gw * 16, gh * 16);
        let mut canvas = image::RgbaImage::from_pixel(cw, ch, image::Rgba([fill[0], fill[1], fill[2], 255]));
        image::imageops::overlay(&mut canvas, &small, 0, 0);
        let data = planar(&canvas, |_, v| v);
        let out = self.engine.run(3, ch as usize, cw as usize, data)?;
        if out.len() < 4 {
            return Err("charspot returned fewer outputs than expected".into());
        }
        let (boxes, scores, ids, order) = (&out[0], &out[1], &out[2], &out[3]);
        let n = scores.data.len();
        let (fx, fy) = (w as f64 / rw as f64, h as f64 / rh as f64);
        let mut chars = Vec::new();
        for &k in order.data.iter().take(n) {
            let k = k as usize;
            if k >= n || boxes.data.len() < (k + 1) * 4 {
                continue;
            }
            let b = &boxes.data[k * 4..k * 4 + 4];
            let id = ids.data.get(k).copied().unwrap_or(0.0) as usize;
            let text = self.vocab.get(id).cloned().unwrap_or_default();
            if text.is_empty() || (scores.data[k] as f64) < self.min_score {
                continue;
            }
            chars.push(SpotChar {
                text,
                bbox: [(b[0] as f64 * fx).clamp(0.0, w as f64), (b[1] as f64 * fy).clamp(0.0, h as f64), (b[2] as f64 * fx).clamp(0.0, w as f64), (b[3] as f64 * fy).clamp(0.0, h as f64)],
                score: scores.data[k] as f64,
            });
        }
        Ok(chars)
    }
}

/// Split characters in reading order into lines: a new line starts where the next character
/// jumps sideways (to the next column in vertical text, the next row in horizontal text).
pub fn group_lines(chars: &[SpotChar], gap: f64) -> (bool, Vec<Vec<usize>>) {
    if chars.is_empty() {
        return (false, Vec::new());
    }
    let c = |b: &[f64; 4]| [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0];
    let mut dx = Vec::new();
    let mut dy = Vec::new();
    for w in chars.windows(2) {
        let (a, b) = (c(&w[0].bbox), c(&w[1].bbox));
        dx.push((b[0] - a[0]).abs());
        dy.push((b[1] - a[1]).abs());
    }
    let med = |v: &mut Vec<f64>| {
        v.sort_by(|a, b| a.total_cmp(b));
        if v.is_empty() { 0.0 } else { v[v.len() / 2] }
    };
    let vertical = if chars.len() == 1 {
        let b = chars[0].bbox;
        b[3] - b[1] > b[2] - b[0]
    } else {
        med(&mut dy.clone()) >= med(&mut dx.clone())
    };
    let mut lines: Vec<Vec<usize>> = vec![vec![0]];
    for i in 1..chars.len() {
        let (a, b) = (&chars[i - 1].bbox, &chars[i].bbox);
        let (ca, cb) = (c(a), c(b));
        let size = if vertical { (a[2] - a[0]).max(b[2] - b[0]) } else { (a[3] - a[1]).max(b[3] - b[1]) };
        let side = if vertical { (cb[0] - ca[0]).abs() } else { (cb[1] - ca[1]).abs() };
        // going back up (vertical) or left (horizontal) also starts a line
        let back = if vertical { cb[1] < a[1] - size * 0.5 } else { cb[0] < a[0] - size * 0.5 };
        if side > size * gap || back {
            lines.push(vec![i]);
        } else {
            lines.last_mut().unwrap().push(i);
        }
    }
    (vertical, lines)
}

// ------------------------------------------------------------------------- mask outlines

/// Outline of a low-resolution mask (logits > 0) inside `bbox`, in page pixels: its convex hull,
/// simplified. `None` when the hull nearly fills the box (then the box is the shape).
pub fn mask_outline(plane: &[f32], mw: usize, mh: usize, w: u32, h: u32, bbox: &[f64; 4]) -> Option<Vec<P>> {
    let (sx, sy) = (w as f64 / mw as f64, h as f64 / mh as f64);
    let (x0, x1) = (((bbox[0] / sx).floor() as usize).min(mw), ((bbox[2] / sx).ceil() as usize).min(mw));
    let (y0, y1) = (((bbox[1] / sy).floor() as usize).min(mh), ((bbox[3] / sy).ceil() as usize).min(mh));
    let mut pts = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            if plane[y * mw + x] > 0.0 {
                for (ox, oy) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
                    pts.push([((x as f64 + ox) * sx).clamp(bbox[0], bbox[2]), ((y as f64 + oy) * sy).clamp(bbox[1], bbox[3])]);
                }
            }
        }
    }
    if pts.len() < 12 {
        return None;
    }
    let hull = crate::geom::convex_hull(pts);
    if hull.len() < 3 {
        return None;
    }
    let area = crate::geom::signed_area(&hull).abs();
    let box_area = (bbox[2] - bbox[0]) * (bbox[3] - bbox[1]);
    if area >= box_area * 0.93 {
        return None;
    }
    Some(simplify(hull, area * 0.004).into_iter().map(|p| [(p[0] * 100.0).round() / 100.0, (p[1] * 100.0).round() / 100.0]).collect())
}

/// Drop the corners that add least area until each would change it by more than `tol`.
pub fn simplify(mut poly: Vec<P>, tol: f64) -> Vec<P> {
    while poly.len() > 4 {
        let n = poly.len();
        let (i, a) = (0..n)
            .map(|i| {
                let (p, c, q) = (poly[(i + n - 1) % n], poly[i], poly[(i + 1) % n]);
                (i, ((c[0] - p[0]) * (q[1] - p[1]) - (q[0] - p[0]) * (c[1] - p[1])).abs() / 2.0)
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        if a > tol && n <= 24 {
            break;
        }
        poly.remove(i);
    }
    poly
}

// ---------------------------------------------------------------------- Koharu text masks

pub struct KoharuTextMask {
    pub engine: Box<dyn Engine>,
    pub model: ModelRef,
    cut: f32,
}

impl KoharuTextMask {
    pub fn load(o: &Options) -> Result<Self, String> {
        let l = locate(ZooId::KoharuTextMask, o)?;
        let backend = o.backend(ZooId::KoharuTextMask);
        if l.files.onnx.is_none() && l.files.ncnn.is_none() {
            return Err("Koharu text masks have not been converted yet: open AI → Models… and press Convert.".into());
        }
        let engine = crate::engine::load(&l.files, backend, &o.runtime())?;
        let model = model_ref(&l, backend, &engine.label())?;
        Ok(KoharuTextMask { engine, model, cut: logit(o.tune.textmask_threshold) })
    }

    pub fn config(&self) -> BTreeMap<String, serde_json::Value> {
        let mut m = BTreeMap::new();
        m.insert("input".into(), "long side resized to 1024 (bilinear), padded right and bottom with 128 grey, raw 0-255 RGB".into());
        m.insert("output".into(), "high-resolution text logits > 0, padding cropped, resized to the page (nearest)".into());
        m
    }

    /// Which pixels of the page are text (255) or not (0).
    pub fn mask(&mut self, img: &image::RgbaImage) -> Result<image::GrayImage, String> {
        let (w, h) = img.dimensions();
        let scale = 1024.0 / w.max(h) as f64;
        let (rw, rh) = (((w as f64 * scale).round() as u32).clamp(1, 1024), ((h as f64 * scale).round() as u32).clamp(1, 1024));
        let small = image::imageops::resize(img, rw, rh, image::imageops::FilterType::Triangle);
        let mut canvas = image::RgbaImage::from_pixel(1024, 1024, image::Rgba([128, 128, 128, 255]));
        image::imageops::overlay(&mut canvas, &small, 0, 0);
        let out = self.engine.run(3, 1024, 1024, planar(&canvas, |_, v| v))?;
        let t: &Tensor = out.first().ok_or("the mask model returned nothing")?;
        let d = t.dims();
        let (mh, mw) = (d[d.len() - 2], d[d.len() - 1]);
        let small_mask = image::GrayImage::from_fn(rw, rh, |x, y| {
            let (mx, my) = ((x as usize * mw / 1024).min(mw - 1), (y as usize * mh / 1024).min(mh - 1));
            image::Luma([if t.data[my * mw + mx] > self.cut { 255 } else { 0 }])
        });
        Ok(image::imageops::resize(&small_mask, w, h, image::imageops::FilterType::Nearest))
    }
}

/// Input side Hayai was exported for (letterboxed).
pub const HAYAI_SIDE: u32 = 1024;
pub const HAYAI_CLASSES: [&str; 4] = ["text", "onomatopoeia", "bubble", "panel"];

/// One thing Hayai found, with its own pixel mask.
#[derive(Clone, Debug)]
pub struct Instance {
    /// `text`, `onomatopoeia`, `bubble` or `panel`.
    pub label: String,
    pub score: f64,
    /// `[x0, y0, x1, y1]` in page pixels.
    pub bbox: [f64; 4],
    /// Top-left page pixel of `mask`.
    pub origin: [u32; 2],
    /// White where it is, over its box.
    pub mask: image::GrayImage,
}

impl Instance {
    pub fn covers(&self, x: u32, y: u32) -> bool {
        x >= self.origin[0] && y >= self.origin[1] && x < self.origin[0] + self.mask.width() && y < self.origin[1] + self.mask.height() && self.mask.get_pixel(x - self.origin[0], y - self.origin[1])[0] > 0
    }
    /// Its outline when it is not simply its box (convex hull of the mask).
    pub fn polygon(&self) -> Option<Vec<P>> {
        let (w, h) = self.mask.dimensions();
        let plane: Vec<f32> = self.mask.pixels().map(|p| if p[0] > 0 { 1.0 } else { -1.0 }).collect();
        let local = [self.bbox[0] - self.origin[0] as f64, self.bbox[1] - self.origin[1] as f64, self.bbox[2] - self.origin[0] as f64, self.bbox[3] - self.origin[1] as f64];
        mask_outline(&plane, w as usize, h as usize, w, h, &local).map(|v| v.into_iter().map(|p| [p[0] + self.origin[0] as f64, p[1] + self.origin[1] as f64]).collect())
    }
}

/// Hayai YOLO26 segmentation (medium or large): boxes, classes and a mask per instance.
pub struct HayaiSeg {
    engine: Box<dyn Engine>,
    pub model: ModelRef,
    threshold: f32,
    /// Per class (in `HAYAI_CLASSES` order).
    thresholds: [f32; 4],
    iou: f64,
    mask_logit: f32,
    max: usize,
    mask_p: f32,
}

impl HayaiSeg {
    pub fn load(o: &Options) -> Result<Self, String> {
        Self::load_as(ZooId::HayaiSeg, o)
    }

    /// `id`: which Hayai (YOLO26m or YOLO26l).
    pub fn load_as(id: ZooId, o: &Options) -> Result<Self, String> {
        let l = locate(id, o)?;
        let backend = o.backend(id);
        let engine = crate::engine::load(&l.files, backend, &o.runtime())?;
        let model = model_ref(&l, backend, &engine.label())?;
        let thresholds = HAYAI_CLASSES.map(|c| o.tune.hayai_class.get(c).copied().unwrap_or(o.hayai_threshold));
        Ok(HayaiSeg { engine, model, threshold: o.hayai_threshold, thresholds, iou: o.tune.hayai_iou, mask_logit: logit(o.tune.hayai_mask), max: o.tune.hayai_max.max(1), mask_p: o.tune.hayai_mask })
    }

    pub fn config(&self) -> BTreeMap<String, serde_json::Value> {
        let mut m = BTreeMap::new();
        m.insert("input".into(), format!("letterbox to {HAYAI_SIDE}x{HAYAI_SIDE}, grey 114 padding, RGB / 255").into());
        m.insert("score_threshold".into(), (self.threshold as f64).into());
        m.insert("class_thresholds".into(), HAYAI_CLASSES.iter().zip(self.thresholds).map(|(c, t)| (c.to_string(), serde_json::Value::from(t as f64))).collect::<serde_json::Map<_, _>>().into());
        m.insert("nms_iou".into(), self.iou.into());
        m.insert("max_instances".into(), self.max.into());
        m.insert("masks".into(), format!("prototype mix cropped to the box, probability > {}, bilinear to page pixels", self.mask_p).into());
        m
    }

    pub fn detect(&mut self, img: &image::RgbaImage) -> Result<Vec<Instance>, String> {
        let (w, h) = img.dimensions();
        let s = HAYAI_SIDE as f64;
        let r = (s / w as f64).min(s / h as f64);
        let (nw, nh) = (((w as f64 * r).round() as u32).max(1), ((h as f64 * r).round() as u32).max(1));
        let (left, top) = (((s - nw as f64) / 2.0 - 0.1).round().max(0.0), ((s - nh as f64) / 2.0 - 0.1).round().max(0.0));
        let small = image::imageops::resize(img, nw, nh, image::imageops::FilterType::Triangle);
        let mut canvas = image::RgbaImage::from_pixel(HAYAI_SIDE, HAYAI_SIDE, image::Rgba([114, 114, 114, 255]));
        image::imageops::overlay(&mut canvas, &small, left as i64, top as i64);
        let out = self.engine.run(3, HAYAI_SIDE as usize, HAYAI_SIDE as usize, planar(&canvas, |_, v| v / 255.0))?;
        // detections [40, anchors] (or transposed) and mask prototypes [32, mh, mw], in either order
        let (mut det, mut protos) = (None, None);
        for t in &out {
            match t.dims().len() {
                2 => det = Some(t),
                3 => protos = Some(t),
                _ => {}
            }
        }
        let (det, protos) = (det.ok_or("Hayai returned no detections")?, protos.ok_or("Hayai returned no mask prototypes")?);
        let d = det.dims();
        let rows = 4 + HAYAI_CLASSES.len() + 32;
        let (n, transposed) = match d.as_slice() {
            [k, n] if *k == rows => (*n, false),
            [n, k] if *k == rows => (*n, true),
            _ => return Err(format!("unexpected Hayai output {:?}", det.shape)),
        };
        let at = |k: usize, j: usize| if transposed { det.data[j * rows + k] } else { det.data[k * n + j] };
        let pd = protos.dims();
        let (pc, mh, mw) = (pd[0], pd[1], pd[2]);
        if pc != 32 {
            return Err(format!("unexpected Hayai prototypes {:?}", protos.shape));
        }
        let mut boxes = Vec::new();
        let mut scores = Vec::new();
        let mut classes = Vec::new();
        let mut anchors = Vec::new();
        for j in 0..n {
            let (c, sc) = (0..HAYAI_CLASSES.len()).map(|c| (c, at(4 + c, j))).fold((0, f32::MIN), |a, b| if b.1 > a.1 { b } else { a });
            if sc < self.thresholds[c] {
                continue;
            }
            let (cx, cy, bw, bh) = (at(0, j) as f64, at(1, j) as f64, at(2, j) as f64, at(3, j) as f64);
            boxes.push([cx - bw / 2.0, cy - bh / 2.0, cx + bw / 2.0, cy + bh / 2.0]);
            scores.push(sc as f64);
            classes.push(c);
            anchors.push(j);
        }
        // non-maximum suppression within each class
        let mut keep = Vec::new();
        for c in 0..HAYAI_CLASSES.len() {
            let idx: Vec<usize> = (0..boxes.len()).filter(|&i| classes[i] == c).collect();
            let b: Vec<[f64; 4]> = idx.iter().map(|&i| boxes[i]).collect();
            let sc: Vec<f64> = idx.iter().map(|&i| scores[i]).collect();
            keep.extend(nms(&b, &sc, self.iou).into_iter().map(|k| idx[k]));
        }
        keep.sort_by(|a, b| scores[*b].total_cmp(&scores[*a]));
        keep.truncate(self.max);
        let to_page = |x: f64, pad: f64, max: u32| ((x - pad) / r).clamp(0.0, max as f64);
        let (psx, psy) = (mw as f64 / s, mh as f64 / s);
        let mut found = Vec::new();
        for i in keep {
            let lb = boxes[i];
            let pb = [to_page(lb[0], left, w), to_page(lb[1], top, h), to_page(lb[2], left, w), to_page(lb[3], top, h)];
            if pb[2] - pb[0] < 2.0 || pb[3] - pb[1] < 2.0 {
                continue;
            }
            let coef: Vec<f32> = (0..32).map(|k| at(4 + HAYAI_CLASSES.len() + k, anchors[i])).collect();
            // the mask's logits at prototype resolution over the box (one cell of margin)
            let (u0, v0) = (((lb[0] * psx).floor() as isize - 1).max(0) as usize, ((lb[1] * psy).floor() as isize - 1).max(0) as usize);
            let (u1, v1) = (((lb[2] * psx).ceil() as usize + 1).min(mw), ((lb[3] * psy).ceil() as usize + 1).min(mh));
            if u1 <= u0 || v1 <= v0 {
                continue;
            }
            let (cw, ch) = (u1 - u0, v1 - v0);
            let mut logit = vec![0f32; cw * ch];
            for v in 0..ch {
                for u in 0..cw {
                    let off = (v0 + v) * mw + (u0 + u);
                    let mut acc = 0f32;
                    for (k, c) in coef.iter().enumerate() {
                        acc += c * protos.data[k * mh * mw + off];
                    }
                    logit[v * cw + u] = acc;
                }
            }
            let sample = |u: f64, v: f64| {
                let (u, v) = ((u - u0 as f64).clamp(0.0, (cw - 1) as f64), (v - v0 as f64).clamp(0.0, (ch - 1) as f64));
                let (x0, y0) = (u.floor() as usize, v.floor() as usize);
                let (x1, y1) = ((x0 + 1).min(cw - 1), (y0 + 1).min(ch - 1));
                let (fx, fy) = ((u - x0 as f64) as f32, (v - y0 as f64) as f32);
                let a = logit[y0 * cw + x0] * (1.0 - fx) + logit[y0 * cw + x1] * fx;
                let b = logit[y1 * cw + x0] * (1.0 - fx) + logit[y1 * cw + x1] * fx;
                a * (1.0 - fy) + b * fy
            };
            let (ox, oy) = (pb[0].floor() as u32, pb[1].floor() as u32);
            let (ex, ey) = ((pb[2].ceil() as u32).min(w), (pb[3].ceil() as u32).min(h));
            let mask = image::GrayImage::from_fn((ex - ox).max(1), (ey - oy).max(1), |x, y| {
                // page pixel centre → letterbox → prototype cell centre
                let lx = (ox + x) as f64 + 0.5;
                let ly = (oy + y) as f64 + 0.5;
                let u = (lx * r + left) * psx - 0.5;
                let v = (ly * r + top) * psy - 0.5;
                image::Luma([if sample(u, v) > self.mask_logit { 255 } else { 0 }])
            });
            if !mask.pixels().any(|p| p[0] > 0) {
                continue;
            }
            found.push(Instance { label: HAYAI_CLASSES[classes[i]].into(), score: (scores[i] * 1e4).round() / 1e4, bbox: pb.map(|v| (v * 100.0).round() / 100.0), origin: [ox, oy], mask });
        }
        Ok(found)
    }
}

/// Bounding box `[x0, y0, x1, y1]` of the set pixels of `mask` inside `lo..hi`.
pub fn ink_bounds(mask: &image::GrayImage, lo: P, hi: P) -> Option<[u32; 4]> {
    let (w, h) = mask.dimensions();
    let (x0, y0) = (lo[0].floor().clamp(0.0, w as f64) as u32, lo[1].floor().clamp(0.0, h as f64) as u32);
    let (x1, y1) = (hi[0].ceil().clamp(0.0, w as f64) as u32, hi[1].ceil().clamp(0.0, h as f64) as u32);
    let mut b: Option<[u32; 4]> = None;
    for y in y0..y1 {
        for x in x0..x1 {
            if mask.get_pixel(x, y)[0] > 0 {
                b = Some(match b {
                    None => [x, y, x + 1, y + 1],
                    Some(r) => [r[0].min(x), r[1].min(y), r[2].max(x + 1), r[3].max(y + 1)],
                });
            }
        }
    }
    b
}

// ------------------------------------------------------------------------- BiRefNet text masks

/// muscgab/manga-text-mask-birefnet (glyph): which pixels of a crop are letters. Its ONNX copy
/// takes a fixed 384×384 picture (raw RGB 0-255) and returns mask logits (channel 0).
pub struct BiRefNet {
    engine: Box<dyn Engine>,
    pub model: ModelRef,
    cut: f32,
    p: f32,
}

pub const BIREFNET_SIDE: u32 = 384;

impl BiRefNet {
    pub fn load(o: &Options) -> Result<Self, String> {
        let id = ZooId::BiRefNet;
        let l = locate(id, o)?;
        if l.files.onnx.is_none() {
            return Err(format!("{} needs converting to ONNX first: AI → Models…, Convert to ONNX.", id.name()));
        }
        let engine = crate::engine::load(&l.files, Backend::Onnx, &o.runtime())?;
        let model = model_ref(&l, Backend::Onnx, &engine.label())?;
        Ok(BiRefNet { engine, model, cut: logit(o.tune.birefnet_threshold), p: o.tune.birefnet_threshold })
    }

    pub fn config(&self) -> BTreeMap<String, serde_json::Value> {
        let mut m = BTreeMap::new();
        m.insert("input".into(), format!("each text label's crop of a picture holding only the text boxes (everything else white), at its own resolution (scaled down when its short side exceeds {BIREFNET_SIDE}), cut into overlapping {BIREFNET_SIDE}x{BIREFNET_SIDE} pieces padded with the crop's corner colour, raw RGB 0-255").into());
        m.insert("variant".into(), "glyph".into());
        m.insert("threshold".into(), (self.p as f64).into());
        m
    }

    /// The letters of a crop: 255 where text, same size as the crop.
    pub fn mask(&mut self, crop: &image::RgbaImage) -> Result<image::GrayImage, String> {
        let (w, h) = crop.dimensions();
        if w == 0 || h == 0 {
            return Err("empty crop".into());
        }
        let side = BIREFNET_SIDE;
        let s = (side as f64 / w.min(h) as f64).min(1.0);
        let (sw, sh) = (((w as f64 * s).round() as u32).max(1), ((h as f64 * s).round() as u32).max(1));
        let flat = image::RgbaImage::from_fn(w, h, |x, y| {
            let c = rgb(crop.get_pixel(x, y));
            image::Rgba([c[0] as u8, c[1] as u8, c[2] as u8, 255])
        });
        let scaled = if s < 1.0 { image::imageops::resize(&flat, sw, sh, image::imageops::FilterType::Triangle) } else { flat };
        // the padding colour: the median of the four corners (as the model's own code does)
        let corners = [scaled.get_pixel(0, 0), scaled.get_pixel(sw - 1, 0), scaled.get_pixel(0, sh - 1), scaled.get_pixel(sw - 1, sh - 1)];
        let fill: [u8; 3] = [0, 1, 2].map(|k| {
            let mut v: Vec<u8> = corners.iter().map(|p| p[k]).collect();
            v.sort_unstable();
            ((v[1] as u16 + v[2] as u16) / 2) as u8
        });
        let starts = |n: u32| -> Vec<u32> {
            if n <= side {
                return vec![0];
            }
            let mut v: Vec<u32> = (0..).map(|k| k * (side - 64)).take_while(|x| x + side < n).collect();
            v.push(n - side);
            v
        };
        let mut logits = vec![f32::MIN; (sw * sh) as usize];
        for &ty in &starts(sh) {
            for &tx in &starts(sw) {
                let mut canvas = image::RgbaImage::from_pixel(side, side, image::Rgba([fill[0], fill[1], fill[2], 255]));
                let (tw, th) = ((sw - tx).min(side), (sh - ty).min(side));
                let piece = image::imageops::crop_imm(&scaled, tx, ty, tw, th).to_image();
                image::imageops::overlay(&mut canvas, &piece, 0, 0);
                let out = self.engine.run(3, side as usize, side as usize, planar(&canvas, |_, v| v))?;
                let t = out.first().ok_or("BiRefNet returned nothing")?;
                let plane = (side * side) as usize;
                if t.data.len() < plane {
                    return Err(format!("unexpected BiRefNet output {:?}", t.shape));
                }
                for y in 0..th {
                    for x in 0..tw {
                        let v = t.data[(y * side + x) as usize];
                        let k = ((ty + y) * sw + tx + x) as usize;
                        if v > logits[k] {
                            logits[k] = v;
                        }
                    }
                }
            }
        }
        Ok(image::GrayImage::from_fn(w, h, |x, y| {
            let (u, v) = (((x as f64 + 0.5) * s) as u32, ((y as f64 + 0.5) * s) as u32);
            let l = logits[(v.min(sh - 1) * sw + u.min(sw - 1)) as usize];
            image::Luma([if l > self.cut { 255 } else { 0 }])
        }))
    }
}

/// A picture of the text boxes alone: the page's pixels inside any of `boxes`, white elsewhere.
pub fn text_only(page: &image::RgbaImage, boxes: &[crate::schema::Geometry]) -> image::RgbaImage {
    let (w, h) = page.dimensions();
    let mut out = image::RgbaImage::from_pixel(w, h, image::Rgba([255, 255, 255, 255]));
    for g in boxes {
        let (lo, hi) = g.bounds();
        let (x0, y0) = (lo[0].floor().clamp(0.0, w as f64) as u32, lo[1].floor().clamp(0.0, h as f64) as u32);
        let (x1, y1) = (hi[0].ceil().clamp(0.0, w as f64) as u32, hi[1].ceil().clamp(0.0, h as f64) as u32);
        for y in y0..y1 {
            for x in x0..x1 {
                if g.contains([x as f64 + 0.5, y as f64 + 0.5], 0.5) {
                    out.put_pixel(x, y, *page.get_pixel(x, y));
                }
            }
        }
    }
    out
}
