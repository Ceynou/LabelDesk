//! Pre-annotation with the local models in one go. You choose which model does each job (AI →
//! Pipeline…); for each page, in order:
//!
//! 1. **Layout**: Hayai finds the kinds of label it is chosen for (panels, balloons, text
//!    regions, sound effects; no masks: those come at the end, for text only).
//! 2. **Text regions** with AnimeText, when it is chosen for them instead.
//! 3. **Reading**: charspot reads each text region's crop: its lines (inferred from the
//!    character boxes and their reading order), their text and one box per character.
//! 4. **Second reading**: PP-OCR, less accurate, reads every line again so the audit can tell
//!    where two independent models agree and where they differ (its reading becomes an
//!    alternative, never the text).
//! 5. **Reading order** suggested inside each parent.
//! 6. **Text check** (optional, off by default): a language model trained on manga dialogue
//!    points out characters that look wrong in their sentence (`textcheck.rs`); nothing is
//!    changed, the audit shows the doubts.
//!
//! Each step waits for the previous one (the AI worker and Hayai run in the background);
//! everything they make is a proposal, one undo step per model run.

use std::collections::VecDeque;

use super::*;
use crate::zoo::ZooId;
use eframe::egui::RichText;

/// The kinds of label the layout models find.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Find {
    Panels,
    Balloons,
    Regions,
    Sfx,
}

impl Find {
    pub const ALL: [Find; 4] = [Find::Panels, Find::Balloons, Find::Regions, Find::Sfx];
    pub fn name(self) -> &'static str {
        match self {
            Find::Panels => "Panels",
            Find::Balloons => "Balloons and captions",
            Find::Regions => "Text regions",
            Find::Sfx => "Sound effects",
        }
    }
    /// Hayai's class for it.
    pub fn hayai_class(self) -> &'static str {
        match self {
            Find::Panels => "panel",
            Find::Balloons => "bubble",
            Find::Regions => "text",
            Find::Sfx => "onomatopoeia",
        }
    }
    /// The models that can find it.
    pub fn choices(self) -> &'static [ZooId] {
        match self {
            Find::Regions => &[ZooId::HayaiSegL, ZooId::HayaiSeg, ZooId::AnimeText],
            _ => &[ZooId::HayaiSegL, ZooId::HayaiSeg],
        }
    }
}

fn hayai() -> Option<ZooId> {
    Some(ZooId::HayaiSeg)
}

/// What pre-annotation does and which model does each job (remembered in the settings).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Steps {
    /// The model that finds each kind of label (`None`: not looked for).
    #[serde(default = "hayai")]
    pub panels: Option<ZooId>,
    #[serde(default = "hayai")]
    pub balloons: Option<ZooId>,
    #[serde(default = "hayai")]
    pub regions: Option<ZooId>,
    #[serde(default = "hayai")]
    pub sfx: Option<ZooId>,
    /// charspot reads the text regions into lines, text and characters.
    #[serde(default = "yes")]
    pub read: bool,
    /// PP-OCR reads every line a second time.
    #[serde(default = "yes")]
    pub second: bool,
    #[serde(default = "yes")]
    pub order: bool,
    /// Optional: the text check needs its own 850 MB model.
    #[serde(default)]
    pub check: bool,
    /// Line and character boxes the models propose are fitted to their ink as they arrive.
    #[serde(default = "yes")]
    pub fit: bool,
    /// charspot's own lines are kept (off: only its character boxes, in their text regions;
    /// lines come later from the reviewed characters).
    #[serde(default = "yes")]
    pub model_lines: bool,
    /// Steps without a model, in the order they run: right after the reading, or at the end.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<StepAction>,
}

/// A pipeline step that needs no model: the same as the menu action, on each page.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PipeAction {
    GroupLines,
    FitBoxes,
    FindRuby,
    ProposeChars,
    Straighten,
    QuadsToBoxes,
    OutlineRegions,
    OutlineLines,
    LinesFromChars,
}

impl PipeAction {
    pub const ALL: [PipeAction; 9] = [PipeAction::LinesFromChars, PipeAction::GroupLines, PipeAction::FitBoxes, PipeAction::FindRuby, PipeAction::ProposeChars, PipeAction::Straighten, PipeAction::QuadsToBoxes, PipeAction::OutlineRegions, PipeAction::OutlineLines];
    pub fn name(self) -> &'static str {
        match self {
            PipeAction::GroupLines => "Group nearby lines into text regions",
            PipeAction::FitBoxes => "Fit every line and character box to the ink",
            PipeAction::FindRuby => "Find ruby (furigana) beside the lines",
            PipeAction::ProposeChars => "Propose character boxes for lines that have none",
            PipeAction::Straighten => "Straighten nearly level boxes",
            PipeAction::QuadsToBoxes => "Turn rectangular quadrilaterals into boxes",
            PipeAction::OutlineRegions => "Outline text regions with a polygon (lines of different lengths)",
            PipeAction::OutlineLines => "Outline lines with a polygon (characters of different sizes)",
            PipeAction::LinesFromChars => "Make lines from the character boxes of each text region",
        }
    }
}

