use super::*;
use eframe::egui::{RichText, TextEdit};

fn req_picker(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, r: &mut Requirement) {
    ui.push_id(id, |ui| {
        ui.horizontal(|ui| {
            ui.selectable_value(r, Requirement::Required, "Required");
            ui.selectable_value(r, Requirement::Optional, "Optional");
            ui.selectable_value(r, Requirement::Disabled, "Off");
        });
    });
}

impl App {
    pub(super) fn dialogs(&mut self, ctx: &egui::Context) {
        self.new_project_dialog(ctx);
        self.settings_dialog(ctx);
        self.release_dialog(ctx);
        self.recovery_dialog(ctx);
        self.conflicts_dialog(ctx);
        self.user_dialog(ctx);
        self.validation_dialog(ctx);
        self.shortcuts_dialog(ctx);
        self.reject_dialog(ctx);
        self.note_dialog(ctx);
        self.close_dialog(ctx);
        self.progress_dialog(ctx);
        self.find_dialog(ctx);
        self.sheet_window(ctx);
        self.pipeline_window(ctx);
        self.remove_pages_dialog(ctx);
    }

    fn remove_pages_dialog(&mut self, ctx: &egui::Context) {
        if self.dialogs.remove_pages.is_empty() {
            return;
        }
        let ids = self.dialogs.remove_pages.clone();
        let names: Vec<String> = ids.iter().filter_map(|id| self.store.as_ref().and_then(|s| s.entry(id)).map(|e| e.image.clone())).collect();
        let (mut go, mut cancel) = (false, false);
        egui::Window::new("Delete from the project").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
            ui.label(RichText::new(if ids.len() == 1 { format!("Take {} out of this project?", names.first().cloned().unwrap_or_default()) } else { format!("Take these {} pages out of this project?", ids.len()) }).strong());
            for n in names.iter().take(8) {
                ui.label(RichText::new(n).color(MUTED).size(11.5));
            }
            ui.add_space(4.0);
            ui.label(RichText::new("Its labels go with it. Nothing is destroyed: the annotation file, its masks and the picture (when it was copied into the project) move to .labeldesk/removed in the project folder. This can't be undone from the app.").color(MUTED).size(11.5));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                go = ui.add(egui::Button::new(RichText::new("Delete from the project").color(Color32::WHITE)).fill(BAD)).clicked();
                cancel = ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape));
            });
        });
        if go {
            self.dialogs.remove_pages.clear();
            self.remove_pages(&ids, ctx);
        } else if cancel {
            self.dialogs.remove_pages.clear();
        }
    }

    fn new_project_dialog(&mut self, ctx: &egui::Context) {
        let Some((mut name, mut parent, mut chars)) = self.dialogs.new_project.clone() else { return };
        let mut open = true;
        let mut create = false;
        egui::Window::new("New project").open(&mut open).collapsible(false).resizable(false).default_width(460.0).show(ctx, |ui| {
            egui::Grid::new("np").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                ui.label("Name");
                ui.add(TextEdit::singleline(&mut name).desired_width(300.0));
                ui.end_row();
                ui.label("Folder");
                ui.horizontal(|ui| {
                    ui.label(RichText::new(parent.join(&name).display().to_string()).monospace().size(11.0));
                    if ui.small_button("Change…").clicked() {
                        if let Some(d) = rfd::FileDialog::new().set_title("Where to create the project folder").pick_folder() {
                            parent = d;
                        }
                    }
                });
                ui.end_row();
                ui.label("Characters");
                req_picker(ui, "chars", &mut chars);
                ui.end_row();
            });
            ui.label(RichText::new("Lines are required; panels, bubbles and regions optional; words off. Everything can be changed later in Project settings, including per text class (e.g. characters only on signs).").color(MUTED).size(11.5));
            ui.add_space(6.0);
            if ui.add(egui::Button::new(RichText::new("Create project").color(Color32::WHITE)).fill(ACCENT)).clicked() {
                create = true;
            }
        });
        if create {
            let mut cfg = ProjectConfig::default();
            cfg.levels.insert(Level::Char, chars);
            let dir = parent.join(&name);
            match Store::create(&dir, &name, cfg, &self.user()) {
                Ok(s) => {
                    self.set_store(s);
                    self.dialogs.new_project = None;
                    self.flash(format!("Project created in {}. Import pictures to begin.", dir.display()), ctx);
                }
                Err(e) => self.error(e),
            }
            return;
        }
        self.dialogs.new_project = if open { Some((name, parent, chars)) } else { None };
    }

    fn settings_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut cfg) = self.dialogs.settings.clone() else { return };
        let mut open = true;
        let mut save = false;
        let mut preset_load: Option<ProjectConfig> = None;
        egui::Window::new("Project settings").open(&mut open).default_width(600.0).default_height(680.0).vscroll(true).show(ctx, |ui| {
            // search, jump to a section, presets
            let (qid, jid, nid) = (egui::Id::unique("settings-q"), egui::Id::unique("settings-jump"), egui::Id::unique("settings-preset-name"));
            let mut q: String = ui.data_mut(|d| d.get_temp(qid).unwrap_or_default());
            let mut jump: Option<String> = ui.data_mut(|d| d.get_temp(jid).unwrap_or_default());
            let mut pname: String = ui.data_mut(|d| d.get_temp(nid).unwrap_or_default());
            ui.horizontal(|ui| {
                ui.add(TextEdit::singleline(&mut q).hint_text("Search the settings (e.g. language, zoom, wand, order)").desired_width(ui.available_width() - 120.0));
                if ui.add(egui::Button::new(RichText::new("Save settings").color(Color32::WHITE)).fill(ACCENT)).clicked() {
                    save = true;
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Go to").color(MUTED).size(11.0));
                for t in SETTING_SECTIONS.iter().map(|x| x.0) {
                    if ui.small_button(t).clicked() {
                        jump = Some(t.to_string());
                        q.clear();
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Presets").color(MUTED).size(11.0));
                let presets = list_presets();
                egui::ComboBox::from_id_salt("preset-load").selected_text("Use a preset…").show_ui(ui, |ui| {
                    if presets.is_empty() {
                        ui.label(RichText::new("No preset saved yet").color(MUTED));
                    }
                    for (name, path) in &presets {
                        if ui.button(name).on_hover_text("Replaces these settings (not yet saved: Save settings keeps them)").clicked() {
                            match std::fs::read(path).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice::<ProjectConfig>(&b).map_err(|e| e.to_string())) {
                                Ok(c) => preset_load = Some(c),
                                Err(e) => self.message = Some((format!("Could not read the preset: {e}"), f64::MAX, true)),
                            }
                        }
                    }
                });
                ui.add(TextEdit::singleline(&mut pname).hint_text("preset name").desired_width(120.0));
                if ui.add_enabled(!pname.trim().is_empty(), egui::Button::new("Save as preset")).on_hover_text("Saved on this computer, for any project").clicked() {
                    match save_preset(pname.trim(), &cfg) {
                        Ok(path) => self.message = Some((format!("Preset saved: {}", path.display()), ui.input(|i| i.time), false)),
                        Err(e) => self.message = Some((format!("Could not save the preset: {e}"), f64::MAX, true)),
                    }
                }
                if !presets.is_empty() {
                    ui.menu_button("Delete…", |ui| {
                        for (name, path) in &presets {
                            if ui.button(name).clicked() {
                                let _ = std::fs::remove_file(path);
                                ui.close();
                            }
                        }
                    });
                }
            });
            ui.data_mut(|d| {
                d.insert_temp(qid, q.clone());
                d.insert_temp(nid, pname.clone());
            });
            if sec(ui, &q, &mut jump, "Annotation levels") {
            egui::Grid::new("levels").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
                for l in Level::ALL {
                    ui.label(l.name());
                    let mut r = cfg.levels.get(&l).copied().unwrap_or(Requirement::Optional);
                    req_picker(ui, l, &mut r);
                    cfg.levels.insert(l, r);
                    ui.end_row();
                }
            });
            ui.label(RichText::new("Per text class").strong());
            let mut drop = None;
            for (i, o) in cfg.level_overrides.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    let classes: Vec<(String, String)> = cfg.text_classes.iter().map(|c| (c.id.clone(), c.name.clone())).collect();
                    egui::ComboBox::from_id_salt(("oc", i)).width(130.0).selected_text(&o.class).show_ui(ui, |ui| {
                        for (id, name) in &classes {
                            ui.selectable_value(&mut o.class, id.clone(), name);
                        }
                    });
                    egui::ComboBox::from_id_salt(("ol", i)).width(110.0).selected_text(o.level.name()).show_ui(ui, |ui| {
                        for l in Level::DRAWABLE {
                            ui.selectable_value(&mut o.level, l, l.name());
                        }
                    });
                    req_picker(ui, ("or", i), &mut o.requirement);
                    if ui.small_button("✕").clicked() {
                        drop = Some(i);
                    }
                });
            }
            if let Some(i) = drop {
                cfg.level_overrides.remove(i);
            }
            if ui.small_button("+ Rule for a class").clicked() {
                cfg.level_overrides.push(LevelOverride { class: "diegetic".into(), level: Level::Char, requirement: Requirement::Required });
            }

            }
            if sec(ui, &q, &mut jump, "Review policy") {
            let p = &mut cfg.review;
            ui.horizontal(|ui| {
                ui.label("Reviewers needed");
                ui.add(egui::DragValue::new(&mut p.reviewers_required).range(1..=5));
            });
            ui.checkbox(&mut p.independent_reviewers, "Reviewers must be different people from the annotator");
            ui.checkbox(&mut p.allow_self_approval, "Annotators may approve their own work");
            ui.horizontal(|ui| {
                ui.label("Aspects approved separately:");
                for d in Dimension::ALL {
                    let mut on = p.required_dimensions.contains(&d);
                    if ui.checkbox(&mut on, d.name()).changed() {
                        if on { p.required_dimensions.push(d) } else { p.required_dimensions.retain(|x| *x != d) }
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Disagreements to adjudicate:");
                for d in Dimension::ALL {
                    let mut on = p.adjudicate_on.contains(&d);
                    if ui.checkbox(&mut on, d.name()).changed() {
                        if on { p.adjudicate_on.push(d) } else { p.adjudicate_on.retain(|x| *x != d) }
                    }
                }
            });
            ui.checkbox(&mut p.gold_requires_page_complete, "Gold needs the page marked inspected and complete");
            ui.horizontal(|ui| {
                ui.label("Editing approved data");
                ui.selectable_value(&mut p.on_edit_after_approval, EditPolicy::Invalidate, "withdraws the approval");
                ui.selectable_value(&mut p.on_edit_after_approval, EditPolicy::MarkForRereview, "flags it for re-review");
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("States used:");
                for s in ReviewState::ALL {
                    let mut on = p.enabled_states.contains(&s);
                    let fixed = matches!(s, ReviewState::Draft);
                    if ui.add_enabled(!fixed, egui::Checkbox::new(&mut on, s.name())).changed() {
                        if on { p.enabled_states.push(s) } else { p.enabled_states.retain(|x| *x != s) }
                    }
                }
            });
            ui.label(RichText::new(format!("Policy version {}. Saving changes makes a new version; earlier approvals keep the version they were given under.", p.version)).color(MUTED).size(11.0));

            }
            if sec(ui, &q, &mut jump, "Text types and defaults") {
            let mut drop = None;
            for (i, c) in cfg.text_classes.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.color_edit_button_srgb(&mut c.color);
                    ui.add(TextEdit::singleline(&mut c.name).desired_width(150.0));
                    ui.label(RichText::new(&c.id).monospace().color(MUTED).size(11.0));
                    if ui.small_button("✕").clicked() {
                        drop = Some(i);
                    }
                });
            }
            if let Some(i) = drop {
                cfg.text_classes.remove(i);
            }
            ui.label(RichText::new("For more precision inside a type, use tags (offered on each label: dialogue, thought, narration…; sign, screen, poster…; title, credits, page number).").color(MUTED).size(11.0));
            if ui.small_button("+ Class").clicked() {
                let n = cfg.text_classes.len();
                cfg.text_classes.push(ClassDef { id: format!("class_{n}"), name: format!("Class {n}"), color: [180, 180, 190] });
            }
            let retired: usize = self.pages().iter().map(crate::assist::retired_labels).sum();
            let old_types = cfg.text_classes.iter().any(|c| RETIRED_CLASSES.iter().any(|r| r.0 == c.id));
            if retired > 0 || old_types {
                ui.label(RichText::new("This project uses the older, finer text types. They now go under four broad ones: Dialogue, Thought, Narration and Secondary text → Story text; Signage, Background text, Screen and Decorative → Diegetic (in-world text); Title, Credits and Page number → Titles & publishing. Each label keeps its old type as a tag, and Handwritten becomes an attribute.").color(WARN).size(11.5));
                if ui.button(format!("Update to the new text types ({retired} label(s))")).on_hover_text("Saved with the settings; one undo step per page").clicked() {
                    crate::assist::migrate_config(&mut cfg);
                    self.dialogs.migrate_types = true;
                }
            }
            ui.label(RichText::new("Attributes (optional, any number per label)").strong());
            let mut drop = None;
            for (i, at) in cfg.attributes.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.add(TextEdit::singleline(at).desired_width(150.0));
                    if ui.small_button("✕").clicked() {
                        drop = Some(i);
                    }
                });
            }
            if let Some(i) = drop {
                cfg.attributes.remove(i);
            }
            if ui.small_button("+ Attribute").clicked() {
                cfg.attributes.push(format!("attribute_{}", cfg.attributes.len()));
            }
            ui.label(RichText::new("Rotation and mirroring are part of the orientation, not attributes. “furigana” and “monospace” change how boxes are ordered and split.").color(MUTED).size(11.0));
            egui::Grid::new("defaults").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
                ui.label("Default language");
                ui.add(TextEdit::singleline(&mut cfg.default_language).desired_width(80.0));
                ui.end_row();
                ui.label("Default script");
                ui.add(TextEdit::singleline(&mut cfg.default_script).desired_width(80.0));
                ui.end_row();
                ui.label("Writing mode");
                egui::ComboBox::from_id_salt("dwm").selected_text(cfg.default_writing_mode.name()).show_ui(ui, |ui| {
                    for m in WritingMode::ALL {
                        ui.selectable_value(&mut cfg.default_writing_mode, m, m.name());
                    }
                });
                ui.end_row();
                ui.label("Annotation licence");
                ui.add(TextEdit::singleline(&mut cfg.annotation_license).hint_text("e.g. CC-BY-4.0").desired_width(160.0));
                ui.end_row();
            });

            }
            if sec(ui, &q, &mut jump, "Project fields") {
            ui.label(RichText::new("Extra fields saved under a namespace, e.g. studio:speaker.").color(MUTED).size(11.5));
            let mut drop = None;
            for (i, f) in cfg.custom_fields.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.add(TextEdit::singleline(&mut f.key).desired_width(120.0));
                    ui.add(TextEdit::singleline(&mut f.label).desired_width(110.0));
                    egui::ComboBox::from_id_salt(("fk", i)).width(80.0).selected_text(format!("{:?}", f.kind)).show_ui(ui, |ui| {
                        for k in [FieldKind::Text, FieldKind::Number, FieldKind::Bool, FieldKind::Choice] {
                            ui.selectable_value(&mut f.kind, k, format!("{k:?}"));
                        }
                    });
                    ui.checkbox(&mut f.required, "required");
                    if ui.small_button("✕").clicked() {
                        drop = Some(i);
                    }
                });
                if f.kind == FieldKind::Choice {
                    let mut s = f.choices.join(", ");
                    if ui.add(TextEdit::singleline(&mut s).hint_text("choices, comma separated").desired_width(400.0)).changed() {
                        f.choices = s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
                    }
                }
            }
            if let Some(i) = drop {
                cfg.custom_fields.remove(i);
            }
            if ui.small_button("+ Field").clicked() {
                cfg.custom_fields.push(FieldDef { key: "project:field".into(), label: "Field".into(), kind: FieldKind::Text, choices: vec![], required: false, default: None, min: None, max: None, levels: vec![] });
            }

            }
            if sec(ui, &q, &mut jump, "Reading order") {
                App::reading_settings(ui, &mut cfg);
            }
            if sec(ui, &q, &mut jump, "Quick review") {
                App::quick_settings(ui, &mut cfg);
            }
            if sec(ui, &q, &mut jump, "Picture levels") {
                self.levels_settings(ui, &mut cfg);
            }
            if sec(ui, &q, &mut jump, "Tools") {
                ui.horizontal(|ui| {
                    ui.label("Magic wand: inside is at least this light");
                    ui.add(egui::Slider::new(&mut cfg.tools.wand_light, 40..=250));
                });
                ui.horizontal(|ui| {
                    ui.label("Close gaps in the balloon line up to");
                    ui.add(egui::DragValue::new(&mut cfg.tools.wand_gap).range(0..=12).suffix(" px"));
                });
                ui.checkbox(&mut cfg.tools.wand_include_line, "The polygon takes in the balloon's line (otherwise only its inside)");
            }
            if sec(ui, &q, &mut jump, "AI") {
            ui.checkbox(&mut cfg.model.enabled, "Use AI pre-annotation in this project");
            ui.checkbox(&mut cfg.model.auto_run_on_import, "Pre-annotate imported pages automatically").on_hover_text("Runs the pipeline (AI → Pipeline…) on each new page");
            ui.label(RichText::new("Which models run, and their settings, are chosen per computer in AI → Pipeline… and AI → Models….").color(MUTED).size(11.0));
            // the one model a project pins: the second reader, so its readings stay comparable
            egui::CollapsingHeader::new("Second reader version (PP-OCR)").id_salt("ppocr-pin").show(ui, |ui| {
            ui.label(RichText::new("The project keeps reading lines a second time with the same PP-OCR version, so second readings stay comparable across pages. Switch only on purpose; existing labels are not changed.").color(MUTED).size(11.0));
            let cands = crate::ocr::find_candidates();
            match &cfg.model.pinned {
                Some(m) => {
                    ui.label(RichText::new(format!("Second reader (PP-OCR) pinned: {} {} (revision {})", m.name, m.version, &m.revision[..10.min(m.revision.len())])).monospace().size(11.0));
                    if !cands.is_empty() {
                        if let (c, Some(_)) = crate::ocr::resolve_pin(&cands, Some(m)) {
                            ui.label(RichText::new(format!("This revision is no longer in your Hugging Face cache: the next second reading uses {} (revision {}) and pins it. Nothing else changes.", c.version_str(), &c.revision[..8.min(c.revision.len())])).color(WARN).size(11.5));
                        }
                    }
                    for a in &m.artifacts {
                        ui.label(RichText::new(format!("{} {} sha256 {}…", a.role, a.file, &a.sha256[..12])).monospace().color(MUTED).size(10.0));
                    }
                }
                None => {
                    ui.label(RichText::new("Not pinned yet: the newest cached version (v0.2 or higher) is pinned on first use.").color(MUTED));
                }
            }
            ui.horizontal_wrapped(|ui| {
                ui.label("Cached versions:");
                if cands.is_empty() {
                    ui.label(RichText::new("none found in the Hugging Face cache").color(WARN));
                }
                for c in &cands {
                    let pinned = cfg.model.pinned.as_ref().is_some_and(|m| m.version == c.version_str() && m.revision == c.revision);
                    if ui.add_enabled(!pinned, egui::Button::new(format!("Use {}", c.version_str()))).on_hover_text("Switch explicitly; existing labels are not changed").clicked() {
                        if let Ok(m) = crate::ocr::model_ref(c) {
                            cfg.model.pinned = Some(m);
                        }
                    }
                }
            });
            });

            }
            if sec(ui, &q, &mut jump, "Validation") {
            egui::Grid::new("val").num_columns(2).spacing([10.0, 2.0]).show(ui, |ui| {
                for (rule, _, desc) in validate::RULES {
                    ui.label(RichText::new(desc).size(11.5));
                    let mut s = validate::severity(&cfg, rule);
                    ui.push_id(rule, |ui| {
                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut s, Severity::Error, "Blocks export");
                            ui.selectable_value(&mut s, Severity::Warning, "Warn");
                            ui.selectable_value(&mut s, Severity::Off, "Off");
                        });
                    });
                    if s != validate::severity(&cfg, rule) {
                        cfg.validation.insert(rule.to_string(), s);
                    }
                    ui.end_row();
                }
            });
            }
            if sec(ui, &q, &mut jump, "Exports") {
            ui.checkbox(&mut cfg.export.exclude_restricted, "Leave restricted pages out of releases");
            ui.horizontal(|ui| {
                ui.label("Split train / validation / test");
                for k in 0..3 {
                    ui.add(egui::DragValue::new(&mut cfg.export.split[k]).range(0.0..=1.0).speed(0.01));
                }
            });
            ui.horizontal(|ui| {
                ui.label("Split seed");
                ui.add(TextEdit::singleline(&mut cfg.export.split_seed).desired_width(120.0));
            });
            }
            if sec(ui, &q, &mut jump, "This computer") {
                self.computer_settings(ui);
            }
            ui.data_mut(|d| d.insert_temp(jid, jump));
            ui.add_space(8.0);
            if ui.add(egui::Button::new(RichText::new("Save settings").color(Color32::WHITE)).fill(ACCENT)).clicked() {
                save = true;
            }
        });
        if let Some(mut c) = preset_load {
            // what belongs to this project stays: the pinned second reader and the review policy's version
            c.model.pinned = cfg.model.pinned.clone();
            c.review.version = cfg.review.version;
            cfg = c;
            self.flash("Preset loaded: Save settings keeps it", ctx);
        }
        if save {
            if let Some(s) = self.store.as_mut() {
                if cfg.review != s.manifest.config.review {
                    cfg.review.version = s.manifest.config.review.version + 1;
                }
                s.manifest.config = cfg;
                s.manifest_dirty = true;
            }
            if std::mem::take(&mut self.dialogs.migrate_types) {
                let n = self.pages().len();
                let mut changed = 0;
                for i in 0..n {
                    changed += self.op_on(i, |p, _, _, _| crate::assist::migrate_classes(p)).unwrap_or(0);
                }
                self.flash(format!("{changed} label(s) moved to the new text types"), ctx);
            }
            self.issues_dirty = true;
            self.dialogs.settings = None;
            self.save(ctx, true);
            self.flash("Project settings saved", ctx);
            return;
        }
        self.dialogs.settings = if open { Some(cfg) } else { None };
    }

    /// Picture levels: what the models see, with a before/after preview of the current page.
    fn levels_settings(&mut self, ui: &mut Ui, cfg: &mut ProjectConfig) {
        let l = &mut cfg.picture;
        ui.label(RichText::new("Applied to each picture before any model reads it (and to the magic wand); the pictures themselves never change. Useful for grey or yellowed scans.").color(MUTED).size(11.0));
        ui.checkbox(&mut l.enabled, "Apply levels before the models");
        ui.add_enabled_ui(l.enabled, |ui| {
            ui.checkbox(&mut l.gray, "Grey (no colours)");
            ui.horizontal(|ui| {
                ui.label("Black point");
                ui.add(egui::Slider::new(&mut l.black, 0..=200));
            });
            ui.horizontal(|ui| {
                ui.label("White point");
                ui.add(egui::Slider::new(&mut l.white, 55..=255));
            });
            if l.white <= l.black {
                l.white = l.black.saturating_add(1);
            }
            ui.horizontal(|ui| {
                ui.label("Midtones");
                ui.add(egui::Slider::new(&mut l.gamma, 0.3..=3.0).max_decimals(2));
            });
            ui.horizontal(|ui| {
                ui.label("Pure black and white below");
                ui.add(egui::Slider::new(&mut l.threshold, 0..=254));
                ui.label(RichText::new("(0: off)").color(MUTED).size(11.0));
            });
            if ui.small_button("Back to the defaults").clicked() {
                *l = PictureLevels { enabled: true, ..Default::default() };
            }
        });
        // before / after on a strip of the current page
        let levels = cfg.picture;
        if let Some(pid) = self.cur_id() {
            if let Some(img) = self.page_image(&pid) {
                let w = 360u32.min(img.width());
                let h = (w as f32 * img.height() as f32 / img.width() as f32) as u32;
                let small = image::imageops::thumbnail(img.as_ref(), w, h.max(1));
                let mut after = small.clone();
                let mut on = levels;
                on.enabled = true;
                on.apply(&mut after);
                let key = format!("{pid}-{:?}", levels);
                let tid = egui::Id::unique("levels-preview");
                let have: Option<(String, egui::TextureHandle, egui::TextureHandle)> = ui.data_mut(|d| d.get_temp(tid));
                let (b, a) = match have.filter(|x| x.0 == key) {
                    Some((_, b, a)) => (b, a),
                    None => {
                        let ci = |im: &image::RgbaImage| egui::ColorImage::from_rgba_unmultiplied([im.width() as usize, im.height() as usize], im.as_raw());
                        let b = ui.ctx().load_texture("levels-before", ci(&small), TextureOptions::LINEAR);
                        let a = ui.ctx().load_texture("levels-after", ci(&after), TextureOptions::LINEAR);
                        ui.data_mut(|d| d.insert_temp(tid, (key, b.clone(), a.clone())));
                        (b, a)
                    }
                };
                let size = vec2(ui.available_width().min(560.0) / 2.0 - 6.0, 0.0);
                let size = vec2(size.x, size.x * h as f32 / w as f32).min(vec2(size.x, 300.0));
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new("As it is").color(MUTED).size(11.0));
                        ui.image((b.id(), size));
                    });
                    ui.vertical(|ui| {
                        ui.label(RichText::new("As the models see it").color(MUTED).size(11.0));
                        ui.image((a.id(), size));
                    });
                });
            }
        }
        let key = self.settings.shortcut("levels_view");
        ui.label(RichText::new(format!("On the page: right-click → Show the picture as the models see it ({key})")).color(MUTED).size(11.0));
    }

    /// Settings of this computer (not of the project): saved at once.
    fn computer_settings(&mut self, ui: &mut Ui) {
        ui.label(RichText::new("These belong to this computer, not to the project, and are saved at once.").color(MUTED).size(11.0));
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.label("Your name in the project");
            changed |= ui.add(TextEdit::singleline(&mut self.settings.user).desired_width(140.0)).changed();
        });
        ui.horizontal(|ui| {
            ui.label("Save automatically every");
            changed |= ui.add(egui::DragValue::new(&mut self.settings.autosave_secs).range(5..=600).suffix(" s")).changed();
        });
        changed |= ui.checkbox(&mut self.settings.review_fullscreen, "Review Mode switches to full screen").changed();
        changed |= ui.checkbox(&mut self.settings.text_beside, "Show each line's text beside it on the page").changed();
        changed |= ui.checkbox(&mut self.settings.git_commit_reviewed, "Commit each page to Git when its review is complete").changed();
        let w = &mut self.settings.workflow;
        changed |= ui.checkbox(&mut w.focus_level, "In Review Mode, show only the level being reviewed").changed();
        changed |= ui.checkbox(&mut w.skip_checked, "In Review Mode, skip lines already confirmed on the transcription sheet").changed();
        changed |= ui.checkbox(&mut w.least_sure_first, "In Review Mode, least sure lines first").changed();
        if changed {
            self.settings.save();
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Keyboard shortcuts…").clicked() {
                self.dialogs.shortcuts = Some(None);
            }
            if ui.button("Pipeline (what pre-annotation runs)…").clicked() {
                self.pipeline.open = true;
            }
            if ui.button("Models and their settings…").clicked() {
                self.models_ui.open = true;
            }
        });
        ui.label(RichText::new("The passes of Review Mode are chosen when it starts (F6), and kept for next time.").color(MUTED).size(11.0));
    }

    fn release_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut opt) = self.dialogs.release.clone() else { return };
        let mut open = true;
        let mut go = false;
        egui::Window::new("Create dataset release").open(&mut open).collapsible(false).default_width(440.0).show(ctx, |ui| {
            ui.label(RichText::new("A release is a reproducible snapshot in the project's releases folder, with checksums, splits and provenance. Your annotation files are not changed.").color(MUTED));
            ui.add_space(6.0);
            ui.checkbox(&mut opt.gold_only, "Gold only (gold annotations on pages approved for export)");
            ui.checkbox(&mut opt.exclude_restricted, "Leave out restricted pages");
            ui.label(RichText::new("Formats").strong());
            ui.checkbox(&mut opt.native, "Native JSON (full fidelity)");
            ui.checkbox(&mut opt.jsonl, "JSONL for training");
            ui.checkbox(&mut opt.coco, "COCO JSON (regions and outlines)");
            ui.checkbox(&mut opt.crops, "Cropped and flattened text images");
            ui.add(TextEdit::singleline(&mut opt.note).hint_text("Note for this release").desired_width(f32::INFINITY));
            let errors = self.issues.iter().filter(|i| i.severity == Severity::Error).count();
            if errors > 0 {
                ui.label(RichText::new(format!("{errors} problem(s) currently block exports. File → Check the whole project lists them.")).color(BAD));
            }
            if ui.add(egui::Button::new(RichText::new("Create release").color(Color32::WHITE)).fill(ACCENT)).clicked() {
                go = true;
            }
        });
        if go {
            self.save(ctx, true);
            let user = self.user();
            if let Some(s) = &self.store {
                match crate::export::release(s, &opt, &user) {
                    Ok(r) => {
                        self.flash(format!("Release {} written: {} pages, {} files ({})", r.id, r.pages, r.files, r.dir.display()), ctx);
                        self.dialogs.release = None;
                        return;
                    }
                    Err(e) => self.error(e),
                }
            }
        }
        self.dialogs.release = if open { Some(opt) } else { None };
    }

    fn recovery_dialog(&mut self, ctx: &egui::Context) {
        if self.dialogs.recovery.is_empty() {
            return;
        }
        let mut decide: Option<(usize, bool)> = None;
        egui::Modal::new(egui::Id::unique("recovery")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.heading("Recover unsaved work?");
            ui.label("LabelDesk was closed before these pages were saved. Their last changes were kept:");
            for (i, r) in self.dialogs.recovery.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{} · {} annotations · {}", r.page_id, r.page.annotations.len(), r.when)).size(12.0));
                    if ui.button("Recover").clicked() {
                        decide = Some((i, true));
                    }
                    if ui.button("Discard").clicked() {
                        decide = Some((i, false));
                    }
                });
            }
        });
        if let Some((i, keep)) = decide {
            let r = self.dialogs.recovery.remove(i);
            if let Some(s) = self.store.as_mut() {
                if keep {
                    if let Some(k) = s.index_of(&r.page_id) {
                        s.pages[k] = r.page;
                        s.dirty.insert(r.page_id.clone());
                    }
                } else {
                    s.discard_recovery(&r.page_id);
                }
            }
            self.rebaseline();
            self.issues_dirty = true;
            if keep {
                self.save(ctx, true);
            }
        }
    }

    fn conflicts_dialog(&mut self, ctx: &egui::Context) {
        if self.dialogs.conflicts.is_empty() {
            return;
        }
        let mut decide: Option<(usize, u8)> = None;
        egui::Modal::new(egui::Id::unique("conflicts")).show(ctx, |ui| {
            ui.set_width(480.0);
            ui.heading("A page changed on disk");
            ui.label("Another program (for example git pull) changed these files since you opened them. Nothing was overwritten.");
            for (i, (id, theirs)) in self.dialogs.conflicts.iter().enumerate() {
                ui.label(RichText::new(format!("{id}: the other version has {} annotations", theirs.annotations.len())).strong());
                ui.horizontal(|ui| {
                    if ui.button("Merge (recommended)").on_hover_text("Combine both; where both changed the same annotation you settle it on the Page tab").clicked() {
                        decide = Some((i, 0));
                    }
                    if ui.button("Use the version on disk").clicked() {
                        decide = Some((i, 1));
                    }
                    if ui.button("Keep mine").clicked() {
                        decide = Some((i, 2));
                    }
                });
            }
        });
        if let Some((i, how)) = decide {
            let (id, theirs) = self.dialogs.conflicts.remove(i);
            if let Some(s) = self.store.as_mut() {
                if let Some(k) = s.index_of(&id) {
                    let base = s.saved_version(&id).cloned();
                    let new = match how {
                        0 => crate::store::merge_page(base.as_ref(), &s.pages[k], &theirs, "file changed on disk").0,
                        1 => (*theirs).clone(),
                        _ => s.pages[k].clone(),
                    };
                    s.adopt_disk_version(&id, &theirs);
                    s.pages[k] = new;
                }
            }
            self.rebaseline();
            self.issues_dirty = true;
            self.save(ctx, true);
        }
    }

    fn user_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut u) = self.dialogs.user.clone() else { return };
        let mut open = true;
        let mut ok = false;
        egui::Window::new("Who is annotating?").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
            ui.label("This short name is written into every change and approval you make.");
            ui.add(TextEdit::singleline(&mut u).desired_width(220.0));
            if ui.button("Use this name").clicked() {
                ok = true;
            }
        });
        if ok && !u.trim().is_empty() {
            self.commit();
            self.settings.user = util::slug(u.trim());
            self.settings.save();
            self.dialogs.user = None;
            return;
        }
        self.dialogs.user = if open { Some(u) } else { None };
    }

    fn validation_dialog(&mut self, ctx: &egui::Context) {
        if !self.dialogs.validation {
            return;
        }
        let mut open = true;
        let mut goto: Option<(String, Option<String>)> = None;
        let assets = self.store.as_ref().map(|s| s.verify_images()).unwrap_or_default();
        egui::Window::new("Project check").open(&mut open).default_width(560.0).default_height(480.0).vscroll(true).show(ctx, |ui| {
            let e = self.issues.iter().filter(|i| i.severity == Severity::Error).count();
            let w = self.issues.len() - e;
            ui.label(RichText::new(format!("{e} error(s) that block exports, {w} warning(s)")).strong());
            for (pid, msg) in &assets {
                ui.label(RichText::new(format!("{pid}: {msg}")).color(BAD));
            }
            for i in &self.issues {
                let col = if i.severity == Severity::Error { BAD } else { WARN };
                let r = ui.add(egui::Label::new(RichText::new(format!("{} · {}", i.page_id, i.message)).color(col).size(12.0)).sense(egui::Sense::click()));
                if r.on_hover_text(i.rule).clicked() {
                    goto = Some((i.page_id.clone(), i.annotation_id.clone()));
                }
            }
        });
        if let Some((pid, aid)) = goto {
            if let Some(i) = self.store.as_ref().and_then(|s| s.index_of(&pid)) {
                self.go_to(i);
                if let Some(a) = aid {
                    self.selection = vec![a];
                }
            }
        }
        self.dialogs.validation = open;
    }

    fn shortcuts_dialog(&mut self, ctx: &egui::Context) {
        let Some(capture) = self.dialogs.shortcuts.clone() else { return };
        let mut open = true;
        let mut new_capture = capture.clone();
        if let Some(action) = &capture {
            let pressed = ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)),
                    _ => None,
                })
            });
            if let Some((k, m)) = pressed {
                if k == Key::Escape {
                    new_capture = None;
                } else {
                    let mut s = String::new();
                    if m.command {
                        s.push_str("Ctrl+");
                    }
                    if m.shift {
                        s.push_str("Shift+");
                    }
                    if m.alt {
                        s.push_str("Alt+");
                    }
                    s.push_str(k.name());
                    self.settings.shortcuts.insert(action.clone(), s);
                    self.settings.save();
                    new_capture = None;
                }
            }
        }
        egui::Window::new("Keyboard shortcuts").open(&mut open).default_width(520.0).default_height(560.0).vscroll(true).show(ctx, |ui| {
            ui.label(RichText::new("Click a shortcut, then press the new key (Esc cancels); ✕ leaves an action without a key. Every action of the menus is here. 1–6 pick the level to draw; Space+drag moves the view, as do Shift+wheel (up and down) and Alt+wheel (sideways).").color(MUTED).size(11.5));
            let sid = egui::Id::unique("shortcut-search");
            let mut q: String = ui.data_mut(|d| d.get_temp::<String>(sid).unwrap_or_default());
            ui.add(TextEdit::singleline(&mut q).hint_text("Search actions or keys").desired_width(f32::INFINITY));
            ui.data_mut(|d| d.insert_temp(sid, q.clone()));
            let ql = q.to_lowercase();
            // the same key on two actions of the same kind (Review Mode keys only act there)
            let kind = |id: &str| if id.starts_with("review_") { 1 } else { 0 };
            let mut used: BTreeMap<(u8, String), Vec<&str>> = BTreeMap::new();
            for &(id, _, _) in ACTIONS {
                let k = self.settings.shortcut(id);
                if !k.is_empty() {
                    used.entry((kind(id), k)).or_default().push(id);
                }
            }
            egui::Grid::new("keys").num_columns(3).spacing([12.0, 4.0]).striped(true).show(ui, |ui| {
                for &(id, name, _) in ACTIONS {
                    let key = self.settings.shortcut(id);
                    if !ql.is_empty() && !name.to_lowercase().contains(&ql) && !key.to_lowercase().contains(&ql) {
                        continue;
                    }
                    let clash = used.get(&(kind(id), key.clone())).filter(|v| v.len() > 1).map(|v| v.iter().filter(|x| **x != id).filter_map(|x| ACTIONS.iter().find(|a| a.0 == *x).map(|a| a.1)).collect::<Vec<_>>().join(", "));
                    let l = ui.label(name);
                    if let Some(c) = &clash {
                        l.on_hover_text(format!("Same key as: {c}"));
                    }
                    let label = if capture.as_deref() == Some(id) { "press a key…".to_string() } else if key.is_empty() { "—".to_string() } else { key.clone() };
                    let mut text = RichText::new(label).monospace();
                    if clash.is_some() {
                        text = text.color(WARN);
                    }
                    if ui.button(text).clicked() {
                        new_capture = Some(id.to_string());
                    }
                    if !key.is_empty() && ui.small_button("✕").on_hover_text("No key for this action").clicked() {
                        self.settings.shortcuts.insert(id.to_string(), String::new());
                        self.settings.save();
                    } else if key.is_empty() {
                        ui.label("");
                    }
                    ui.end_row();
                }
            });
            if ui.button("Restore defaults").clicked() {
                self.settings.shortcuts.clear();
                self.settings.save();
            }
        });
        self.dialogs.shortcuts = if open { Some(new_capture) } else { None };
    }

    fn reject_dialog(&mut self, ctx: &egui::Context) {
        let Some((id, mut reason)) = self.dialogs.reject.clone() else { return };
        let mut open = true;
        let mut ok = false;
        egui::Window::new("Reject AI proposal").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
            ui.label("The proposal disappears from the page; the model's original output stays recorded as rejected.");
            ui.horizontal_wrapped(|ui| {
                for r in ["not text", "duplicate", "wrong area", "furigana", "decoration"] {
                    if ui.small_button(r).clicked() {
                        reason = r.into();
                    }
                }
            });
            ui.add(TextEdit::singleline(&mut reason).desired_width(260.0));
            if ui.button("Reject").clicked() {
                ok = true;
            }
        });
        if ok {
            if !self.selection.contains(&id) {
                self.selection = vec![id];
            }
            self.reject_ai(&reason);
            self.dialogs.reject = None;
            return;
        }
        self.dialogs.reject = if open { Some((id, reason)) } else { None };
    }

    fn note_dialog(&mut self, ctx: &egui::Context) {
        let Some((id, kind, mut dim, mut text)) = self.dialogs.note.clone() else { return };
        let mut open = true;
        let mut ok = false;
        let title = match kind {
            NoteKind::ChangeRequest => "Request changes",
            NoteKind::Disagreement => "Record a disagreement",
            _ => "Comment",
        };
        egui::Window::new(title).open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
            if kind == NoteKind::Disagreement {
                ui.horizontal(|ui| {
                    for d in Dimension::ALL {
                        ui.selectable_value(&mut dim, Some(d), d.name());
                    }
                });
            }
            ui.add(TextEdit::multiline(&mut text).desired_rows(3).desired_width(320.0).hint_text("What and why"));
            if ui.button("Save").clicked() && !text.trim().is_empty() {
                ok = true;
            }
        });
        if ok {
            let t = text.clone();
            self.op(move |p, _, user, now| {
                if let Some(a) = p.get_mut(&id) {
                    review::add_note(a, kind, dim, &t, user, now);
                }
            });
            self.dialogs.note = None;
            return;
        }
        self.dialogs.note = if open { Some((id, kind, dim, text)) } else { None };
    }

    fn close_dialog(&mut self, ctx: &egui::Context) {
        if !self.confirm_close {
            return;
        }
        egui::Modal::new(egui::Id::unique("close")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.heading("Some changes could not be saved");
            ui.label("Check the message at the bottom of the window. Your work is also kept as a recovery copy.");
            ui.horizontal(|ui| {
                if ui.button("Close anyway").clicked() {
                    self.allow_close = true;
                    self.confirm_close = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                if ui.button("Stay").clicked() {
                    self.confirm_close = false;
                }
            });
        });
    }
}

