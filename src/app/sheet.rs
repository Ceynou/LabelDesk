//! The transcription sheet: every text line of a page at once, each crop next to its text, so a
//! person can audit what the models read in one look instead of one line at a time.
//!
//! Lines two independent models read the same way start ticked; the person unticks or fixes
//! what is wrong (typing a correction ticks it) and confirms the ticked ones together. Lines
//! where the models differ start unticked, with the other reading one click away. When the
//! optional text check ran, the characters it doubts are marked in red and its suggestion is one
//! click away too; a line it doubts never starts ticked. Characters the reading model was unsure
//! of are marked in orange, and the least sure lines come first.


use std::collections::BTreeSet;

use super::*;
use crate::assist::{SecondReading, Sureness, TextCheck, second_reading};
use eframe::egui::{FontId, RichText, pos2};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SheetFilter {
    ToCheck,
    Differ,
    Unsure,
    Doubtful,
    Agree,
    All,
}

impl SheetFilter {
    const ALL: [SheetFilter; 6] = [SheetFilter::ToCheck, SheetFilter::Differ, SheetFilter::Unsure, SheetFilter::Doubtful, SheetFilter::Agree, SheetFilter::All];
    fn name(self) -> &'static str {
        match self {
            SheetFilter::ToCheck => "To check",
            SheetFilter::Differ => "Models differ",
            SheetFilter::Unsure => "Model unsure",
            SheetFilter::Doubtful => "Text check doubts",
            SheetFilter::Agree => "Models agree",
            SheetFilter::All => "All, checked too",
        }
    }
}

pub struct SheetUi {
    pub open: bool,
    pub filter: SheetFilter,
    /// Ticked lines (correct as shown), per page; filled in when a page is first shown.
    pub ticked: BTreeSet<String>,
    /// The page the ticks were made for.
    page: Option<String>,
    /// Text being typed into a card (saved when the field is left).
    editing: HashMap<String, String>,
    /// Least sure lines first (otherwise reading order).
    pub least_sure_first: bool,
}

impl Default for SheetUi {
    fn default() -> Self {
        SheetUi { open: false, filter: SheetFilter::ToCheck, ticked: BTreeSet::new(), page: None, editing: HashMap::new(), least_sure_first: true }
    }
}

/// One line of the sheet.
#[derive(Clone, Debug)]
pub struct Row {
    pub id: String,
    pub text: String,
    pub bounds: (P, P),
    pub vertical: bool,
    pub checked: bool,
    pub score: Option<f64>,
    pub second: Option<SecondReading>,
    /// The text check of the current text, when it ran.
    pub check: Option<TextCheck>,
    /// How sure the reading model was of its characters.
    pub sure: Sureness,
    /// How much it needs a look (`assist::doubt`), with the reasons.
    pub doubt: f64,
    pub why: Vec<&'static str>,
}

impl Row {
    fn doubtful(&self) -> bool {
        self.check.as_ref().is_some_and(|c| c.doubtful())
    }
    fn unsure(&self) -> bool {
        self.sure.weakest.is_some_and(|w| w < crate::assist::WEAK_CHAR)
    }
    /// Starts ticked: two models read it the same way, the reading model was sure of every
    /// character, and the text check, if it ran, has no doubt.
    fn trusted(&self) -> bool {
        !self.checked && !self.text.trim().is_empty() && self.second.as_ref().is_some_and(|s| s.agrees) && !self.doubtful() && self.sure.weakest.is_none_or(|w| w >= crate::assist::SURE_LINE)
    }
}

/// The text lines of a page in reading order, with what the audit needs to know.
pub fn rows(page: &PageFile) -> Vec<Row> {
    let mut v: Vec<&Annotation> = page.annotations.iter().filter(|a| matches!(a.level, Level::Line | Level::Word) && a.transcription.is_some()).collect();
    v.sort_by_cached_key(|a| crate::assist::reading_key(page, a));
    v.into_iter()
        .map(|a| {
            let b = a.geometry.bounds();
            let (doubt, why) = crate::assist::doubt(page, a);
            let vertical = a.transcription.as_ref().is_some_and(|t| t.writing_mode == WritingMode::VerticalRl || t.writing_mode == WritingMode::VerticalLr) || (b.1[1] - b.0[1]) > (b.1[0] - b.0[0]) * 1.5;
            Row {
                id: a.id.clone(),
                text: a.text().to_string(),
                bounds: b,
                vertical,
                checked: a.checks.get("transcription").is_some_and(|c| c.state == CheckState::Confirmed),
                score: a.provenance.ai.as_ref().and_then(|x| x.recognition_score),
                second: second_reading(page, a),
                check: crate::assist::text_check(page, a),
                sure: crate::assist::sureness(page, a),
                doubt,
                why,
            }
        })
        .collect()
}