/// An enabled step without a model and when it runs.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct StepAction {
    pub action: PipeAction,
    /// At the end of the page (after the reading order and the text check) instead of right
    /// after the reading.
    #[serde(default)]
    pub at_end: bool,
}

impl Default for Steps {
    fn default() -> Self {
        Steps { panels: hayai(), balloons: hayai(), regions: hayai(), sfx: hayai(), read: true, second: true, order: true, check: false, fit: true, model_lines: true, actions: Vec::new() }
    }
}

impl Steps {
    pub fn model_for(&self, f: Find) -> Option<ZooId> {
        match f {
            Find::Panels => self.panels,
            Find::Balloons => self.balloons,
            Find::Regions => self.regions,
            Find::Sfx => self.sfx,
        }
    }
    pub fn set_model(&mut self, f: Find, z: Option<ZooId>) {
        match f {
            Find::Panels => self.panels = z,
            Find::Balloons => self.balloons = z,
            Find::Regions => self.regions = z,
            Find::Sfx => self.sfx = z,
        }
    }
    /// The classes the pipeline uses this Hayai for.
    pub fn hayai_classes(&self, id: ZooId) -> Vec<&'static str> {
        Find::ALL.into_iter().filter(|f| self.model_for(*f) == Some(id)).map(|f| f.hayai_class()).collect()
    }
    /// Each Hayai the pipeline uses, with its classes.
    pub fn hayai_groups(&self) -> Vec<(ZooId, Vec<&'static str>)> {
        [ZooId::HayaiSegL, ZooId::HayaiSeg].into_iter().map(|z| (z, self.hayai_classes(z))).filter(|g| !g.1.is_empty()).collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Layout,
    /// The second Hayai, when panels and text are found by different sizes.
    Layout2,
    Regions,
    Read,
    /// The steps without a model chosen to run right after the reading.
    Actions,
    Second,
    Order,
    Check,
    /// The steps without a model chosen to run at the end.
    Finish,
}

impl Stage {
    fn next(self) -> Option<Stage> {
        match self {
            Stage::Layout => Some(Stage::Layout2),
            Stage::Layout2 => Some(Stage::Regions),
            Stage::Regions => Some(Stage::Read),
            Stage::Read => Some(Stage::Actions),
            Stage::Actions => Some(Stage::Second),
            Stage::Second => Some(Stage::Order),
            Stage::Order => Some(Stage::Check),
            Stage::Check => Some(Stage::Finish),
            Stage::Finish => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Stage::Layout | Stage::Layout2 => "finding panels, balloons and text",
            Stage::Regions => "finding text regions",
            Stage::Read => "reading the lines",
            Stage::Second => "second reading",
            Stage::Order => "reading order",
            Stage::Check => "text check",
            Stage::Actions | Stage::Finish => "steps without a model",
        }
    }
}

/// What pre-annotation would run on this computer with the chosen steps.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    /// Each Hayai that runs (it is ready) and the classes it is asked for.
    pub hayai: Vec<(ZooId, Vec<&'static str>)>,
    /// AnimeText finds the text regions (it is ready).
    pub anime: bool,
    pub reader: Option<Reader>,
    pub second: Option<Reader>,
    /// The text check runs (chosen and ready).
    pub check: bool,
    /// Chosen but not ready here: (step, model).
    pub missing: Vec<(String, String)>,
}

impl Plan {
    pub fn anything(&self) -> bool {
        !self.hayai.is_empty() || self.anime || self.reader.is_some() || self.second.is_some() || self.check
    }
}

#[derive(Default)]
pub struct Pipeline {
    /// The pipeline window is open.
    pub open: bool,
    queue: VecDeque<String>,
    pub current: Option<(String, Stage)>,
    /// Background work of the current step is running.
    waiting: bool,
    /// The reader the current page was read with (the second reading uses the other one).
    read_with: Option<Reader>,
    pub total: usize,
    pub done: usize,
}

impl Pipeline {
    pub fn busy(&self) -> bool {
        self.current.is_some() || !self.queue.is_empty()
    }
}

impl App {
    /// A model is here and can run where it is set to.
    fn usable(&self, id: ZooId) -> bool {
        let o = &self.settings.models;
        crate::zoo::locate(id, o).is_ok() && self.models_ui.ready(id, o).is_ok()
    }

    fn ppocr_usable(&self) -> bool {
        self.cfg().model.enabled && (self.cfg().model.pinned.is_some() || !crate::ocr::find_candidates().is_empty())
    }