/// The sections of Project settings and the words that find them.
pub const SETTING_SECTIONS: &[(&str, &str)] = &[
    ("Annotation levels", "levels required optional disabled panel balloon container region line word character char class rule"),
    ("Review policy", "reviewers approval approve self gold aspects disagreement adjudicate states policy version independent"),
    ("Text types and defaults", "text type class classes colour color tags attributes monospace furigana default language script writing mode vertical horizontal licence license"),
    ("Project fields", "custom fields namespace choice number required"),
    ("Reading order", "reading order direction right left manga panels balloons strategy tiers columns 4-koma suggest unordered outside sequence"),
    ("Quick review", "quick review required fields confirm inferred batch metadata zoom fill view low confidence tilt straighten character boxes spaces punctuation latin"),
    ("Picture levels", "levels black white grey gray gamma midtones threshold binarize preprocess models see scan contrast"),
    ("Tools", "tools magic wand balloon light gap outline line polygon"),
    ("AI", "ai models pre-annotation import second reader pp-ocr version pin cache pipeline"),
    ("Validation", "validation problems errors warnings severity rules export block"),
    ("Exports", "exports release split train validation test seed restricted"),
    ("This computer", "computer name user autosave save full screen text beside git commit shortcuts keyboard keys pipeline models review mode focus skip least sure missing"),
];