fn keeps(f: SheetFilter, r: &Row) -> bool {
    match f {
        SheetFilter::ToCheck => !r.checked,
        SheetFilter::Differ => !r.checked && r.second.as_ref().is_some_and(|s| !s.agrees),
        SheetFilter::Unsure => !r.checked && r.unsure(),
        SheetFilter::Doubtful => !r.checked && r.doubtful(),
        SheetFilter::Agree => !r.checked && r.second.as_ref().is_some_and(|s| s.agrees) && !r.doubtful(),
        SheetFilter::All => true,
    }
}

impl App {
    /// Mark these lines' transcriptions as checked on the sheet (one undo step).
    pub fn sheet_confirm(&mut self, ids: &[String]) -> usize {
        let ids: Vec<String> = ids.to_vec();
        self.op(move |p, _, user, now| {
            let mut n = 0;
            for id in &ids {
                if let Some(a) = p.get_mut(id) {
                    crate::assist::set_check(a, "transcription", CheckState::Confirmed, user, now, "checked on the transcription sheet", true);
                    n += 1;
                }
            }
            n
        })
        .unwrap_or(0)
    }

    /// Replace a line's text (a person's correction).
    pub fn sheet_set_text(&mut self, id: &str, text: &str) {
        let (id, text) = (id.to_string(), text.to_string());
        self.op(move |p, _, _, _| {
            if let Some(t) = p.get_mut(&id).and_then(|a| a.transcription.as_mut()) {
                t.text = text;
            }
        });
    }

    /// Tick what starts ticked on a page: lines two models read the same way (and the text check
    /// does not doubt).
    fn sheet_prepare(&mut self) {
        let pid = self.cur_id();
        if self.sheet.page == pid {
            return;
        }
        self.sheet.page = pid;
        self.sheet.editing.clear();
        self.sheet.ticked = self.cur().map(|p| rows(p).into_iter().filter(|r| r.trusted()).map(|r| r.id).collect()).unwrap_or_default();
    }

    pub(super) fn sheet_window(&mut self, ctx: &egui::Context) {
        if !self.sheet.open || self.cur().is_none() {
            return;
        }
        self.sheet_prepare();
        let mut open = true;
        egui::Window::new("Transcription sheet").open(&mut open).default_size([1040.0, 720.0]).default_pos([140.0, 70.0]).show(ctx, |ui| self.sheet_body(ui, ctx));
        self.sheet.open = open;
    }