    /// What pre-annotation would run here with the chosen steps.
    pub fn pipeline_plan(&self) -> Plan {
        let st = &self.settings.pipeline;
        let mut plan = Plan::default();
        for f in Find::ALL {
            let Some(z) = st.model_for(f) else { continue };
            if !self.usable(z) {
                plan.missing.push((f.name().to_string(), z.name().to_string()));
            } else if z.is_hayai() {
                match plan.hayai.iter_mut().find(|g| g.0 == z) {
                    Some(g) => g.1.push(f.hayai_class()),
                    None => plan.hayai.push((z, vec![f.hayai_class()])),
                }
            } else if z == ZooId::AnimeText && f == Find::Regions {
                plan.anime = true;
            }
        }
        if st.read {
            if self.usable(ZooId::Charspot) {
                plan.reader = Some(Reader::Charspot);
            } else {
                plan.missing.push(("Lines, text and characters".into(), ZooId::Charspot.name().into()));
            }
        }
        if st.second {
            if self.ppocr_usable() {
                plan.second = Some(Reader::PpOcr);
            } else {
                plan.missing.push(("Second reading".into(), Reader::PpOcr.name().into()));
            }
        }
        if st.check {
            if self.usable(ZooId::ModernBertChar) {
                plan.check = true;
            } else {
                plan.missing.push(("Text check".into(), ZooId::ModernBertChar.name().into()));
            }
        }
        plan
    }

    /// Pre-annotate these pages (by index) with the local models, one after another.
    pub fn pre_annotate(&mut self, pages: &[usize], ctx: &egui::Context) {
        if !self.cfg().model.enabled {
            self.error("AI is switched off for this project (Project settings → Model).");
            return;
        }
        let plan = self.pipeline_plan();
        if !plan.anything() && self.settings.pipeline.actions.is_empty() {
            self.error("No step of the pipeline can run: choose its models in AI → Pipeline…, and download what is missing in AI → Models….");
            self.pipeline.open = true;
            return;
        }
        let ids: Vec<String> = pages.iter().filter_map(|&i| self.pages().get(i).map(|p| p.page_id.clone())).collect();
        let fresh: Vec<String> = ids.into_iter().filter(|id| !self.pipeline.queue.contains(id) && self.pipeline.current.as_ref().is_none_or(|(c, _)| c != id)).collect();
        if fresh.is_empty() {
            return;
        }
        if !self.pipeline.busy() {
            self.pipeline.total = 0;
            self.pipeline.done = 0;
        }
        self.pipeline.total += fresh.len();
        let n = fresh.len();
        self.pipeline.queue.extend(fresh);
        let mut what = Vec::new();
        for (z, c) in &plan.hayai {
            what.push(format!("{} ({})", z.name(), c.join(", ")));
        }
        if plan.anime {
            what.push("AnimeText (text regions)".into());
        }
        if let Some(r) = plan.reader {
            what.push(r.name().to_string());
        }
        if let Some(r) = plan.second {
            what.push(format!("{} (second reading)", r.name()));
        }
        if plan.check {
            what.push("the text check".into());
        }
        let skipped = if plan.missing.is_empty() { String::new() } else { format!(" (not ready, skipped: {})", plan.missing.iter().map(|(s, m)| format!("{s} with {m}")).collect::<Vec<_>>().join(", ")) };
        self.flash(format!("Pre-annotating {n} page(s) with {} in the background{skipped}; keep working meanwhile", what.join(", then ")), ctx);
    }

    /// Pages no model has looked at yet.
    pub fn pre_annotate_todo(&mut self, ctx: &egui::Context) {
        // a page with no label at all is to do, even if a model looked at it before (its labels
        // may have been deleted)
        let todo: Vec<usize> = (0..self.pages().len()).filter(|&i| self.pages()[i].annotations.iter().all(|a| a.level == Level::Page)).collect();
        if todo.is_empty() {
            self.flash("Every page has labels already (use “this page” to run the models again on one)", ctx);
            return;
        }
        self.pre_annotate(&todo, ctx);
    }

    pub fn stop_pipeline(&mut self) {
        self.pipeline.queue.clear();
        self.pipeline.current = None;
        self.pipeline.waiting = false;
        self.worker.cancel();
        self.stop_model_masks();
    }

    /// Text lines of a page another model may read again: lines with text from a model, or all
    /// lines with text (`all`), without a second reading yet.
    pub fn second_reading_items(&self, page_idx: usize, by: Option<&str>, all: bool) -> Vec<(String, [P; 4], [u32; 2], bool)> {
        let Some(page) = self.pages().get(page_idx) else { return Vec::new() };
        page.annotations
            .iter()
            .filter(|a| matches!(a.level, Level::Line | Level::Word) && !a.text().trim().is_empty())
            .filter(|a| all || a.provenance.ai.as_ref().is_some_and(|x| by.is_none_or(|b| x.model == b)))
            .filter(|a| crate::assist::second_reading(page, a).is_none())
            .map(|a| {
                let (quad, size, flatten) = crate::assist::reading_quad(a);
                (a.id.clone(), quad, size, flatten)
            })
            .collect()
    }