/// A section heading when the search finds it (every word in its title or its words).
fn sec(ui: &mut Ui, q: &str, jump: &mut Option<String>, title: &str) -> bool {
    let words = SETTING_SECTIONS.iter().find(|x| x.0 == title).map(|x| x.1).unwrap_or("");
    let hay = format!("{} {}", title.to_lowercase(), words);
    let ql = q.trim().to_lowercase();
    if !ql.is_empty() && !ql.split_whitespace().all(|w| hay.contains(w)) {
        return false;
    }
    ui.separator();
    let r = ui.heading(title);
    if jump.as_deref() == Some(title) {
        r.scroll_to_me(Some(egui::Align::TOP));
        *jump = None;
    }
    true
}

fn presets_dir() -> Option<PathBuf> {
    let home = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(home.join("labeldesk").join("presets"))
}

/// Saved presets on this computer: (name, file).
pub fn list_presets() -> Vec<(String, PathBuf)> {
    let Some(dir) = presets_dir() else { return Vec::new() };
    let mut v: Vec<(String, PathBuf)> = std::fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).map(|p| (p.file_stem().unwrap_or_default().to_string_lossy().to_string(), p)).collect()).unwrap_or_default();
    v.sort();
    v
}

/// Save project settings as a preset for any project.
pub fn save_preset(name: &str, cfg: &ProjectConfig) -> Result<PathBuf, String> {
    let dir = presets_dir().ok_or("no configuration folder")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let safe: String = name.chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { '_' }).collect();
    let path = dir.join(format!("{}.json", safe.trim()));
    crate::util::atomic_write(&path, to_json(cfg).as_bytes()).map_err(|e| e.to_string())?;
    Ok(path)
}