    fn sheet_body(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let Some(page) = self.cur().cloned() else { return };
        let all = rows(&page);
        let doubtful = all.iter().filter(|r| !r.checked && r.doubtful()).count();
        let unsure = all.iter().filter(|r| !r.checked && r.unsure()).count();
        let unchecked_text = all.iter().any(|r| !r.text.trim().is_empty() && r.check.is_none());
        let (agree, differ, none, done) = (
            all.iter().filter(|r| r.trusted()).count(),
            all.iter().filter(|r| !r.checked && r.second.as_ref().is_some_and(|s| !s.agrees)).count(),
            all.iter().filter(|r| !r.checked && r.second.is_none()).count(),
            all.iter().filter(|r| r.checked).count(),
        );
        ui.horizontal_wrapped(|ui| {
            if ui.small_button("◀").on_hover_text("Previous page").clicked() {
                let p = self.page.saturating_sub(1);
                self.go_to(p);
            }
            ui.label(RichText::new(format!("Page {} of {}", self.page + 1, self.pages().len())).strong());
            if ui.small_button("▶").on_hover_text("Next page").clicked() {
                let p = self.page + 1;
                self.go_to(p);
            }
            ui.separator();
            ui.label(RichText::new(format!("{done} of {} checked", all.len())).color(if done == all.len() && done > 0 { GOOD } else { MUTED }));
            ui.label(RichText::new(format!("· {agree} agree")).color(GOOD));
            ui.label(RichText::new(format!("· {differ} differ")).color(WARN));
            ui.label(RichText::new(format!("· {none} read once")).color(MUTED));
            if none > 0 && ui.small_button("Read them a second time").on_hover_text("The other local reader reads these lines again").clicked() {
                self.second_reading_page(ctx);
            }
            if unsure > 0 {
                ui.label(RichText::new(format!("· {unsure} with unsure characters")).color(UNSURE));
            }
            if doubtful > 0 {
                ui.label(RichText::new(format!("· {doubtful} doubted by the text check")).color(WARN));
            }
            if unchecked_text && ui.small_button("Check the text").on_hover_text("Optional: a language model trained on manga dialogue points out characters that look wrong in their sentence (AI → Models… has it)").clicked() {
                self.text_check_page(ctx);
            }
        });
        ui.horizontal(|ui| {
            for f in SheetFilter::ALL {
                if ui.selectable_label(self.sheet.filter == f, f.name()).clicked() {
                    self.sheet.filter = f;
                }
            }
            ui.separator();
            ui.checkbox(&mut self.sheet.least_sure_first, "Least sure first").on_hover_text("Lines the readers disagree on, the text check doubts, or the model was unsure of come first; otherwise reading order");
        });
        ui.label(RichText::new("Compare each picture with its text. Ticked lines are confirmed together; untick what is wrong, or type the right text (that ticks it). Click a picture to open the line on the page.").color(MUTED).size(11.0));
        ui.separator();
        let mut shown: Vec<Row> = all.into_iter().filter(|r| keeps(self.sheet.filter, r)).collect();
        if self.sheet.least_sure_first {
            // stable: equally sure lines stay in reading order
            shown.sort_by(|a, b| b.doubt.total_cmp(&a.doubt));
        }
        let tex = self.page_texture(ctx, &page.page_id);
        let (iw, ih) = (page.image.width as f32, page.image.height as f32);
        let ticked_here: Vec<String> = shown.iter().filter(|r| self.sheet.ticked.contains(&r.id) && !r.checked).map(|r| r.id.clone()).collect();
        let footer_h = 44.0;
        let mut open_line = None;
        let mut set_text: Option<(String, String)> = None;
        egui::ScrollArea::vertical().id_salt("sheet-scroll").max_height((ui.available_height() - footer_h).max(120.0)).auto_shrink([false, false]).show(ui, |ui| {
            if shown.is_empty() {
                ui.label(RichText::new("Nothing to show here: every line in this list is checked (try another filter or page).").color(MUTED));
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                for r in &shown {
                    let (lo, hi) = r.bounds;
                    let (bw, bh) = ((hi[0] - lo[0]).max(1.0) as f32, (hi[1] - lo[1]).max(1.0) as f32);
                    // pictures at a readable size: columns up to 240 px tall, rows up to 380 px wide
                    let s = if r.vertical { (240.0 / bh).min(4.0) } else { (380.0 / bw).min(70.0 / bh).min(4.0) };
                    let pic = vec2(bw * s, bh * s);
                    let ticked = self.sheet.ticked.contains(&r.id);
                    let border = if r.checked {
                        GOOD
                    } else if ticked {
                        Color32::from_rgb(90, 170, 110)
                    } else if r.second.as_ref().is_some_and(|x| !x.agrees) || r.doubtful() {
                        WARN
                    } else if r.unsure() {
                        UNSURE
                    } else {
                        Color32::from_gray(80)
                    };
                    egui::Frame::group(ui.style()).stroke(Stroke::new(if ticked || r.checked { 2.0 } else { 1.0 }, border)).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
                        ui.set_max_width(if r.vertical { pic.x + 170.0 } else { pic.x.max(260.0) });
                        let layout = if r.vertical { egui::Layout::left_to_right(egui::Align::Min) } else { egui::Layout::top_down(egui::Align::Min) };
                        ui.with_layout(layout, |ui| {
                            let (rect, resp) = ui.allocate_exact_size(pic, egui::Sense::click());
                            match &tex {
                                Some(t) => {
                                    let uv = Rect::from_min_max(pos2(lo[0] as f32 / iw, lo[1] as f32 / ih), pos2(hi[0] as f32 / iw, hi[1] as f32 / ih));
                                    ui.painter().image(t.id(), rect, uv, Color32::WHITE);
                                }
                                None => {
                                    ui.painter().rect_filled(rect, 0.0, Color32::from_gray(60));
                                }
                            }
                            if resp.on_hover_text("Open this line on the page").clicked() {
                                open_line = Some(r.id.clone());
                            }
                            ui.vertical(|ui| {
                                // the text the way it is printed: columns stacked, rows as they are
                                let flags: &[crate::textcheck::Flag] = r.check.as_ref().map(|c| c.flags.as_slice()).unwrap_or(&[]);
                                if r.text.trim().is_empty() {
                                    ui.label(RichText::new("(no text)").color(BAD));
                                } else {
                                    let resp = ui.label(marked_text(&r.text, flags, &r.sure.weak, r.vertical, 20.0));
                                    if !r.why.is_empty() {
                                        resp.on_hover_text(format!("Needs a look: {}", r.why.join(", ")));
                                    }
                                }
                                let buf = self.sheet.editing.entry(r.id.clone()).or_insert_with(|| r.text.clone());
                                let te = ui.add(egui::TextEdit::singleline(buf).desired_width(150.0).font(egui::TextStyle::Body).hint_text("correct text"));
                                if te.lost_focus() && *buf != r.text {
                                    set_text = Some((r.id.clone(), buf.clone()));
                                }
                                match &r.second {
                                    Some(sr) if sr.agrees => {
                                        ui.label(RichText::new(format!("✔ {} reads the same", short_model(&sr.model))).color(GOOD).size(11.0));
                                    }
                                    Some(sr) => {
                                        ui.label(RichText::new(format!("≠ {} reads:", short_model(&sr.model))).color(WARN).size(11.0));
                                        if ui.button(RichText::new(if sr.text.is_empty() { "(nothing)".to_string() } else { sr.text.clone() }).size(15.0)).on_hover_text("Use this reading").clicked() {
                                            set_text = Some((r.id.clone(), sr.text.clone()));
                                        }
                                    }
                                    None => {
                                        ui.label(RichText::new("read by one model").color(MUTED).size(11.0));
                                    }
                                }
                                match &r.check {
                                    Some(c) if c.doubtful() => {
                                        if let Some(t) = check_doubts(ui, &r.text, c) {
                                            set_text = Some((r.id.clone(), t));
                                        }
                                    }
                                    Some(_) => {
                                        ui.label(RichText::new("✔ text check: plausible").color(MUTED).size(10.5));
                                    }
                                    None => {}
                                }
                                if let Some(w) = r.sure.weakest {
                                    let c = if w >= crate::assist::SURE_LINE { GOOD } else if w >= crate::assist::WEAK_CHAR { WARN } else { UNSURE };
                                    let least = r.sure.weak.iter().min_by(|a, b| a.1.total_cmp(&b.1)).and_then(|(i, _)| { use unicode_segmentation::UnicodeSegmentation; r.text.graphemes(true).nth(*i) });
                                    let t = match least {
                                        Some(g) => format!("least sure: “{g}” {:.0}%", w * 100.0),
                                        None => format!("model sure at {:.0}% or more", (w * 100.0).floor()),
                                    };
                                    ui.label(RichText::new(t).color(c).size(10.5)).on_hover_text("The reading model's score of its least sure character in this line");
                                } else if let Some(sc) = r.score {
                                    let c = if sc >= 0.9 { GOOD } else if sc >= 0.6 { WARN } else { BAD };
                                    ui.label(RichText::new(format!("model sure at {:.0}%", sc * 100.0)).color(c).size(10.5));
                                }
                                if r.checked {
                                    ui.label(RichText::new("✔ checked").color(GOOD).size(11.5));
                                } else {
                                    let mut t = ticked;
                                    if ui.checkbox(&mut t, "Correct").changed() {
                                        if t {
                                            self.sheet.ticked.insert(r.id.clone());
                                        } else {
                                            self.sheet.ticked.remove(&r.id);
                                        }
                                    }
                                }
                            });
                        });
                    });
                }
            });
        });
        ui.separator();
        ui.horizontal(|ui| {
            let n = ticked_here.len();
            let go = egui::Button::new(RichText::new(format!("Confirm {n} ticked transcription(s)")).color(Color32::WHITE)).fill(Color32::from_rgb(46, 125, 80));
            if ui.add_enabled(n > 0, go).clicked() {
                let done = self.sheet_confirm(&ticked_here);
                for id in &ticked_here {
                    self.sheet.ticked.remove(id);
                }
                self.flash(format!("{done} transcription(s) checked (Ctrl+Z undoes)"), ctx);
            }
            let untick: Vec<String> = shown.iter().filter(|r| !r.checked).map(|r| r.id.clone()).collect();
            if ui.button("Tick all shown").clicked() {
                self.sheet.ticked.extend(untick.iter().filter(|id| shown.iter().any(|r| &r.id == *id && !r.text.trim().is_empty())).cloned());
            }
            if ui.button("Untick all").clicked() {
                for id in &untick {
                    self.sheet.ticked.remove(id);
                }
            }
        });
        if let Some((id, text)) = set_text {
            self.sheet_set_text(&id, &text);
            self.sheet.editing.insert(id.clone(), text.clone());
            if !text.trim().is_empty() {
                self.sheet.ticked.insert(id);
            }
        }
        if let Some(id) = open_line {
            self.selection = vec![id];
            self.center_selection = true;
        }
        // a reading that changed elsewhere (undo, review) shows its new text
        let stale: Vec<String> = self.sheet.editing.iter().filter(|(id, t)| page.get(id).is_some_and(|a| a.text() != t.as_str()) && !ctx.memory(|m| m.focused().is_some())).map(|(id, _)| id.clone()).collect();
        for id in stale {
            self.sheet.editing.remove(&id);
        }
    }
}