    /// Have the reader that did not write a line's text read every line of this page again.
    pub fn second_reading_page(&mut self, ctx: &egui::Context) {
        let p = self.page;
        let (charspot, ppocr) = (self.usable(ZooId::Charspot), self.ppocr_usable());
        let items = self.second_reading_items(p, None, true);
        if items.is_empty() {
            self.flash("Every line with text already has a second reading", ctx);
            return;
        }
        // each line goes to the model that did not read it first
        let page = &self.pages()[p];
        let first_charspot = |id: &str| page.get(id).and_then(|a| a.provenance.ai.as_ref()).is_some_and(|x| x.model.to_lowercase().contains("charspot"));
        let (by_charspot, others): (Vec<_>, Vec<_>) = items.into_iter().partition(|it| first_charspot(&it.0));
        let mut sent = 0;
        if !by_charspot.is_empty() && ppocr {
            sent += by_charspot.len();
            self.ai_job_with(p, ai::JobKind::SecondReading { items: by_charspot }, Reader::PpOcr);
        }
        if !others.is_empty() && charspot {
            sent += others.len();
            self.ai_job_with(p, ai::JobKind::SecondReading { items: others }, Reader::Charspot);
        }
        if sent == 0 {
            self.error("A second reading needs both readers: charspot and PP-OCR (AI → Models…).");
        } else {
            self.flash(format!("A second model is reading {sent} line(s) again in the background"), ctx);
        }
    }

