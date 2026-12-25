//! Pre-annotation with the local models in one go. For each page, in order:
//!
//! 1. **Layout**: panels, balloons, text regions and sound effects (Hayai, with instance masks;
//!    else Koharu layout; else AnimeText text blocks).
//! 2. **Reading**: charspot reads each text region's crop: its lines (inferred from the
//!    character boxes and their reading order), their text and one box per character.
//! 3. **Second reading**: PP-OCR, less accurate, reads every line again so the audit can tell
//!    where two independent models agree and where they differ (its reading becomes an
//!    alternative, never the text).
//! 4. **Reading order** suggested inside each parent.
//! 5. **Text check** (optional, off by default): a language model trained on manga dialogue
//!    points out characters that look wrong in their sentence (`textcheck.rs`); nothing is
//!    changed, the audit shows the doubts.
//!
//! Each step waits for the previous one (the AI worker and the mask model run in the
//! background); everything they make is a proposal, one undo step per model run.

use std::collections::VecDeque;

use super::*;
use crate::zoo::ZooId;
use eframe::egui::RichText;

/// Which steps pre-annotation runs (remembered in the settings).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Steps {
    #[serde(default = "yes")]
    pub layout: bool,
    #[serde(default = "yes")]
    pub read: bool,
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
}

impl Default for Steps {
    fn default() -> Self {
        Steps { layout: true, read: true, second: true, order: true, check: false, fit: true }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Layout,
    Read,
    Second,
    Order,
    Check,
}

impl Stage {
    fn next(self) -> Option<Stage> {
        match self {
            Stage::Layout => Some(Stage::Read),
            Stage::Read => Some(Stage::Second),
            Stage::Second => Some(Stage::Order),
            Stage::Order => Some(Stage::Check),
            Stage::Check => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Stage::Layout => "finding panels, balloons and text",
            Stage::Read => "reading the lines",
            Stage::Second => "second reading",
            Stage::Order => "reading order",
            Stage::Check => "text check",
        }
    }
}

/// The model each step would use on this computer, or why the step is skipped.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub layout: Option<ZooId>,
    pub reader: Option<Reader>,
    pub second: Option<Reader>,
    /// The text check model is converted and ready.
    pub check: bool,
}

#[derive(Default)]
pub struct Pipeline {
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

    /// What pre-annotation would run here.
    pub fn pipeline_plan(&self) -> Plan {
        let layout = [ZooId::HayaiSeg, ZooId::KoharuLayout, ZooId::AnimeText].into_iter().find(|&z| self.usable(z));
        let charspot = self.usable(ZooId::Charspot);
        let ppocr = self.ppocr_usable();
        // charspot reads the text regions the layout model found; PP-OCR, less accurate, only
        // reads the lines a second time for the audit
        let reader = (charspot && layout.is_some()).then_some(Reader::Charspot);
        let second = (reader.is_some() && ppocr).then_some(Reader::PpOcr);
        Plan { layout, reader, second, check: self.usable(ZooId::ModernBertChar) }
    }