/// Characters the reading model was unsure of.
pub(super) const UNSURE: Color32 = Color32::from_rgb(230, 140, 40);

/// The text as printed (columns stacked for vertical lines), with the characters the text check
/// doubts on a red background and those the reading model was unsure of (`weak`) on orange.
pub(super) fn marked_text(text: &str, flags: &[crate::textcheck::Flag], weak: &[(usize, f64)], vertical: bool, size: f32) -> egui::text::LayoutJob {
    use unicode_segmentation::UnicodeSegmentation;
    let mut job = egui::text::LayoutJob::default();
    let mut first = true;
    for (i, g) in text.graphemes(true).enumerate() {
        if g == "\n" {
            continue;
        }
        if vertical && !first {
            job.append("\n", 0.0, egui::TextFormat { font_id: FontId::proportional(size), ..Default::default() });
        }
        first = false;
        let doubt = flags.iter().any(|f| f.at == i);
        let unsure = weak.iter().any(|w| w.0 == i);
        job.append(
            g,
            0.0,
            egui::TextFormat {
                font_id: FontId::proportional(size),
                color: if unsure && !doubt { Color32::BLACK } else { Color32::WHITE },
                background: if doubt {
                    Color32::from_rgb(160, 40, 40)
                } else if unsure {
                    UNSURE
                } else {
                    Color32::TRANSPARENT
                },
                ..Default::default()
            },
        );
    }
    job
}