    /// The texts of a page for the text check: the lines of each text region or balloon in
    /// reading order (a line outside both is a text of its own). Only Japanese lines: the model
    /// knows no other language. `stale_only`: only texts with a line whose current text was not
    /// checked yet.
    pub fn text_check_groups(&self, page_idx: usize, stale_only: bool) -> Vec<Vec<(String, String, [P; 4])>> {
        let Some(page) = self.pages().get(page_idx) else { return Vec::new() };
        let japanese = |a: &Annotation| {
            let lang = a.transcription.as_ref().and_then(|t| t.language.as_deref()).unwrap_or("");
            (lang.is_empty() || lang.starts_with("ja")) && !a.text().chars().any(|c| ('\u{AC00}'..='\u{D7AF}').contains(&c) || ('\u{1100}'..='\u{11FF}').contains(&c) || ('\u{3130}'..='\u{318F}').contains(&c))
        };
        let mut lines: Vec<&Annotation> = page.annotations.iter().filter(|a| matches!(a.level, Level::Line | Level::Word) && !a.text().trim().is_empty() && japanese(a)).collect();
        lines.sort_by_cached_key(|a| crate::assist::reading_key(page, a));
        let mut groups: Vec<(String, Vec<&Annotation>)> = Vec::new();
        for a in lines {
            // the text a line belongs to: lines linked as one text, else its region or balloon,
            // else itself
            let chain = crate::assist::linked_text(page, &a.id);
            let key = if chain.len() > 1 { chain[0].clone() } else { a.parent.as_deref().filter(|p| page.get(p).is_some_and(|x| matches!(x.level, Level::Region | Level::Container))).unwrap_or(&a.id).to_string() };
            match groups.iter_mut().find(|g| g.0 == key) {
                Some(g) => g.1.push(a),
                None => groups.push((key, vec![a])),
            }
        }
        groups
            .into_iter()
            .filter(|(_, g)| !stale_only || g.iter().any(|a| crate::assist::text_check(page, a).is_none()))
            .map(|(_, g)| {
                g.into_iter()
                    .map(|a| {
                        let (lo, hi) = a.geometry.bounds();
                        let q = a.geometry.corners().unwrap_or([lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]]);
                        (a.id.clone(), a.text().to_string(), q)
                    })
                    .collect()
            })
            .collect()
    }

    /// Run the text check on the texts of this page that changed since their last check.
    pub fn text_check_page(&mut self, ctx: &egui::Context) {
        if !self.usable(ZooId::ModernBertChar) {
            self.error("The text check model is not ready: AI → Models… shows how to download and convert it.");
            self.models_ui.open = true;
            return;
        }
        let p = self.page;
        let groups = self.text_check_groups(p, true);
        if groups.is_empty() {
            self.flash("Every line's text was already checked as it is now", ctx);
            return;
        }
        let n: usize = groups.iter().map(|g| g.len()).sum();
        self.ai_job(p, ai::JobKind::TextCheck { groups });
        self.flash(format!("Checking the text of {n} line(s) in the background"), ctx);
    }

    /// The text check on every page, for texts not checked as they are now.
    pub fn text_check_all(&mut self, ctx: &egui::Context) {
        if !self.usable(ZooId::ModernBertChar) {
            self.error("The text check model is not ready: AI → Models… shows how to download and convert it.");
            self.models_ui.open = true;
            return;
        }
        let (mut pages, mut lines) = (0, 0);
        for i in 0..self.pages().len() {
            let groups = self.text_check_groups(i, true);
            if groups.is_empty() {
                continue;
            }
            pages += 1;
            lines += groups.iter().map(|g| g.len()).sum::<usize>();
            self.ai_job(i, ai::JobKind::TextCheck { groups });
        }
        if pages == 0 {
            self.flash("Every line's text was already checked as it is now", ctx);
        } else {
            self.flash(format!("Checking the text of {lines} line(s) on {pages} page(s) in the background"), ctx);
        }
    }

    /// The AI region tool: the dragged area becomes a text region (drawn by you) and charspot
    /// reads it into lines, text and character boxes.
    pub fn read_drawn_region(&mut self, lo: P, hi: P, ctx: &egui::Context) {
        if !self.usable(ZooId::Charspot) {
            self.error("Reading a region needs charspot v2 (muscgab/manga-ocr-charspot-v2-base, or another size): AI → Models… has it.");
            self.models_ui.open = true;
            return;
        }
        let (level, class) = (self.draw_level, self.draw_class.take());
        self.draw_level = Level::Region;
        let id = self.new_annotation(Geometry::Box { x: geom::r2(lo[0]), y: geom::r2(lo[1]), w: geom::r2(hi[0] - lo[0]), h: geom::r2(hi[1] - lo[1]), rotation_deg: 0.0 });
        (self.draw_level, self.draw_class) = (level, class);
        let Some(id) = id else { return };
        let p = self.page;
        self.ai_job_with(p, ai::JobKind::ReadBlocks { blocks: vec![(id, [lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]])] }, Reader::Charspot);
        self.flash("Text region added; charspot is reading it in the background…", ctx);
    }

    /// Move pre-annotation on: start the next step once the previous one has finished.
    pub fn pipeline_tick(&mut self, ctx: &egui::Context) {
        if self.pipeline.waiting {
            if self.worker.pending() > 0 || self.model_masks.busy > 0 {
                return;
            }
            // the last results may still be on their way: take them in before going on
            self.poll_ai(ctx);
            self.poll_model_masks(ctx);
            self.pipeline.waiting = false;
            self.pipeline_advance();
        }
        if self.pipeline.current.is_none() {
            let Some(pid) = self.pipeline.queue.pop_front() else { return };
            self.pipeline.current = Some((pid, Stage::Layout));
            self.pipeline.read_with = None;
        }
        // run steps until one needs to wait (skipped steps cost nothing)
        for _ in 0..5 {
            let Some((pid, stage)) = self.pipeline.current.clone() else { return };
            let Some(idx) = self.store.as_ref().and_then(|s| s.index_of(&pid)) else {
                self.pipeline.current = None;
                return;
            };
            if self.pipeline_step(idx, &pid, stage, ctx) {
                self.pipeline.waiting = true;
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                return;
            }
            self.pipeline_advance();
        }
    }

    fn pipeline_advance(&mut self) {
        let Some((pid, stage)) = self.pipeline.current.clone() else { return };
        match stage.next() {
            Some(s) => self.pipeline.current = Some((pid, s)),
            None => {
                self.pipeline.current = None;
                self.pipeline.done += 1;
                if !self.pipeline.busy() {
                    self.message = Some((format!("Pre-annotation finished on {} page(s): audit it in Review Mode (F6) or on the transcription sheet (F7)", self.pipeline.done), 0.0, false));
                }
            }
        }
    }

    /// Start one step on a page. Returns true when background work was started.
    fn pipeline_step(&mut self, idx: usize, pid: &str, stage: Stage, ctx: &egui::Context) -> bool {
        let steps = self.settings.pipeline.clone();
        let plan = self.pipeline_plan();
        match stage {
            Stage::Layout if !plan.hayai.is_empty() => {
                let (z, c) = plan.hayai[0].clone();
                self.find_with_hayai(z, vec![pid.to_string()], &c, ctx);
                true
            }
            Stage::Layout2 if plan.hayai.len() > 1 => {
                let (z, c) = plan.hayai[1].clone();
                self.find_with_hayai(z, vec![pid.to_string()], &c, ctx);
                true
            }
            Stage::Regions if plan.anime => {
                self.ai_job(idx, ai::JobKind::Blocks);
                true
            }
            Stage::Read if plan.reader.is_some() => {
                let page = &self.pages()[idx];
                let blocks: Vec<(String, [P; 4])> = page
                    .annotations
                    .iter()
                    .filter(|a| a.level == Level::Region && !page.annotations.iter().any(|l| matches!(l.level, Level::Line | Level::Word) && l.parent.as_deref() == Some(a.id.as_str())))
                    .map(|a| (a.id.clone(), crate::assist::reading_quad(a).0))
                    .collect();
                match plan.reader {
                    Some(Reader::Charspot) if !blocks.is_empty() => {
                        self.pipeline.read_with = Some(Reader::Charspot);
                        self.ai_job_with(idx, ai::JobKind::ReadBlocks { blocks }, Reader::Charspot);
                        true
                    }
                    _ => {
                        // lines already there (read before): the second reading still compares them
                        self.pipeline.read_with = Some(Reader::Charspot);
                        false
                    }
                }
            }
            Stage::Second if steps.second => {
                if plan.second.is_none() {
                    return false;
                }
                // every line with text PP-OCR has not read yet (charspot's, a person's)
                let items = self.second_reading_items(idx, None, true);
                let items: Vec<_> = {
                    let page = &self.pages()[idx];
                    let not_ppocr = |id: &str| !page.get(id).and_then(|a| a.provenance.ai.as_ref()).is_some_and(|x| { let m = x.model.to_lowercase(); m.contains("pp-ocr") || m.contains("ppocr") });
                    items.into_iter().filter(|it| not_ppocr(&it.0)).collect()
                };
                if items.is_empty() {
                    return false;
                }
                self.ai_job_with(idx, ai::JobKind::SecondReading { items }, Reader::PpOcr);
                true
            }
            Stage::Order if steps.order => {
                let dir = crate::assist::page_direction(self.store.as_ref().and_then(|s| s.entry(pid)).map(|e| &e.source), &self.cfg());
                self.op_on(idx, |p, cfg, _, _| crate::assist::apply_order(p, cfg, dir));
                false
            }
            Stage::Actions | Stage::Finish => {
                let at_end = stage == Stage::Finish;
                for a in steps.actions.iter().filter(|a| a.at_end == at_end) {
                    self.run_pipe_action(idx, pid, a.action);
                }
                false
            }
            Stage::Check if steps.check && plan.check => {
                let groups = self.text_check_groups(idx, true);
                if groups.is_empty() {
                    return false;
                }
                self.ai_job(idx, ai::JobKind::TextCheck { groups });
                true
            }
            _ => false,
        }
    }

    /// The pre-annotation entries of the AI menu.
    pub fn pipeline_menu(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let has = self.cur().is_some();
        let plan = self.pipeline_plan();
        let ready = plan.anything() || !self.settings.pipeline.actions.is_empty();
        if ui.add_enabled(has && ready, egui::Button::new(format!("Pre-annotate this page   {}", self.settings.shortcut("ai_page")))).on_hover_text("Runs the pipeline's steps in order on this page (AI → Pipeline… chooses them)").clicked() {
            let p = self.page;
            self.pre_annotate(&[p], ctx);
            ui.close();
        }
        if ui.add_enabled(has && ready, egui::Button::new("Pre-annotate every page without labels")).clicked() {
            self.pre_annotate_todo(ctx);
            ui.close();
        }
        if self.pipeline.busy() && ui.button("Stop pre-annotating").clicked() {
            self.stop_pipeline();
            ui.close();
        }
        if ui.button("Pipeline: steps and models…").on_hover_text("Which model finds panels, balloons, text regions and sound effects, which steps run, and in what order").clicked() {
            self.pipeline.open = true;
            ui.close();
        }
        ui.label(RichText::new(self.pipeline_summary(&plan)).color(MUTED).size(11.0));
    }

    pub fn pipeline_summary_text(&self, plan: &Plan) -> String {
        self.pipeline_summary(plan)
    }

    /// One line saying what the pipeline does.
    fn pipeline_summary(&self, plan: &Plan) -> String {
        let mut v = Vec::new();
        for (z, c) in &plan.hayai {
            v.push(format!("{}: {}", if *z == ZooId::HayaiSegL { "Hayai L" } else { "Hayai M" }, c.join(", ")));
        }
        if plan.anime {
            v.push("AnimeText: text regions".into());
        }
        if plan.reader.is_some() {
            v.push("charspot: lines".into());
        }
        if plan.second.is_some() {
            v.push("PP-OCR: second reading".into());
        }
        if self.settings.pipeline.order {
            v.push("reading order".into());
        }
        if plan.check {
            v.push("text check".into());
        }
        for a in &self.settings.pipeline.actions {
            v.push(a.action.name().split_whitespace().take(3).collect::<Vec<_>>().join(" ").to_lowercase());
        }
        if v.is_empty() { "Nothing to run: choose steps in Pipeline…".into() } else { v.join(" → ") }
    }

    /// The pipeline window: each step in its order, the model that does it (or off), and whether
    /// that model is ready on this computer.
    pub(super) fn pipeline_window(&mut self, ctx: &egui::Context) {
        if !self.pipeline.open {
            return;
        }
        let mut open = true;
        let mut s = self.settings.pipeline.clone();
        let plan = self.pipeline_plan();
        let mut models = false;
        egui::Window::new("Pre-annotation pipeline").open(&mut open).default_width(640.0).default_pos([220.0, 90.0]).show(ctx, |ui| {
            ui.label(RichText::new("The steps run in this order on each page; every result is a proposal you review. Instance masks are not part of it: they come at the end, for text only (Mask tab or the Masks review pass).").color(MUTED).size(11.0));
            ui.add_space(4.0);
            let ready = |app: &App, z: ZooId| app.usable(z);
            let status = |ui: &mut Ui, ok: bool, what: &str| {
                if ok {
                    ui.label(RichText::new(format!("✔ {what}")).color(GOOD).size(11.0));
                } else {
                    ui.label(RichText::new(format!("✖ {what} is not ready")).color(WARN).size(11.0));
                }
            };
            egui::Grid::new("pipeline-steps").num_columns(3).spacing([12.0, 6.0]).striped(true).show(ui, |ui| {
                ui.label(RichText::new("1. Layout").strong());
                ui.label(RichText::new("Which model finds each kind of label").color(MUTED).size(11.0));
                ui.end_row();
                for f in Find::ALL {
                    ui.label(format!("    {}", f.name()));
                    let cur = s.model_for(f);
                    let mut pick = cur;
                    egui::ComboBox::from_id_salt(("find", f.name())).width(230.0).selected_text(cur.map(|z| z.name()).unwrap_or("off")).show_ui(ui, |ui| {
                        for &z in f.choices() {
                            ui.selectable_value(&mut pick, Some(z), z.name());
                        }
                        ui.selectable_value(&mut pick, None, "off");
                    });
                    if pick != cur {
                        s.set_model(f, pick);
                    }
                    match cur {
                        Some(z) => status(ui, ready(self, z), z.name()),
                        None => {
                            ui.label("");
                        }
                    }
                    ui.end_row();
                }
                ui.label(RichText::new("2. Lines, text and characters").strong());
                ui.checkbox(&mut s.read, "charspot reads each text region").on_hover_text("Lines come from the character boxes and their reading order");
                if s.read {
                    status(ui, ready(self, ZooId::Charspot), ZooId::Charspot.name());
                } else {
                    ui.label("");
                }
                ui.end_row();
                ui.label("    Its lines");
                ui.checkbox(&mut s.model_lines, "keep the lines charspot makes").on_hover_text("Off: only its character boxes are kept, in their text regions; make the lines from them once they are reviewed (Review step “Lines from the character boxes”, or right-click a region)");
                ui.label("");
                ui.end_row();
                ui.label("    Fit the boxes to the ink");
                ui.checkbox(&mut s.fit, "as they arrive").on_hover_text("Line and character boxes from the models grow over clipped strokes or shrink to them");
                ui.label("");
                ui.end_row();
                ui.label(RichText::new("3. Second reading").strong());
                ui.checkbox(&mut s.second, "PP-OCR reads every line again").on_hover_text("Less accurate: its reading is compared and offered, never used as the text");
                if s.second {
                    status(ui, plan.second.is_some(), Reader::PpOcr.name());
                } else {
                    ui.label("");
                }
                ui.end_row();
                ui.label(RichText::new("4. Reading order").strong());
                ui.checkbox(&mut s.order, "suggested by rules inside each parent");
                ui.label("");
                ui.end_row();
                ui.label(RichText::new("5. Text check").strong());
                ui.checkbox(&mut s.check, "ModernBERT doubts unlikely characters").on_hover_text("Optional; needs its own model, converted once");
                if s.check {
                    status(ui, ready(self, ZooId::ModernBertChar), ZooId::ModernBertChar.name());
                } else {
                    ui.label("");
                }
                ui.end_row();
            });
            ui.add_space(6.0);
            ui.label(RichText::new("Steps without a model").strong());
            ui.label(RichText::new("The same as the menu actions, on each page; tick those to run, choose when, and arrange them (they run top to bottom).").color(MUTED).size(11.0));
            // the enabled ones in their order, then the others
            let mut list: Vec<(PipeAction, Option<bool>)> = s.actions.iter().map(|a| (a.action, Some(a.at_end))).collect();
            for a in PipeAction::ALL {
                if !list.iter().any(|x| x.0 == a) {
                    list.push((a, None));
                }
            }
            let mut changed = false;
            let mut mv: Option<(usize, i32)> = None;
            egui::Grid::new("pipeline-actions").num_columns(3).spacing([10.0, 4.0]).show(ui, |ui| {
                for (k, (a, when)) in list.iter_mut().enumerate() {
                    let mut on = when.is_some();
                    if ui.checkbox(&mut on, a.name()).changed() {
                        *when = if on { Some(false) } else { None };
                        changed = true;
                    }
                    if let Some(at_end) = when {
                        ui.horizontal(|ui| {
                            changed |= ui.selectable_value(at_end, false, "after the reading").changed();
                            changed |= ui.selectable_value(at_end, true, "at the end").changed();
                        });
                        ui.horizontal(|ui| {
                            if ui.small_button("↑").on_hover_text("Earlier").clicked() {
                                mv = Some((k, -1));
                            }
                            if ui.small_button("↓").on_hover_text("Later").clicked() {
                                mv = Some((k, 1));
                            }
                        });
                    } else {
                        ui.label("");
                        ui.label("");
                    }
                    ui.end_row();
                }
            });
            if let Some((k, d)) = mv {
                let j = k as i32 + d;
                let enabled = list.iter().filter(|x| x.1.is_some()).count() as i32;
                if j >= 0 && j < enabled {
                    list.swap(k, j as usize);
                    changed = true;
                }
            }
            if changed {
                s.actions = list.iter().filter_map(|(a, w)| w.map(|at_end| StepAction { action: *a, at_end })).collect();
            }
            ui.add_space(4.0);
            ui.label(RichText::new(format!("Runs: {}", self.pipeline_summary(&plan))).size(11.5));
            ui.horizontal(|ui| {
                if !plan.missing.is_empty() && ui.button("Models… (download or convert what is missing)").clicked() {
                    models = true;
                }
                if ui.button("Back to the default pipeline").clicked() {
                    s = Steps::default();
                }
            });
        });
        if models {
            self.models_ui.open = true;
        }
        self.pipeline.open = open;
        if s != self.settings.pipeline {
            self.settings.pipeline = s;
            self.settings.save();
        }
    }

    /// Run a step without a model on a page (one undo step for that page). Returns how many
    /// labels it changed or added.
    pub fn run_pipe_action(&mut self, idx: usize, pid: &str, a: PipeAction) -> usize {
        let img = match a {
            PipeAction::FitBoxes | PipeAction::FindRuby => self.page_image(pid),
            _ => None,
        };
        let max_deg = self.cfg().quick.straighten_max_deg;
        self.op_on(idx, move |p, cfg, user, now| match a {
            PipeAction::LinesFromChars => crate::assist::lines_from_chars(p, None, cfg, user, now),
            PipeAction::GroupLines => {
                let sugg = crate::assist::suggest_regions(p);
                sugg.iter().map(|s| crate::assist::make_region(p, s, user, now)).count()
            }
            PipeAction::FitBoxes => {
                let Some(img) = img else { return 0 };
                let ids: Vec<String> = p.annotations.iter().filter(|a| matches!(a.level, Level::Line | Level::Word | Level::Char) && a.review.gold.is_none() && !a.review.approvals.iter().any(|x| x.invalidated.is_none())).map(|a| a.id.clone()).collect();
                crate::assist::fit_labels(p, &img, &ids)
            }
            PipeAction::FindRuby => {
                let Some(img) = img else { return 0 };
                let regions = crate::ruby::candidate_regions(p);
                let found: Vec<(String, Vec<crate::ruby::RubyBox>)> = regions.iter().map(|r| (r.clone(), crate::ruby::find(p, r, &img))).collect();
                found.iter().map(|(r, boxes)| crate::ruby::add(p, r, boxes, user, now)).sum()
            }
            PipeAction::ProposeChars => {
                let ids: Vec<String> = p.annotations.iter().filter(|a| matches!(a.level, Level::Line | Level::Word) && !a.text().trim().is_empty() && !p.annotations.iter().any(|c| c.level == Level::Char && c.parent.as_deref() == Some(a.id.as_str()))).map(|a| a.id.clone()).collect();
                ids.iter().map(|id| crate::assist::regenerate_chars_split(p, id, cfg, user, now, None).0).sum()
            }
            PipeAction::Straighten => {
                let mut n = 0;
                for x in p.annotations.iter_mut() {
                    if let Some(g) = crate::assist::straighten(&x.geometry, max_deg) {
                        x.geometry = g;
                        n += 1;
                    }
                }
                n
            }
            PipeAction::QuadsToBoxes => {
                let mut n = 0;
                for x in p.annotations.iter_mut() {
                    if let Some(g) = crate::assist::quad_to_box(&x.geometry) {
                        x.geometry = g;
                        n += 1;
                    }
                }
                n
            }
            PipeAction::OutlineRegions | PipeAction::OutlineLines => {
                let level = if a == PipeAction::OutlineRegions { Level::Region } else { Level::Line };
                let snapshot = p.clone();
                let mut n = 0;
                for x in p.annotations.iter_mut().filter(|x| x.level == level && !matches!(x.geometry, Geometry::Polygon { .. })) {
                    let g = if level == Level::Region { crate::assist::outline_lines(&snapshot, x, 3.0) } else { crate::assist::outline_chars(&snapshot, x, 1.0) };
                    if let Some(g) = g {
                        x.geometry = g;
                        n += 1;
                    }
                }
                n
            }
        })
        .unwrap_or(0)
    }

    /// Progress of pre-annotation, for the top bar.
    pub fn pipeline_status(&self) -> Option<String> {
        let (pid, stage) = self.pipeline.current.as_ref()?;
        let name = self.store.as_ref().and_then(|s| s.entry(pid)).map(|e| e.image.rsplit('/').next().unwrap_or(&e.image).to_string()).unwrap_or_else(|| pid.clone());
        Some(format!("Page {} of {} ({name}): {}", self.pipeline.done + 1, self.pipeline.total.max(1), stage.name()))
    }
}