    /// Pre-annotate these pages (by index) with the local models, one after another.
    pub fn pre_annotate(&mut self, pages: &[usize], ctx: &egui::Context) {
        if !self.cfg().model.enabled {
            self.error("AI is switched off for this project (Project settings → Model).");
            return;
        }
        let plan = self.pipeline_plan();
        if plan.layout.is_none() && plan.reader.is_none() {
            self.error("No local model is ready: AI → Models… shows what to download or install.");
            self.models_ui.open = true;
            return;
        }
        if plan.reader.is_none() && self.settings.pipeline.read {
            let why = if plan.layout.is_none() { "a layout model (Hayai) to find the text regions" } else { "charspot (muscgab/manga-ocr-charspot-base)" };
            self.flash(format!("Lines and text need {why}: AI → Models… has it. The other steps run now."), ctx);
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
        if let Some(z) = plan.layout.filter(|_| self.settings.pipeline.layout) {
            what.push(z.name().to_string());
        }
        if let Some(r) = plan.reader.filter(|_| self.settings.pipeline.read) {
            what.push(r.name().to_string());
        }
        if let Some(r) = plan.second.filter(|_| self.settings.pipeline.second) {
            what.push(format!("{} (second reading)", r.name()));
        }
        if plan.check && self.settings.pipeline.check {
            what.push("the text check".into());
        }
        self.flash(format!("Pre-annotating {n} page(s) with {} in the background; keep working meanwhile", what.join(", then ")), ctx);
    }

    /// Pages no model has looked at yet.
    pub fn pre_annotate_todo(&mut self, ctx: &egui::Context) {
        let todo: Vec<usize> = (0..self.pages().len()).filter(|&i| self.pages()[i].inference_runs.iter().all(|r| !matches!(r.scope, RunScope::Page))).collect();
        if todo.is_empty() {
            self.flash("Every page was pre-annotated already (use “this page” to run the models again on one)", ctx);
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
                let (quad, size) = match (&a.rectification, a.geometry.corners()) {
                    (Some(r), _) => (r.source, r.target_size),
                    (_, Some(q)) => (q, {
                        let (w, h) = geom::proposed_size(&q);
                        [w, h]
                    }),
                    _ => {
                        let (lo, hi) = a.geometry.bounds();
                        let q = [lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]];
                        let (w, h) = geom::proposed_size(&q);
                        (q, [w, h])
                    }
                };
                (a.id.clone(), quad, size, true)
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
            // the text a line belongs to: its region or balloon, else itself
            let key = a.parent.as_deref().filter(|p| page.get(p).is_some_and(|x| matches!(x.level, Level::Region | Level::Container))).unwrap_or(&a.id).to_string();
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
            self.error("Reading a region needs charspot (muscgab/manga-ocr-charspot-base): AI → Models… has it.");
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
            Stage::Layout if steps.layout => match plan.layout {
                Some(ZooId::HayaiSeg) => {
                    self.start_masks(vec![pid.to_string()], super::model_masks::Target::Page, true, ctx);
                    true
                }
                Some(ZooId::KoharuLayout) => {
                    self.ai_job(idx, ai::JobKind::Layout);
                    true
                }
                Some(ZooId::AnimeText) => {
                    self.ai_job(idx, ai::JobKind::Blocks);
                    true
                }
                _ => false,
            },
            Stage::Read if steps.read => {
                let page = &self.pages()[idx];
                let blocks: Vec<(String, [P; 4])> = page
                    .annotations
                    .iter()
                    .filter(|a| a.level == Level::Region && !page.annotations.iter().any(|l| matches!(l.level, Level::Line | Level::Word) && l.parent.as_deref() == Some(a.id.as_str())))
                    .map(|a| {
                        let (lo, hi) = a.geometry.bounds();
                        (a.id.clone(), [lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]])
                    })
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
        let ready = plan.layout.is_some() || plan.reader.is_some();
        if ui.add_enabled(has && ready, egui::Button::new(format!("Pre-annotate this page   {}", self.settings.shortcut("ai_page")))).on_hover_text("Runs the local models below in order on this page").clicked() {
            let p = self.page;
            self.pre_annotate(&[p], ctx);
            ui.close();
        }
        if ui.add_enabled(has && ready, egui::Button::new("Pre-annotate every page not done yet")).clicked() {
            self.pre_annotate_todo(ctx);
            ui.close();
        }
        if self.pipeline.busy() && ui.button("Stop pre-annotating").clicked() {
            self.stop_pipeline();
            ui.close();
        }
        let step = |ui: &mut Ui, on: &mut bool, what: &str, model: Option<String>| {
            ui.horizontal(|ui| {
                ui.checkbox(on, what);
                match model {
                    Some(m) => ui.label(RichText::new(m).color(GOOD).size(11.0)),
                    None => ui.label(RichText::new("no model ready").color(MUTED).size(11.0)),
                };
            });
        };
        let mut s = self.settings.pipeline.clone();
        ui.label(RichText::new("Steps").color(MUTED).size(11.0));
        step(ui, &mut s.layout, "Panels, balloons, text regions", plan.layout.map(|z| z.name().to_string()));
        step(ui, &mut s.read, "Lines, text, characters (from each text region)", plan.reader.map(|r| r.name().to_string()));
        step(ui, &mut s.second, "Second reading (to audit)", plan.second.map(|r| format!("{} (less accurate: compared, never used as the text)", r.name())));
        step(ui, &mut s.order, "Reading order", Some("rules".into()));
        step(ui, &mut s.check, "Text check (optional)", plan.check.then(|| "ModernBERT manga characters".to_string()));
        step(ui, &mut s.fit, "Fit the models' line and character boxes to the ink", Some("as they arrive".into()));
        if s != self.settings.pipeline {
            self.settings.pipeline = s;
            self.settings.save();
        }
    }

    /// Progress of pre-annotation, for the top bar.
    pub fn pipeline_status(&self) -> Option<String> {
        let (pid, stage) = self.pipeline.current.as_ref()?;
        let name = self.store.as_ref().and_then(|s| s.entry(pid)).map(|e| e.image.rsplit('/').next().unwrap_or(&e.image).to_string()).unwrap_or_else(|| pid.clone());
        Some(format!("Page {} of {} ({name}): {}", self.pipeline.done + 1, self.pipeline.total.max(1), stage.name()))
    }
}