/// What the text check doubts, and a button that puts its suggestions in (returns that text).
pub(super) fn check_doubts(ui: &mut Ui, text: &str, c: &TextCheck) -> Option<String> {
    let list = c
        .flags
        .iter()
        .map(|f| match &f.suggest {
            Some(x) => format!("“{}” → “{x}” ({:.0}%)", f.found, (f.p_suggest * 100.0).floor().min(99.0)),
            None => format!("“{}”", f.found),
        })
        .collect::<Vec<_>>()
        .join(", ");
    ui.label(RichText::new(format!("⚠ text check: {list}")).color(WARN).size(11.0)).on_hover_text("A language model trained on manga dialogue finds these characters unlikely in their sentence. It never sees the picture: compare with it before changing anything.");
    let s = c.suggested(text)?;
    ui.button(RichText::new(format!("Use “{s}”")).size(14.0)).on_hover_text("Put the text check's suggestion in (Ctrl+Z undoes)").clicked().then_some(s)
}

/// "PP-OCRv6 manga" rather than the model's full name.
fn short_model(name: &str) -> String {
    let n = name.to_lowercase();
    if n.contains("charspot") {
        "charspot".into()
    } else if n.contains("pp-ocr") || n.contains("ppocr") {
        "PP-OCR".into()
    } else {
        name.chars().take(18).collect()
    }
}

impl App {
    /// The screenshot of the sheet: a made-up second reading of the first page (one line read
    /// differently), as the pipeline would leave it.
    pub fn shot_sheet(&mut self) {
        if self.review.is_some() {
            self.exit_review();
        }
        let cfg = self.cfg();
        let lines: Vec<(String, String)> = self.cur().map(|p| rows(p).into_iter().filter(|r| !r.text.is_empty()).map(|r| (r.id, r.text)).collect()).unwrap_or_default();
        let model = ModelRef { adapter: "ppocr".into(), name: "PP-OCRv6 manga".into(), provider: "PaddlePaddle".into(), repo: "Kellenok/PP-OCRv6_manga".into(), version: "0.3".into(), revision: "screenshot".into(), artifacts: Vec::new(), runtime: "ONNX Runtime".into() };
        let mut config = std::collections::BTreeMap::new();
        config.insert("task".to_string(), serde_json::Value::from(ai::SECOND_READING));
        let predictions = lines
            .iter()
            .enumerate()
            .map(|(i, (id, t))| {
                let text = if i == 1 { t.chars().take(t.chars().count().saturating_sub(1)).collect::<String>() + "ヘ" } else { t.clone() };
                Prediction { index: i, annotation_id: Some(id.clone()), text, recognition_score: Some(0.9), status: PredictionStatus::Alternative, ..Default::default() }
            })
            .collect();
        let run = InferenceRun { id: util::new_id("run"), at: util::now(), by: self.user(), model, config, scope: RunScope::Page, image_sha256: String::new(), predictions };
        // and a look-alike misreading the text check doubts, as it would after "Check the text"
        let welcome = lines.iter().find(|(_, t)| t == "いらっしゃいませ").map(|(id, _)| id.clone());
        let check = welcome.map(|id| {
            let model = ModelRef { adapter: "modernbert_large_japanese_manga_char".into(), name: "modernbert-large-japanese-manga-char".into(), provider: "muscgab".into(), repo: "muscgab/modernbert-large-japanese-manga-char".into(), version: "rev 0c16e4fb".into(), revision: "screenshot".into(), artifacts: Vec::new(), runtime: "ONNX Runtime".into() };
            let mut config = std::collections::BTreeMap::new();
            config.insert("task".to_string(), serde_json::Value::from(ai::TEXT_CHECK));
            config.insert("flags".to_string(), serde_json::json!({ id.clone(): [{"at": 4, "found": "や", "suggest": "ゃ", "p_found": 0.0026, "p_suggest": 0.9951, "rtd": 0.997}] }));
            let p = Prediction { index: 0, annotation_id: Some(id.clone()), text: "いらっしやいませ".into(), status: PredictionStatus::Proposed, label: Some(ai::TEXT_CHECK.into()), ..Default::default() };
            (id, InferenceRun { id: util::new_id("run"), at: util::now(), by: "screenshot".into(), model, config, scope: RunScope::Page, image_sha256: String::new(), predictions: vec![p] })
        });
        // charspot's characters for "その夜", one of them unsure
        let night = lines.iter().find(|(_, t)| t == "その夜").map(|(id, _)| id.clone());
        self.op(move |p, _, _, _| {
            ai::apply_run(p, run, &cfg);
            if let Some(id) = night {
                let (lo, hi) = p.get(&id).map(|a| a.geometry.bounds()).unwrap_or_default();
                let step = (hi[1] - lo[1]) / 3.0;
                p.annotations.retain(|c| !(c.level == Level::Char && c.parent.as_deref() == Some(id.as_str())));
                for (i, (g, sc)) in [("そ", 0.98), ("の", 0.97), ("夜", 0.52)].into_iter().enumerate() {
                    let mut c = Annotation::new(util::new_id("a"), Level::Char, &p.page_id.clone(), Geometry::Box { x: lo[0], y: lo[1] + step * i as f64, w: hi[0] - lo[0], h: step, rotation_deg: 0.0 }, "screenshot", "now");
                    c.parent = Some(id.clone());
                    c.reading_order = Some(i as u32 + 1);
                    c.transcription = Some(Transcription { text: g.into(), ..Default::default() });
                    c.provenance.origin = Origin::Ai;
                    c.provenance.ai = Some(AiOrigin { run_id: "screenshot".into(), prediction: i, model: "manga-ocr-charspot-base".into(), model_version: "1.0.0".into(), model_revision: "screenshot".into(), detection_score: Some(sc), recognition_score: None });
                    p.annotations.push(c);
                }
            }
            if let Some((id, check)) = check {
                if let Some(t) = p.get_mut(&id).and_then(|a| a.transcription.as_mut()) {
                    t.text = "いらっしやいませ".into();
                }
                p.inference_runs.push(check);
            }
        });
        self.sheet.open = true;
    }
}
