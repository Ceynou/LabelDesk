//! Interface tests: drive the real workspace with simulated mouse and keyboard input.

use super::*;
use crate::assist::Pass;
use egui::{Event, PointerButton, Pos2, RawInput};

struct H {
    ctx: egui::Context,
    app: App,
    t: f64,
    _dir: PathBuf,
    cursor: egui::CursorIcon,
}

impl H {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("labeldesk-ui-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ctx = egui::Context::default();
        let mut app = App::base(&ctx, None);
        app.set_store(crate::sample::create_project(&dir, "you").unwrap());
        let mut h = H { ctx, app, t: 0.0, _dir: dir, cursor: egui::CursorIcon::Default };
        for _ in 0..3 {
            h.frame(vec![]);
        }
        h
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.t += 0.05;
        // a wheel event's modifiers are held down for that frame, as on a real keyboard
        let mut events = events;
        if let Some(m) = events.iter().find_map(|e| if let Event::MouseWheel { modifiers, .. } = e { Some(*modifiers) } else { None }) {
            events.insert(0, Event::ModifiersChanged(m));
            events.push(Event::ModifiersChanged(Modifiers::NONE));
        }
        let raw = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1500.0, 940.0))), time: Some(self.t), events, ..Default::default() };
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(raw, |ui| app.frame_ui(ui));
        out.textures_delta.clear();
        self.cursor = out.platform_output.cursor_icon;
    }

    fn s(&self, p: P) -> Pos2 {
        self.app.canvas_rect.min + self.app.view.offset + vec2(p[0] as f32, p[1] as f32) * self.app.view.zoom
    }

    fn btn(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
    }

    fn click(&mut self, p: P) {
        let pos = self.s(p);
        self.frame(vec![Event::PointerMoved(pos)]);
        self.frame(vec![Self::btn(pos, true)]);
        self.frame(vec![Self::btn(pos, false)]);
        self.t += 0.6;
        self.frame(vec![]);
    }

    fn drag(&mut self, a: P, b: P) {
        let (pa, pb) = (self.s(a), self.s(b));
        self.frame(vec![Event::PointerMoved(pa)]);
        self.frame(vec![Self::btn(pa, true)]);
        for k in 1..=6 {
            self.frame(vec![Event::PointerMoved(pa + (pb - pa) * (k as f32 / 6.0))]);
        }
        self.frame(vec![Self::btn(pb, false)]);
        self.t += 0.6;
        self.frame(vec![]);
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        self.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
        self.frame(vec![Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers }]);
    }

    fn page(&self) -> &PageFile {
        self.app.cur().unwrap()
    }
}

fn near(a: P, b: P) -> bool {
    (a[0] - b[0]).abs() < 3.0 && (a[1] - b[1]).abs() < 3.0
}

#[test]
fn draw_box_rotate_and_type_text() {
    let mut h = H::new("box");
    h.app.go_to(3); // blank splash page
    h.frame(vec![]);
    h.frame(vec![]);
    h.key(Key::B, Modifiers::NONE);
    assert_eq!(h.app.tool, Tool::Box);
    h.key(Key::Num4, Modifiers::NONE);
    assert_eq!(h.app.draw_level, Level::Line);
    h.drag([100.0, 100.0], [300.0, 160.0]);
    assert_eq!(h.page().annotations.len(), 1);
    let a = h.page().annotations[0].clone();
    let Geometry::Box { x, y, w, h: bh, .. } = a.geometry else { panic!("not a box") };
    assert!(near([x, y], [100.0, 100.0]) && near([x + w, y + bh], [300.0, 160.0]), "{x} {y} {w} {bh}");
    assert!(a.transcription.is_some(), "line level gets an empty transcription to fill in");
    // rotate with the round handle
    h.key(Key::V, Modifiers::NONE);
    let rot = h.app.handles(&a, h.app.view.zoom).into_iter().find(|(k, _)| *k == Handle::Rotate).unwrap().1;
    h.drag(rot, [320.0, 130.0]);
    let Geometry::Box { rotation_deg, .. } = h.page().annotations[0].geometry else { panic!() };
    assert!((rotation_deg - 90.0).abs() < 5.0, "rotation {rotation_deg}");
    // typing text is an edit of the same annotation, with the same id
    let id = a.id.clone();
    h.app.cur_mut().unwrap().get_mut(&id).unwrap().transcription.as_mut().unwrap().text = "ドン".into();
    h.frame(vec![]);
    let a2 = h.page().get(&id).unwrap().clone();
    assert_eq!(a2.text(), "ドン");
    assert!(a2.revision >= 2);
    assert!(matches!(a2.geometry, Geometry::Box { rotation_deg, .. } if (rotation_deg - 90.0).abs() < 5.0), "text edit kept the geometry");
    // undo the text, then the rotation
    h.key(Key::Z, Modifiers::COMMAND);
    assert_eq!(h.page().get(&id).unwrap().text(), "");
}

#[test]
fn quad_tool_and_reading_order_tool() {
    let mut h = H::new("quad");
    h.app.go_to(3);
    h.frame(vec![]);
    h.key(Key::Q, Modifiers::NONE);
    for p in [[100.0, 100.0], [300.0, 130.0], [280.0, 220.0], [90.0, 180.0]] {
        h.click(p);
    }
    let quads: Vec<&Annotation> = h.page().annotations.iter().filter(|a| matches!(a.geometry, Geometry::Quad { .. })).collect();
    assert_eq!(quads.len(), 1);
    assert!(crate::geom::quad_order_ok(&quads[0].geometry.corners().unwrap()));
    h.key(Key::B, Modifiers::NONE);
    h.drag([400.0, 100.0], [500.0, 160.0]);
    let ids: Vec<String> = h.page().annotations.iter().map(|a| a.id.clone()).collect();
    // reading order: click the box first, then the quad
    h.key(Key::O, Modifiers::NONE);
    h.click([450.0, 130.0]);
    h.click([200.0, 150.0]);
    let order = |id: &str| h.page().get(id).unwrap().reading_order;
    assert_eq!(order(&ids[1]), Some(1));
    assert_eq!(order(&ids[0]), Some(2));
}

#[test]
fn editing_approved_text_by_moving_it_needs_rereview() {
    let mut h = H::new("rereview");
    let a = h.page().annotations.iter().find(|a| a.text() == "どうして").unwrap().clone();
    assert_eq!(a.review.state, ReviewState::HumanReviewed);
    h.key(Key::V, Modifiers::NONE);
    let (lo, hi) = a.geometry.bounds();
    let c = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
    h.click(c);
    assert_eq!(h.app.selection, vec![a.id.clone()]);
    h.drag(c, [c[0] + 24.0, c[1] + 16.0]);
    let b = h.page().get(&a.id).unwrap().clone();
    assert_eq!(b.text(), "どうして", "moving keeps the text");
    assert_ne!(b.geometry, a.geometry, "moved");
    assert!(b.review.needs_rereview, "{:#?}", b.review);
    assert!(b.review.approvals.iter().any(|x| x.dimension == Dimension::Geometry && x.invalidated.is_some()));
    assert!(b.review.approvals.iter().any(|x| x.dimension == Dimension::Transcription && x.invalidated.is_none()));
    assert_eq!(b.provenance.fields["geometry"], FieldState::ChangedAfterVerification);
    // another reviewer approves again from the keyboard
    h.app.settings.user = "second.reviewer".into();
    h.key(Key::Enter, Modifiers::COMMAND | Modifiers::SHIFT);
    let c2 = h.page().get(&a.id).unwrap().clone();
    assert!(!c2.review.needs_rereview, "{:?}", h.app.message);
    assert_eq!(c2.review.state, ReviewState::HumanReviewed);
    // save with Ctrl+S writes the page file
    h.key(Key::S, Modifiers::COMMAND);
    assert!(!h.app.is_dirty());
    let on_disk = std::fs::read_to_string(h.app.store.as_ref().unwrap().page_path(&h.page().page_id)).unwrap();
    assert!(on_disk.contains("second.reviewer"));
}

#[test]
fn flatten_tab_preview_follows_corner_drags() {
    let mut h = H::new("flat");
    let sign = h.page().annotations.iter().find(|a| a.level == Level::Container && a.classes.contains("diegetic")).unwrap().clone();
    h.app.selection = vec![sign.id.clone()];
    h.app.tab = Tab::Flatten;
    h.frame(vec![]);
    h.frame(vec![]);
    let key0 = h.app.preview.as_ref().map(|p| p.key.clone()).expect("preview made");
    let src = sign.rectification.as_ref().unwrap().source;
    h.key(Key::V, Modifiers::NONE);
    h.drag(src[1], [src[1][0] + 8.0, src[1][1] - 6.0]);
    h.frame(vec![]);
    let s2 = h.page().get(&sign.id).unwrap().rectification.clone().unwrap();
    assert!(near(s2.source[1], [src[1][0] + 8.0, src[1][1] - 6.0]), "{:?}", s2.source[1]);
    assert_eq!(h.page().get(&sign.id).unwrap().geometry, sign.geometry, "the shape itself is untouched");
    assert_ne!(h.app.preview.as_ref().unwrap().key, key0, "preview recomputed");
}

fn review_on(h: &mut H, text: &str) -> String {
    review_pass(h, text, Pass::Rest)
}

fn review_pass(h: &mut H, text: &str, pass: Pass) -> String {
    h.key(Key::F6, Modifiers::NONE);
    assert!(h.app.review.is_some(), "F6 enters review mode");
    assert!(h.app.review.as_ref().unwrap().setup, "a new review starts with the workflow choices");
    h.key(Key::Enter, Modifiers::NONE);
    assert!(!h.app.review.as_ref().unwrap().setup, "Enter starts it");
    let pos = h.app.review.as_ref().unwrap().session.items.iter().position(|i| i.pass == pass && i.annotation_id.as_ref().and_then(|id| h.page().get(id)).is_some_and(|a| a.text() == text)).unwrap();
    h.app.review_goto(pos);
    h.frame(vec![]);
    h.frame(vec![]);
    h.app.selection[0].clone()
}

fn screen_rect(h: &H, id: &str) -> Rect {
    let (lo, hi) = h.page().get(id).unwrap().geometry.bounds();
    Rect::from_two_pos(h.s(lo), h.s(hi))
}

#[test]
fn review_frames_toggles_views_and_moves_with_the_keyboard() {
    let mut h = H::new("review-views");
    let fit_zoom = h.app.view.zoom;
    let id = review_pass(&mut h, "いらっしゃいませ", Pass::Transcription);
    let canvas = h.app.canvas_rect;
    let r = screen_rect(&h, &id);
    assert!(h.app.view.zoom > fit_zoom * 1.5, "focused view zooms in: {} vs {fit_zoom}", h.app.view.zoom);
    assert!(canvas.contains_rect(r), "the whole annotation is visible: {r:?} in {canvas:?}");
    assert!(r.height() > canvas.height() * 0.45, "and fills most of the view");
    // Space: clean context view and back
    let focused = h.app.view.zoom;
    h.key(Key::Space, Modifiers::NONE);
    assert!(h.app.view.zoom < focused * 0.8, "context view zooms out");
    h.key(Key::Space, Modifiers::NONE);
    assert!((h.app.view.zoom - focused).abs() < 1e-3);
    h.key(Key::P, Modifiers::NONE);
    assert!(h.app.view.zoom < focused * 0.6, "page view");
    h.key(Key::P, Modifiers::NONE);
    // T overlay, B border
    let (o, b) = { let r = h.app.review.as_ref().unwrap(); (r.overlay, r.active_border) };
    h.key(Key::T, Modifiers::NONE);
    h.key(Key::B, Modifiers::NONE);
    let r2 = h.app.review.as_ref().unwrap();
    assert_eq!((r2.overlay, r2.active_border), (!o, !b));
    // Down / Up move through the queue
    let pos = h.app.review.as_ref().unwrap().session.pos;
    h.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(h.app.review.as_ref().unwrap().session.pos, pos + 1);
    assert_ne!(h.app.selection[0], id);
    h.key(Key::ArrowUp, Modifiers::NONE);
    assert_eq!(h.app.selection[0], id);
}

#[test]
fn enter_points_at_missing_fields_then_approves_and_advances() {
    let mut h = H::new("review-approve");
    let id = review_on(&mut h, "いらっしゃいませ");
    let pos = h.app.review.as_ref().unwrap().session.pos;
    h.key(Key::Enter, Modifiers::NONE);
    assert_eq!(h.app.review.as_ref().unwrap().session.pos, pos, "incomplete: stays");
    let msg = h.app.message.clone().map(|m| m.0).unwrap_or_else(|| panic!("no message; wants kb {}", h.ctx.egui_wants_keyboard_input()));
    assert!(msg.contains("Legibility"), "{msg}");
    assert_eq!(h.page().get(&id).unwrap().recognizability, None, "nothing invented");
    h.key(Key::Num1, Modifiers::NONE); // Readable
    assert_eq!(h.page().get(&id).unwrap().recognizability, Some(Recognizability::Readable));
    h.key(Key::Y, Modifiers::NONE); // use the suggested text type (dialogue, from the balloon)
    assert!(h.page().get(&id).unwrap().classes.contains("story"));
    h.key(Key::Enter, Modifiers::NONE);
    let a = h.app.store.as_ref().unwrap().pages.iter().find_map(|p| p.get(&id)).unwrap().clone();
    assert_eq!(a.review.state, ReviewState::HumanReviewed, "{:?}", h.app.message);
    assert_eq!(h.app.review.as_ref().unwrap().session.pos, pos + 1, "approve and next");
    assert!(h.app.review.as_ref().unwrap().session.done.contains(&pos));
}

#[test]
fn character_boxes_from_the_keyboard_and_resume_later() {
    let mut h = H::new("review-chars");
    let id = review_pass(&mut h, "いらっしゃいませ", Pass::CharBoxes);
    h.key(Key::C, Modifiers::NONE);
    let kids = crate::assist::chars_of(h.page(), &id).len();
    assert_eq!(kids, 8, "C proposes the eight boxes");
    assert!(crate::assist::chars_of(h.page(), &id).iter().all(|c| c.review.state == ReviewState::AiProposed));
    // resizing one proposal keeps it (and every other box) a visible proposal
    let first = chars_sorted(&h, &id)[0].clone();
    h.app.selection = vec![first.id.clone()];
    h.frame(vec![]);
    let focus = h.app.review_focus().expect("focused view");
    assert!(chars_sorted(&h, &id).iter().all(|c| focus.contains(&c.id)), "all eight boxes stay visible while one is selected");
    h.key(Key::ArrowDown, Modifiers::SHIFT);
    let resized = h.page().get(&first.id).unwrap().clone();
    assert_ne!(resized.geometry, first.geometry, "Shift+arrow grows the selected box");
    assert_eq!(resized.review.state, ReviewState::AiProposed, "still a proposal after resizing");
    assert_eq!(resized.provenance.fields["geometry"], FieldState::Corrected, "and it keeps its new size (no longer refitted)");
    assert!(chars_sorted(&h, &id).iter().all(|c| c.review.state == ReviewState::AiProposed));
    h.app.selection = vec![id.clone()];
    h.key(Key::C, Modifiers::NONE);
    assert!(crate::assist::chars_of(h.page(), &id).iter().all(|c| c.review.state == ReviewState::Draft), "C again accepts them (as drafts)");
    assert_eq!(crate::assist::chars_of(h.page(), &id).len(), 8);
    h.key(Key::Z, Modifiers::COMMAND);
    assert!(crate::assist::chars_of(h.page(), &id).iter().all(|c| c.review.state == ReviewState::AiProposed), "undo works in review");
    // interrupt and resume
    h.key(Key::ArrowDown, Modifiers::NONE);
    let pos = h.app.review.as_ref().unwrap().session.pos;
    h.key(Key::Escape, Modifiers::NONE);
    assert!(h.app.review.is_none());
    h.key(Key::F6, Modifiers::NONE);
    assert_eq!(h.app.review.as_ref().unwrap().session.pos, pos, "resumed where we left off");
}

/// Fills a page with many labels and reports how long a frame takes.
fn crowded(h: &mut H, n_lines: usize) {
    h.app.go_to(3);
    h.frame(vec![]);
    let pid = h.page().page_id.clone();
    let p = h.app.cur_mut().unwrap();
    for i in 0..n_lines {
        let (x, y) = (60.0 + (i % 40) as f64 * 20.0, 60.0 + (i / 40) as f64 * 30.0);
        let mut a = Annotation::new(format!("a-stress-{i}"), Level::Line, &pid, Geometry::Box { x, y, w: 16.0, h: 26.0, rotation_deg: 0.0 }, "t", "t");
        a.transcription = Some(Transcription { text: "テスト文字".into(), writing_mode: WritingMode::VerticalRl, direction: Direction::Ttb, ..Default::default() });
        a.reading_order = Some(i as u32 + 1);
        p.annotations.push(a);
        for k in 0..3 {
            let mut c = Annotation::new(format!("a-stress-{i}-{k}"), Level::Char, &pid, Geometry::Box { x, y: y + k as f64 * 8.0, w: 16.0, h: 8.0, rotation_deg: 0.0 }, "t", "t");
            c.parent = Some(format!("a-stress-{i}"));
            c.transcription = Some(Transcription { text: "テ".into(), ..Default::default() });
            p.annotations.push(c);
        }
    }
    h.app.rebaseline();
}

#[test]
fn crowded_page_stays_fast() {
    let mut h = H::new("perf");
    crowded(&mut h, 1200);
    h.frame(vec![]);
    let t = std::time::Instant::now();
    let n = 20;
    for k in 0..n {
        let p = h.s([100.0 + k as f64, 100.0]);
        h.frame(vec![Event::PointerMoved(p)]);
    }
    let per = t.elapsed().as_secs_f64() * 1000.0 / n as f64;
    eprintln!("PERF: {per:.1} ms per frame with {} annotations", h.page().annotations.len());
    assert!(per < 250.0, "a crowded page must stay interactive ({per:.0} ms per frame)");
}

#[test]
fn crowded_page_profile() {
    let mut h = H::new("perf2");
    crowded(&mut h, 300);
    let cfg = h.app.cfg();
    let page = h.page().clone();
    let t = std::time::Instant::now();
    let _ = crate::validate::validate_page(&cfg, &page, None);
    eprintln!("PROFILE validate {:?}", t.elapsed());
    let t = std::time::Instant::now();
    let _ = crate::assist::metrics(&[&page], &cfg);
    eprintln!("PROFILE metrics {:?}", t.elapsed());
    let t = std::time::Instant::now();
    let _ = crate::assist::suggest_order(&page, &cfg, Direction::Rtl);
    eprintln!("PROFILE suggest_order {:?}", t.elapsed());
    let t = std::time::Instant::now();
    let _ = crate::assist::order_suspects(&page, &cfg, Direction::Rtl);
    eprintln!("PROFILE suspects {:?}", t.elapsed());
    let t = std::time::Instant::now();
    h.frame(vec![]);
    eprintln!("PROFILE frame {:?}", t.elapsed());
    let t = std::time::Instant::now();
    h.frame(vec![]);
    eprintln!("PROFILE frame2 {:?}", t.elapsed());
}


fn line_id(h: &H, text: &str) -> String {
    h.page().annotations.iter().find(|a| a.level == Level::Line && a.text() == text).unwrap().id.clone()
}

#[test]
fn rectangular_quads_become_boxes_and_skewed_ones_do_not() {
    let r = crate::geom::rect_corners_unordered([200.0, 100.0], (120.0, 40.0), 12f64.to_radians());
    let b = crate::assist::quad_to_box(&Geometry::Quad { points: r }).expect("a rotated rectangle qualifies");
    let Geometry::Box { w, h, rotation_deg, .. } = b else { panic!() };
    assert!((w - 120.0).abs() < 0.1 && (h - 40.0).abs() < 0.1 && (rotation_deg - 12.0).abs() < 0.1);
    for (o, n) in b.outline().iter().zip(r.iter()) {
        assert!(crate::geom::dist(*o, *n) < 0.2, "same corners after conversion");
    }
    let skew = [[0.0, 0.0], [100.0, 0.0], [120.0, 40.0], [20.0, 40.0]];
    assert!(crate::assist::quad_to_box(&Geometry::Quad { points: skew }).is_none());
    // the sign's perspective quadrilateral stays a quadrilateral
    let mut h = H::new("q2b");
    let sign = h.page().annotations.iter().find(|a| a.level == Level::Container && a.classes.contains("diegetic")).unwrap().clone();
    assert!(crate::assist::quad_to_box(&sign.geometry).is_none());
    // a rectangle drawn with the quad tool converts from the menu action
    h.app.go_to(3);
    h.frame(vec![]);
    h.key(Key::Q, Modifiers::NONE);
    h.drag([100.0, 100.0], [300.0, 180.0]);
    let id = h.app.selection[0].clone();
    let ctx = h.ctx.clone();
    h.app.convert_quads(&ctx, false);
    assert!(matches!(h.page().get(&id).unwrap().geometry, Geometry::Box { .. }));
}

#[test]
fn tightening_finds_the_text_inside_a_loose_box() {
    let mut h = H::new("tight");
    let id = line_id(&h, "どうして");
    let truth = h.page().get(&id).unwrap().geometry.clone();
    let Geometry::Box { x, y, w, h: bh, .. } = truth.clone() else { panic!() };
    // loosen the box by 15 px on each side, then tighten it
    h.app.cur_mut().unwrap().get_mut(&id).unwrap().geometry = Geometry::Box { x: x - 15.0, y: y - 15.0, w: w + 30.0, h: bh + 30.0, rotation_deg: 0.0 };
    h.app.rebaseline();
    h.app.selection = vec![id.clone()];
    h.frame(vec![]);
    assert!(h.app.tighten_suggestion().is_some(), "a looser box gets a suggestion");
    h.key(Key::T, Modifiers::COMMAND);
    let Geometry::Box { x: nx, y: ny, w: nw, h: nh, .. } = h.page().get(&id).unwrap().geometry.clone() else { panic!() };
    assert!(nw < w + 10.0 && nh < bh + 10.0, "tightened: {nw}x{nh} vs text {w}x{bh}");
    assert!(nx >= x - 6.0 && ny >= y - 6.0 && nx + nw <= x + w + 6.0 && ny + nh <= y + bh + 6.0, "still holds the text");
    assert!(h.app.tighten_suggestion().is_none(), "no further suggestion once tight");
    h.key(Key::Z, Modifiers::COMMAND);
    assert!(matches!(h.page().get(&id).unwrap().geometry, Geometry::Box { w: ww, .. } if (ww - (w + 30.0)).abs() < 0.01), "undo restores");
}

#[test]
fn quads_resize_from_their_edges_with_a_resize_cursor() {
    let mut h = H::new("edges");
    h.app.go_to(3);
    h.frame(vec![]);
    h.key(Key::Q, Modifiers::NONE);
    // a trapezoid (not a rectangle, so it stays a quadrilateral)
    for p in [[100.0, 100.0], [300.0, 100.0], [300.0, 200.0], [60.0, 200.0]] {
        h.click(p);
    }
    h.key(Key::V, Modifiers::NONE);
    let id = h.app.selection[0].clone();
    assert!(matches!(h.page().get(&id).unwrap().geometry, Geometry::Quad { .. }));
    // hover the right edge's middle handle: a horizontal double arrow
    let mid = h.s([300.0, 150.0]);
    h.frame(vec![Event::PointerMoved(mid)]);
    h.frame(vec![Event::PointerMoved(mid)]);
    assert_eq!(h.cursor, egui::CursorIcon::ResizeHorizontal);
    // and anywhere else along that edge too
    let near_top = h.s([300.0, 118.0]);
    h.frame(vec![Event::PointerMoved(near_top)]);
    h.frame(vec![Event::PointerMoved(near_top)]);
    assert_eq!(h.cursor, egui::CursorIcon::ResizeHorizontal, "edges resize away from their middle");
    h.drag([300.0, 118.0], [340.0, 128.0]);
    let Geometry::Quad { points } = h.page().get(&id).unwrap().geometry.clone() else { panic!() };
    assert!((points[1][0] - 340.0).abs() < 2.0 && (points[2][0] - 340.0).abs() < 2.0, "both right corners moved: {points:?}");
    assert!((points[1][1] - 100.0).abs() < 0.5 && (points[2][1] - 200.0).abs() < 0.5, "the edge kept its direction");
    // a box corner shows a diagonal arrow
    h.key(Key::B, Modifiers::NONE);
    h.drag([400.0, 300.0], [500.0, 360.0]);
    h.key(Key::V, Modifiers::NONE);
    let br = h.s([500.0, 360.0]);
    h.frame(vec![Event::PointerMoved(br)]);
    h.frame(vec![Event::PointerMoved(br)]);
    assert_eq!(h.cursor, egui::CursorIcon::ResizeNwSe);
}

#[test]
fn proposed_characters_follow_the_line_while_it_is_resized() {
    let mut h = H::new("refit");
    let id = line_id(&h, "いらっしゃいませ");
    h.app.selection = vec![id.clone()];
    h.frame(vec![]);
    h.key(Key::C, Modifiers::NONE);
    assert_eq!(crate::assist::chars_of(h.page(), &id).len(), 8);
    let Geometry::Box { x, y, w, h: bh, .. } = h.page().get(&id).unwrap().geometry.clone() else { panic!() };
    // drag the bottom edge down by 40 px
    h.app.selection = vec![id.clone()];
    h.key(Key::V, Modifiers::NONE);
    h.drag([x + w / 2.0, y + bh], [x + w / 2.0, y + bh + 40.0]);
    let kids = crate::assist::chars_of(h.page(), &id);
    let bottom = kids.iter().map(|c| c.geometry.bounds().1[1]).fold(0.0, f64::max);
    assert!((bottom - (y + bh + 40.0)).abs() < 2.5, "last character follows the new bottom: {bottom} vs {}", y + bh + 40.0);
    assert!(kids.iter().all(|c| crate::assist::untouched_proposal(c)), "refitted boxes are still untouched proposals");
}

#[test]
fn nearby_lines_get_a_text_region_and_nesting_follows_levels() {
    let mut h = H::new("regions");
    let a = line_id(&h, "どうして");
    let b = line_id(&h, "ここに？");
    let bubble = h.page().get(&a).unwrap().parent.clone().unwrap();
    let sugg = crate::assist::suggest_regions(h.page());
    assert!(sugg.iter().any(|s| s.lines.contains(&a) && s.lines.contains(&b)), "{sugg:?}");
    h.app.selection = vec![a.clone()];
    h.frame(vec![]);
    h.key(Key::G, Modifiers::COMMAND);
    let region = h.page().get(&a).unwrap().parent.clone().unwrap();
    let r = h.page().get(&region).unwrap().clone();
    assert_eq!(r.level, Level::Region);
    assert_eq!(r.parent.as_deref(), Some(bubble.as_str()), "region sits in the balloon");
    assert_eq!(h.page().get(&b).unwrap().parent.as_deref(), Some(region.as_str()));
    assert_eq!(r.review.state, ReviewState::AiProposed, "a proposal, not ground truth");
    let issues = crate::validate::validate_page(&h.app.cfg(), h.page(), None);
    assert!(!issues.iter().any(|i| i.rule == "parent_level"), "{issues:?}");
    // drawing a container around lines adopts them; a line can't become a panel's parent
    h.app.go_to(3);
    h.frame(vec![]);
    h.key(Key::Num4, Modifiers::NONE);
    h.key(Key::B, Modifiers::NONE);
    h.drag([100.0, 100.0], [130.0, 300.0]);
    h.drag([150.0, 100.0], [180.0, 300.0]);
    let lines: Vec<String> = h.page().annotations.iter().filter(|a| a.level == Level::Line).map(|a| a.id.clone()).collect();
    h.key(Key::Num2, Modifiers::NONE);
    h.drag([80.0, 80.0], [200.0, 320.0]);
    let cont = h.app.selection[0].clone();
    assert_eq!(h.page().get(&cont).unwrap().level, Level::Container);
    let dbg: Vec<_> = h.page().annotations.iter().map(|a| (a.level, a.id.clone(), a.parent.clone(), a.geometry.bounds())).collect();
    assert!(lines.iter().all(|l| h.page().get(l).unwrap().parent.as_deref() == Some(cont.as_str())), "the container adopted both lines: {cont} {dbg:#?}");
    assert!(crate::assist::parent_allowed(Level::Char, Level::Line) && !crate::assist::parent_allowed(Level::Panel, Level::Line));
}

#[test]
fn page_tree_folds_characters_under_their_line() {
    let mut h = H::new("tree");
    let line = line_id(&h, "喫茶店");
    h.app.selection.clear();
    h.frame(vec![]);
    // characters of a line are folded by default; toggling unfolds them
    assert!(!h.app.tree_toggled.contains(&line));
    h.app.tree_toggled.insert(line.clone());
    h.frame(vec![]);
    h.app.tree_toggled.clear();
    h.frame(vec![]);
}

#[test]
fn canvas_does_not_jump_when_selecting() {
    let mut h = H::new("jump");
    h.app.go_to(3);
    h.frame(vec![]);
    h.frame(vec![]);
    let before = h.app.canvas_rect;
    h.key(Key::Num4, Modifiers::NONE);
    h.key(Key::B, Modifiers::NONE);
    h.drag([100.0, 100.0], [130.0, 300.0]);
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(h.app.canvas_rect, before, "selecting must not resize the page area");
}

#[test]
fn character_cells_can_be_sized_one_by_one() {
    let mut h = H::new("cells");
    let id = line_id(&h, "いらっしゃいませ");
    h.app.selection = vec![id.clone()];
    h.key(Key::V, Modifiers::NONE);
    h.frame(vec![]);
    let borders = h.app.cell_borders();
    assert_eq!(borders.len(), 7, "eight previewed cells have seven borders");
    // drag the first border (between い and ら) 30 px down, with a resize cursor
    let (_, a, b) = borders[0].clone();
    let mid = h.app.border_grip(a, b);
    let sp = h.s(mid);
    h.frame(vec![Event::PointerMoved(sp)]);
    h.frame(vec![Event::PointerMoved(sp)]);
    assert_eq!(h.cursor, egui::CursorIcon::ResizeVertical, "vertical text: borders move up and down");
    h.drag(mid, [mid[0], mid[1] + 30.0]);
    assert!(h.app.preview_splits(&id).is_some(), "the preview remembers the new border");
    let line = h.page().get(&id).unwrap().clone();
    let (cells, _) = crate::assist::propose_chars_split(&line, h.page(), &h.app.cfg().quick.chars, h.app.preview_splits(&id).as_ref());
    let height = |q: &[[f64; 2]; 4]| q[3][1] - q[0][1];
    assert!(height(&cells[0].quad) > height(&cells[1].quad) + 20.0, "first cell is now taller than the second");
    // C creates the boxes with these sizes
    h.key(Key::C, Modifiers::NONE);
    let mut kids: Vec<Annotation> = crate::assist::chars_of(h.page(), &id).into_iter().cloned().collect();
    kids.sort_by_key(|c| c.reading_order);
    assert_eq!(kids.len(), 8);
    let hk = |c: &Annotation| { let (lo, hi) = c.geometry.bounds(); hi[1] - lo[1] };
    let (h0, h1) = (hk(&kids[0]), hk(&kids[1]));
    assert!(h0 > h1 + 20.0, "created boxes keep the chosen sizes: {h0} vs {h1}");
    // resizing the line keeps each cell's share
    let Geometry::Box { x, y, w, h: bh, .. } = line.geometry.clone() else { panic!() };
    h.drag([x + w / 2.0, y + bh], [x + w / 2.0, y + bh + 40.0]);
    let mut kids: Vec<Annotation> = crate::assist::chars_of(h.page(), &id).into_iter().cloned().collect();
    kids.sort_by_key(|c| c.reading_order);
    let ratio_before = h0 / h1;
    let ratio_after = hk(&kids[0]) / hk(&kids[1]);
    assert!((ratio_before - ratio_after).abs() < 0.05, "proportions kept: {ratio_before} vs {ratio_after}");
    // the border between two created boxes can be dragged too; both boxes follow
    let pair = h.app.cell_borders();
    assert_eq!(pair.len(), 7, "borders between the created boxes");
    let (_, a, b) = pair[3].clone();
    let mid = h.app.border_grip(a, b);
    let (k3, k4) = (hk(&kids[3]), hk(&kids[4]));
    h.drag(mid, [mid[0], mid[1] - 12.0]);
    let mut kids: Vec<Annotation> = crate::assist::chars_of(h.page(), &id).into_iter().cloned().collect();
    kids.sort_by_key(|c| c.reading_order);
    assert!(hk(&kids[3]) < k3 - 6.0 && hk(&kids[4]) > k4 + 6.0, "one shrinks, its neighbour grows");
    assert!((kids[3].geometry.bounds().1[1] - kids[4].geometry.bounds().0[1]).abs() < 0.5, "they still touch");
    assert!(!crate::assist::untouched_proposal(&kids[3]), "a person adjusted it");
}

fn chars_sorted(h: &H, line: &str) -> Vec<Annotation> {
    let mut v: Vec<Annotation> = crate::assist::chars_of(h.page(), line).into_iter().cloned().collect();
    v.sort_by_key(|c| c.reading_order);
    v
}

#[test]
fn next_item_stays_on_the_same_line() {
    let mut h = H::new("next");
    let long = line_id(&h, "いらっしゃいませ");
    let short = line_id(&h, "どうして");
    for id in [&long, &short] {
        let id = id.clone();
        h.app.op(|p, cfg, user, now| crate::assist::regenerate_chars(p, &id, cfg, user, now));
    }
    let kids = chars_sorted(&h, &long);
    h.app.selection = vec![kids[4].id.clone()];
    h.key(Key::N, Modifiers::NONE);
    assert_eq!(h.app.selection, vec![kids[5].id.clone()], "the 6th character of the same line comes next");
}

#[test]
fn merging_characters_undoes_in_one_step() {
    let mut h = H::new("merge-undo");
    let id = line_id(&h, "いらっしゃいませ");
    let lid = id.clone();
    h.app.op(|p, cfg, user, now| crate::assist::regenerate_chars(p, &lid, cfg, user, now));
    let before = h.page().clone();
    let kids = chars_sorted(&h, &id);
    h.app.selection = vec![kids[0].id.clone(), kids[1].id.clone()];
    h.key(Key::M, Modifiers::NONE);
    let merged = h.page().get(&kids[0].id).unwrap().clone();
    assert_eq!(merged.text(), "いら", "characters join without a line break");
    assert!(h.page().get(&kids[1].id).is_none());
    h.key(Key::Z, Modifiers::COMMAND);
    assert_eq!(h.page().get(&kids[0].id).unwrap().geometry, before.get(&kids[0].id).unwrap().geometry, "one undo restores the first box too");
    assert_eq!(h.page().get(&kids[0].id).unwrap().text(), "い");
    assert!(h.page().get(&kids[1].id).is_some());
}

#[test]
fn review_buttons_act_on_the_reviewed_line_and_own_work_is_submitted() {
    let mut h = H::new("review-own");
    // this line was typed by the reviewer themself
    let lid = line_id(&h, "いらっしゃいませ");
    h.app.cur_mut().unwrap().get_mut(&lid).unwrap().created.by = "you".into();
    h.app.rebaseline();
    let id = review_on(&mut h, "いらっしゃいませ");
    // clicking a character on the page must not redirect the review actions
    h.key(Key::C, Modifiers::NONE);
    let first_char = chars_sorted(&h, &id)[0].clone();
    h.app.selection = vec![first_char.id.clone()];
    h.key(Key::Num1, Modifiers::NONE);
    assert_eq!(h.page().get(&id).unwrap().recognizability, Some(Recognizability::Readable), "answer went to the reviewed line");
    assert_eq!(h.page().get(&first_char.id).unwrap().recognizability, None);
    h.key(Key::Y, Modifiers::NONE); // text type from the balloon
    h.key(Key::C, Modifiers::NONE); // accept the character boxes
    // the reviewer is the person who last changed it: approval is refused by policy, so it is submitted
    let pos = h.app.review.as_ref().unwrap().session.pos;
    h.key(Key::Enter, Modifiers::NONE);
    let a = h.app.store.as_ref().unwrap().pages.iter().find_map(|p| p.get(&id)).unwrap().clone();
    assert_eq!(h.app.review.as_ref().unwrap().session.pos, pos + 1, "moved on: {:?}", h.app.message);
    assert_eq!(a.review.state, ReviewState::Submitted);
    assert!(a.review.approvals.is_empty());
    assert_eq!(a.checks["recognizability"].state, CheckState::Confirmed);
}

#[test]
fn rectangles_are_boxes_and_shapes_convert() {
    let mut h = H::new("shapes2");
    h.app.go_to(3);
    h.frame(vec![]);
    h.key(Key::Q, Modifiers::NONE);
    h.drag([100.0, 100.0], [300.0, 180.0]);
    let id = h.app.selection[0].clone();
    assert!(matches!(h.page().get(&id).unwrap().geometry, Geometry::Box { .. }), "a rectangle drawn with the quadrilateral tool is a box");
    // convert to a quadrilateral on purpose: it stays one even after editing a corner
    let ctx = h.ctx.clone();
    h.app.convert_selection(&ctx, "quad");
    h.key(Key::V, Modifiers::NONE);
    h.drag([300.0, 180.0], [301.0, 181.0]);
    assert!(matches!(h.page().get(&id).unwrap().geometry, Geometry::Quad { .. }));
    h.app.convert_selection(&ctx, "polygon");
    assert!(matches!(&h.page().get(&id).unwrap().geometry, Geometry::Polygon { points } if points.len() == 4));
    h.app.convert_selection(&ctx, "box");
    assert!(matches!(h.page().get(&id).unwrap().geometry, Geometry::Box { .. }));
    // double-clicking an edge adds a point (the box becomes a polygon)
    let p = h.s([200.0, 100.0]);
    h.frame(vec![Event::PointerMoved(p)]);
    for _ in 0..2 {
        h.frame(vec![H::btn(p, true)]);
        h.frame(vec![H::btn(p, false)]);
    }
    h.t += 0.6;
    h.frame(vec![]);
    assert!(matches!(&h.page().get(&id).unwrap().geometry, Geometry::Polygon { points } if points.len() == 5), "{:?}", h.page().get(&id).unwrap().geometry);
    // nearly level boxes get a straighten suggestion
    let g = Geometry::Box { x: 0.0, y: 0.0, w: 100.0, h: 20.0, rotation_deg: 1.4 };
    assert!(crate::assist::straighten(&g, 3.0).is_some());
    assert!(crate::assist::straighten(&Geometry::Box { x: 0.0, y: 0.0, w: 100.0, h: 20.0, rotation_deg: 12.0 }, 3.0).is_none());
}

#[test]
fn ctrl_click_adds_to_the_selection() {
    let mut h = H::new("ctrl");
    let a = line_id(&h, "どうして");
    let b = line_id(&h, "ここに？");
    h.key(Key::V, Modifiers::NONE);
    let ca = h.page().get(&a).unwrap().geometry.bounds();
    let cb = h.page().get(&b).unwrap().geometry.bounds();
    h.click([(ca.0[0] + ca.1[0]) / 2.0, (ca.0[1] + ca.1[1]) / 2.0 + 30.0]);
    let pb = h.s([(cb.0[0] + cb.1[0]) / 2.0, (cb.0[1] + cb.1[1]) / 2.0 + 30.0]);
    h.frame(vec![Event::ModifiersChanged(Modifiers::COMMAND), Event::PointerMoved(pb)]);
    h.frame(vec![Event::ModifiersChanged(Modifiers::COMMAND), Event::PointerButton { pos: pb, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::COMMAND }]);
    h.frame(vec![Event::ModifiersChanged(Modifiers::COMMAND), Event::PointerButton { pos: pb, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::COMMAND }]);
    h.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    assert_eq!(h.app.selection.len(), 2, "{:?}", h.app.selection);
}

#[test]
fn furigana_links_to_its_characters_and_has_no_reading_order() {
    let mut h = H::new("ruby");
    let base = line_id(&h, "どうして");
    let pid = h.page().page_id.clone();
    let parent = h.page().get(&base).unwrap().parent.clone();
    let mut ruby = Annotation::new("a-ruby".into(), Level::Line, &pid, Geometry::Box { x: 700.0, y: 160.0, w: 10.0, h: 40.0, rotation_deg: 0.0 }, "t", "t");
    ruby.parent = parent;
    ruby.reading_order = Some(9);
    ruby.transcription = Some(Transcription { text: "どう".into(), writing_mode: WritingMode::VerticalRl, direction: Direction::Ttb, ..Default::default() });
    h.app.cur_mut().unwrap().annotations.push(ruby);
    h.app.rebaseline();
    assert!(crate::assist::link_furigana(h.app.cur_mut().unwrap(), "a-ruby", &base));
    let r = h.page().get("a-ruby").unwrap().clone();
    assert!(crate::assist::is_furigana(&r) && r.reading_order.is_none() && r.attributes.contains("furigana"));
    let cfg = h.app.cfg();
    assert!(!crate::assist::suggest_order(h.page(), &cfg, Direction::Rtl).iter().any(|x| x.0 == "a-ruby"), "furigana is not numbered");
    assert!(!crate::assist::needs(&r, h.page(), &cfg).iter().any(|n| n.field == "reading_order"));
    let issues = crate::validate::validate_page(&cfg, h.page(), None);
    assert!(!issues.iter().any(|i| i.rule == "reading_order_partial"), "{issues:?}");
}

#[test]
fn alt_resizing_a_character_shares_the_rest_and_pins_it() {
    let mut h = H::new("smart");
    let id = line_id(&h, "いらっしゃいませ");
    let lid = id.clone();
    h.app.op(|p, cfg, user, now| crate::assist::regenerate_chars(p, &lid, cfg, user, now));
    let height = |c: &Annotation| { let (lo, hi) = c.geometry.bounds(); hi[1] - lo[1] };
    let kids = chars_sorted(&h, &id);
    let (lo, hi) = h.page().get(&id).unwrap().geometry.bounds();
    let h0 = height(&kids[0]);
    // select the first character and Alt-drag its bottom edge 20 px down
    h.app.selection = vec![kids[0].id.clone()];
    h.key(Key::V, Modifiers::NONE);
    let (clo, chi) = kids[0].geometry.bounds();
    let edge = [(clo[0] + chi[0]) / 2.0, chi[1]];
    let (pa, pb) = (h.s(edge), h.s([edge[0], edge[1] + 20.0]));
    h.frame(vec![Event::PointerMoved(pa)]);
    h.frame(vec![Event::PointerButton { pos: pa, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::ALT }]);
    for k in 1..=6 {
        h.frame(vec![Event::ModifiersChanged(Modifiers::ALT), Event::PointerMoved(pa + (pb - pa) * (k as f32 / 6.0))]);
    }
    h.frame(vec![Event::PointerButton { pos: pb, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::ALT }]);
    h.t += 0.6;
    h.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    let kids2 = chars_sorted(&h, &id);
    assert!(height(&kids2[0]) > h0 + 15.0, "first character grew: {} vs {h0}", height(&kids2[0]));
    assert!(height(&kids2[1]) < height(&kids[1]) - 1.0, "the others shrank to make room");
    let last = kids2.last().unwrap().geometry.bounds().1[1];
    assert!((last - hi[1]).abs() < 1.0 && kids2[0].geometry.bounds().0[1] >= lo[1] - 1.0, "still fills the line exactly");
    assert!(kids2[0].provenance.heuristic.as_ref().unwrap().pinned, "the resized box is pinned");
    // resizing another box leaves the pinned one alone
    let pinned_geom = kids2[0].geometry.clone();
    let c5 = kids2[5].clone();
    {
        let (l5, h5) = c5.geometry.bounds();
        assert!(crate::assist::smart_resize_char(h.app.cur_mut().unwrap(), &c5.id, [(l5[0] + h5[0]) / 2.0, h5[1] + 10.0]));
    }
    assert_eq!(h.page().get(&kids2[0].id).unwrap().geometry, pinned_geom);
    let n = crate::assist::unpin_chars(h.app.cur_mut().unwrap(), &id);
    assert_eq!(n, 2);
}

#[test]
fn text_types_are_few_and_broad_with_tags_for_precision() {
    let cfg = ProjectConfig::default();
    let ids: Vec<&str> = cfg.text_classes.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, vec!["story", "diegetic", "sfx", "paratext", "other"]);
    let tags = |c: &str| CLASS_TAGS.iter().find(|t| t.0 == c).map(|t| t.1.to_vec()).unwrap_or_default();
    assert!(tags("paratext").contains(&"page_number") && tags("diegetic").contains(&"sign") && tags("story").contains(&"dialogue"));
    assert!(!class_hint("diegetic").is_empty() && attribute_hint("monospace").contains("equal"));
    // in-world text, sound effects and publishing text are read outside the order
    assert_eq!(cfg.reading.unordered_classes, vec!["diegetic", "sfx", "paratext"]);
    // the sample keeps the old fine types as tags
    let h = H::new("types");
    assert!(h.page().annotations.iter().any(|a| a.classes.contains("story") && a.tags.contains("dialogue")));
    assert!(h.page().annotations.iter().any(|a| a.classes.contains("diegetic") && a.tags.contains("sign")));
}

#[test]
fn review_centres_the_item() {
    let mut h = H::new("centre");
    let id = review_on(&mut h, "いらっしゃいませ");
    h.frame(vec![]);
    let r = screen_rect(&h, &id);
    let c = h.app.canvas_rect;
    eprintln!("CENTRE item {:?} canvas {:?}", r.center(), c.center());
    assert!((r.center().x - c.center().x).abs() < 6.0, "centred horizontally: {:?} vs {:?}", r.center(), c.center());
}

#[test]
fn line_boxes_resize_from_the_keyboard_in_review() {
    let mut h = H::new("review-lines");
    let id = review_pass(&mut h, "いらっしゃいませ", Pass::LineBoxes);
    let before = h.page().get(&id).unwrap().geometry.bounds();
    h.key(Key::ArrowRight, Modifiers::SHIFT);
    let after = h.page().get(&id).unwrap().geometry.bounds();
    assert!(after.1[0] > before.1[0] && (after.0[0] - before.0[0]).abs() < 1e-9, "Shift+→ grows the right side: {before:?} → {after:?}");
    h.key(Key::ArrowRight, Modifiers::COMMAND);
    let back = h.page().get(&id).unwrap().geometry.bounds();
    assert!((back.1[0] - before.1[0]).abs() < 1e-6, "Ctrl+→ shrinks it again");
    let pos = h.app.review.as_ref().unwrap().session.pos;
    h.key(Key::Enter, Modifiers::NONE);
    assert_eq!(h.page().get(&id).unwrap().checks["geometry"].state, CheckState::Confirmed);
    assert_eq!(h.app.review.as_ref().unwrap().session.pos, pos + 1);
}

#[test]
fn a_reviewed_page_is_committed_and_the_others_stay_uncommitted() {
    let mut h = H::new("review-git");
    if !crate::git::available() {
        return;
    }
    let root = h.app.store.as_ref().unwrap().root.clone();
    crate::git::init(&root, "tester").unwrap();
    let other = h.app.pages()[1].page_id.clone();
    h.app.op_on(1, |p, _, _, _| p.completeness.inspected = true);
    h.key(Key::S, Modifiers::COMMAND);
    h.key(Key::F6, Modifiers::NONE);
    h.app.review.as_mut().unwrap().scope = super::review_mode::Scope::ThisPage;
    h.key(Key::Enter, Modifiers::NONE);
    let pid = h.page().page_id.clone();
    for _ in 0..40 {
        if h.app.review.as_ref().unwrap().session.finished() {
            break;
        }
        h.key(Key::PageDown, Modifiers::NONE);
    }
    let r = h.app.review.as_ref().unwrap();
    assert!(r.session.finished() && r.session.completed_pages.contains(&pid), "{:?}", r.session.items.len());
    let left = crate::git::pending(&root);
    assert!(!left.iter().any(|f| f.contains(&format!("{pid}.json"))), "the reviewed page is committed: {left:?}");
    assert!(left.iter().any(|f| f.contains(&other)), "the unfinished page is not: {left:?}");
}

#[test]
fn hide_find_bulk_edit_and_group() {
    let mut h = H::new("find");
    let id = line_id(&h, "いらっしゃいませ");
    h.app.selection = vec![id.clone()];
    h.key(Key::H, Modifiers::NONE);
    assert!(h.app.hidden.contains(&id) && h.app.selection.is_empty());
    let (lo, hi) = h.page().get(&id).unwrap().geometry.bounds();
    h.click([(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0]);
    assert!(!h.app.selection.contains(&id), "hidden labels cannot be clicked");
    h.key(Key::H, Modifiers::SHIFT);
    assert!(h.app.hidden.is_empty(), "Shift+H shows them again");
    // several conditions at once, over all pages
    h.app.find.conds = vec![
        super::find::Cond { crit: super::find::Crit::Level(Level::Line), not: false },
        super::find::Cond { crit: super::find::Crit::Text("らっしゃ".into()), not: false },
    ];
    h.app.find.scope = super::find::FindScope::AllPages;
    h.app.run_find();
    assert_eq!(h.app.find.results.len(), 1);
    h.app.find.conds[1].not = true;
    h.app.run_find();
    assert!(h.app.find.results.len() > 1 && !h.app.find.results.iter().any(|r| r.1 == id));
    // Ctrl+G groups exactly the selected lines
    let lines = vec![line_id(&h, "どうして"), line_id(&h, "いらっしゃいませ")];
    h.app.selection = lines.clone();
    h.key(Key::G, Modifiers::COMMAND);
    let g = h.app.selection[0].clone();
    assert_eq!(h.page().get(&g).unwrap().level, Level::Region);
    for l in &lines {
        assert_eq!(h.page().get(l).unwrap().parent.as_deref(), Some(g.as_str()), "exactly the selected lines are grouped");
    }
    assert_eq!(h.page().annotations.iter().filter(|a| a.parent.as_deref() == Some(g.as_str())).count(), 2);
}

#[test]
fn ctrl_dragging_a_corner_distorts_the_box() {
    let mut h = H::new("transform");
    let id = line_id(&h, "いらっしゃいませ");
    h.app.selection = vec![id.clone()];
    h.frame(vec![]);
    let q = crate::assist::to_quad(&h.page().get(&id).unwrap().geometry);
    let Geometry::Quad { points } = q else { panic!() };
    let (a, b) = (points[1], [points[1][0] + 12.0, points[1][1] - 8.0]);
    let (pa, pb) = (h.s(a), h.s(b));
    let m = Modifiers::COMMAND;
    h.frame(vec![Event::ModifiersChanged(m), Event::PointerMoved(pa)]);
    h.frame(vec![Event::ModifiersChanged(m), Event::PointerButton { pos: pa, button: PointerButton::Primary, pressed: true, modifiers: m }]);
    for k in 1..=6 {
        h.frame(vec![Event::ModifiersChanged(m), Event::PointerMoved(pa + (pb - pa) * (k as f32 / 6.0))]);
    }
    h.frame(vec![Event::ModifiersChanged(m), Event::PointerButton { pos: pb, button: PointerButton::Primary, pressed: false, modifiers: m }]);
    h.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    let Geometry::Quad { points: after } = h.page().get(&id).unwrap().geometry.clone() else { panic!("became a quadrilateral") };
    assert!(near(after[1], b), "{:?} vs {b:?}", after[1]);
    assert!(near(after[0], points[0]) && near(after[2], points[2]) && near(after[3], points[3]), "only that corner moved");
    // skew moves the whole top edge
    let skew = super::canvas::transform_quad(points, 1, [5.0, 0.0], 1);
    assert_eq!((skew[0][0] - points[0][0], skew[1][0] - points[1][0]), (5.0, 5.0));
}

/// The added models through the real window: text blocks, then lines and characters, then the
/// characters of one line (skipped when the models or ONNX Runtime are not on this computer).
#[test]
fn ai_text_blocks_then_lines_and_characters_through_the_window() {
    let o = crate::zoo::Options::default();
    if crate::runtime::locate(crate::runtime::Component::OnnxRuntime, None).is_none() || crate::zoo::locate(crate::zoo::ZooId::AnimeText, &o).is_err() || crate::zoo::locate(crate::zoo::ZooId::Charspot, &o).is_err() {
        eprintln!("models or ONNX Runtime not here; skipping");
        return;
    }
    let mut h = H::new("zoo");
    h.app.page = 0;
    h.app.op(|p, _, _, _| p.annotations.clear());
    let wait = |h: &mut H| {
        for _ in 0..1200 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            h.frame(vec![]);
            if h.app.worker.pending() == 0 {
                break;
            }
        }
        for _ in 0..3 {
            h.frame(vec![]);
        }
    };
    let ctx = h.ctx.clone();
    h.app.ai_zoo_pages(&[0], ai::JobKind::Blocks, &ctx);
    wait(&mut h);
    let regions = h.app.cur().unwrap().annotations.iter().filter(|a| a.level == Level::Region).count();
    assert!(regions >= 3, "text blocks proposed: {regions} ({:?})", h.app.message);
    h.app.ai_read_blocks(0, None, &ctx);
    wait(&mut h);
    let page = h.app.cur().unwrap().clone();
    let line = page.annotations.iter().find(|a| a.level == Level::Line && a.text() == "いらっしゃいませ").expect("the line was read");
    assert_eq!(crate::assist::chars_of(&page, &line.id).len(), 8);
    assert!(line.parent.as_ref().is_some_and(|p| page.get(p).is_some_and(|r| r.level == Level::Region)), "the line sits in its block");
    // characters of a line drawn by hand, with its text typed in
    let id = line.id.clone();
    h.app.op(|p, _, _, _| p.annotations.retain(|a| !(a.level == Level::Char && a.parent.as_deref() == Some(id.as_str()))));
    h.app.selection = vec![id.clone()];
    h.app.ai_find_chars(&ctx);
    wait(&mut h);
    let page = h.app.cur().unwrap().clone();
    let chars = crate::assist::chars_of(&page, &id);
    assert_eq!(chars.len(), 8, "{:?}", h.app.message);
    assert!(chars.iter().all(|c| c.provenance.origin == Origin::Ai && c.review.state == ReviewState::AiProposed));
    assert!(h.app.models_ui.loaded.contains_key(&crate::zoo::ZooId::Charspot), "the window knows what ran");
    // one undo step per run
    h.app.undo(false);
    assert!(crate::assist::chars_of(h.app.cur().unwrap(), &id).is_empty());
}

#[test]
fn masks_are_painted_undone_and_taken_from_the_picture() {
    let mut h = H::new("masks");
    let id = line_id(&h, "いらっしゃいませ");
    h.app.selection = vec![id.clone()];
    let tab = h.app.tab;
    h.key(Key::W, Modifiers::NONE);
    assert_eq!(h.app.tool, Tool::Mask, "W is the Mask tool");
    assert_eq!(h.app.tab, Tab::Mask, "it brings the Mask tab");
    assert_eq!(h.app.mask_target(), Some(id.clone()));
    assert!(h.app.mask_painting());
    let (lo, hi) = h.page().get(&id).unwrap().geometry.bounds();
    let c = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
    h.drag(c, [c[0], c[1] + 30.0]);
    let a = h.page().get(&id).unwrap().clone();
    assert_eq!(a.masks.len(), 1, "one stroke makes the mask");
    assert_eq!(a.masks[0].role, "ink");
    assert_eq!(h.app.selection, vec![id.clone()], "painting does not change the selection");
    assert_eq!(a.geometry.bounds(), (lo, hi), "nor move the label");
    let root = h.app.store.as_ref().unwrap().root.clone();
    assert!(root.join(&a.masks[0].path).exists(), "{}", a.masks[0].path);
    // right-drag erases
    let (pa, pb) = (h.s(c), h.s([c[0], c[1] + 30.0]));
    h.frame(vec![Event::PointerMoved(pa)]);
    h.frame(vec![Event::PointerButton { pos: pa, button: PointerButton::Secondary, pressed: true, modifiers: Modifiers::NONE }]);
    for k in 1..=6 {
        h.frame(vec![Event::PointerMoved(pa + (pb - pa) * (k as f32 / 6.0))]);
    }
    h.frame(vec![Event::PointerButton { pos: pb, button: PointerButton::Secondary, pressed: false, modifiers: Modifiers::NONE }]);
    h.frame(vec![]);
    assert!(h.page().get(&id).unwrap().masks.is_empty(), "erased everything: the mask is gone");
    h.key(Key::Z, Modifiers::COMMAND);
    assert_eq!(h.page().get(&id).unwrap().masks, a.masks, "one undo brings the stroke back");
    // from the picture, then checked
    h.app.mask_from_picture();
    let m = h.page().get(&id).unwrap().masks[0].clone();
    assert_ne!(m.sha256, a.masks[0].sha256);
    h.app.mask_verdict(CheckState::Confirmed);
    assert_eq!(h.page().get(&id).unwrap().checks["masks"].state, CheckState::Confirmed);
    h.key(Key::Escape, Modifiers::NONE);
    assert_eq!(h.app.tool, Tool::Select, "Esc leaves the Mask tool");
    assert_eq!(h.app.tab, tab, "and goes back to the tab used before");
    // the Masks pass visits this page's lines last
    let cfg = h.app.cfg();
    let wf = crate::assist::Workflow::default();
    let steps = crate::assist::page_steps(h.page(), &cfg, &wf.order(), None, false, false);
    assert_eq!(steps.last().map(|s| s.pass), Some(Pass::Masks));
    assert!(steps.iter().any(|s| s.pass == Pass::Masks && s.annotation_id.as_deref() == Some(id.as_str())));
    let mut old = crate::assist::Workflow { passes: Pass::ALL[..13].to_vec(), known: 13, ..Default::default() };
    old.upgrade();
    assert!(old.passes.contains(&Pass::Masks), "a saved workflow gets the new pass once");
}

#[test]
fn mask_tool_fills_lassoes_walks_and_picks_labels() {
    let mut h = H::new("masktool");
    let id = line_id(&h, "いらっしゃいませ");
    let (lo, hi) = h.page().get(&id).unwrap().geometry.bounds();
    let c = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
    // with nothing selected, a click picks the label to mask
    h.key(Key::W, Modifiers::NONE);
    h.app.selection.clear();
    h.frame(vec![]);
    h.click(c);
    assert!(h.app.selection.first().is_some(), "a click picked a label");
    h.app.selection = vec![id.clone()];
    h.frame(vec![]);
    assert_eq!(h.app.masks.role, "ink", "text labels get the text-pixel kind");
    // box tool: drag a rectangle over the label
    h.key(Key::M, Modifiers::NONE);
    assert_eq!(h.app.masks.sub, mask_edit::MaskTool::Rect);
    h.drag([lo[0] + 2.0, lo[1] + 2.0], [hi[0] - 2.0, lo[1] + 40.0]);
    let a = h.page().get(&id).unwrap().clone();
    assert_eq!(a.masks.len(), 1, "the box filled a mask");
    let boxed = a.masks[0].size;
    assert!(boxed[0] as f64 >= (hi[0] - lo[0]) - 8.0 && boxed[1] >= 30, "{boxed:?}");
    assert_eq!(h.app.selection, vec![id.clone()], "filling does not change the selection");
    // lasso: right-drag around the top part removes it again
    h.key(Key::L, Modifiers::NONE);
    let pts = [[lo[0] - 3.0, lo[1] - 3.0], [hi[0] + 3.0, lo[1] - 3.0], [hi[0] + 3.0, lo[1] + 45.0], [lo[0] - 3.0, lo[1] + 45.0], [lo[0] - 3.0, lo[1]]];
    let rb = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
    h.frame(vec![Event::PointerMoved(h.s(pts[0]))]);
    h.frame(vec![rb(h.s(pts[0]), true)]);
    for w in pts.windows(2) {
        for k in 1..=4 {
            let p = [w[0][0] + (w[1][0] - w[0][0]) * k as f64 / 4.0, w[0][1] + (w[1][1] - w[0][1]) * k as f64 / 4.0];
            h.frame(vec![Event::PointerMoved(h.s(p))]);
        }
    }
    assert!(h.app.masks.path.len() > 4, "the lasso follows the pointer");
    h.frame(vec![rb(h.s(pts[4]), false)]);
    h.frame(vec![]);
    assert!(h.app.masks.path.is_empty(), "the lasso was used up");
    let after = h.page().get(&id).unwrap().masks.clone();
    assert!(after.is_empty() || after[0].sha256 != a.masks[0].sha256, "the lasso changed the mask");
    // fill: a click on a letter fills its stroke
    h.key(Key::G, Modifiers::NONE);
    assert_eq!(h.app.masks.sub, mask_edit::MaskTool::Fill);
    h.app.op(|p, _, _, _| {
        if let Some(a) = p.annotations.iter_mut().find(|a| a.level == Level::Line && a.text() == "いらっしゃいませ") {
            a.masks.clear();
        }
    });
    let img = h.app.page_image(&h.page().page_id.clone()).unwrap();
    let ink = (lo[1] as u32..hi[1] as u32).flat_map(|y| (lo[0] as u32..hi[0] as u32).map(move |x| (x, y))).find(|&(x, y)| img.get_pixel(x, y)[0] < 80).expect("a dark letter pixel");
    h.click([ink.0 as f64 + 0.5, ink.1 as f64 + 0.5]);
    let filled = h.page().get(&id).unwrap().masks.clone();
    assert_eq!(filled.len(), 1, "{:?}", h.app.message);
    assert!(filled[0].size[0] < (hi[0] - lo[0]) as u32, "only one stroke, not the whole box: {:?}", filled[0].size);
    // Enter: right, then the next label; N walks on
    h.key(Key::Enter, Modifiers::NONE);
    assert_eq!(h.page().get(&id).unwrap().checks["masks"].state, CheckState::Confirmed);
    assert_ne!(h.app.selection.first(), Some(&id), "went on to the next label");
    let next = h.app.selection[0].clone();
    h.key(Key::N, Modifiers::NONE);
    assert_ne!(h.app.selection[0], next);
    h.key(Key::N, Modifiers::SHIFT);
    assert_eq!(h.app.selection[0], next, "Shift+N goes back");
    // only text takes masks: a balloon is not a mask target, and nothing outside the line is kept
    let balloon = h.page().annotations.iter().find(|a| a.level == Level::Container).unwrap().id.clone();
    h.app.selection = vec![balloon];
    h.frame(vec![]);
    assert!(h.app.mask_target().is_none(), "balloons get no masks");
    assert!(h.app.mask_list().iter().all(|(_, l, _)| matches!(l, Level::Line | Level::Word | Level::Region)));
    // dragging away from the label moves the view
    h.app.selection = vec![id.clone()];
    h.app.center_selection = true;
    h.frame(vec![]);
    h.frame(vec![]);
    let off = h.app.view.offset;
    h.drag([lo[0] - 60.0, lo[1] + 10.0], [lo[0] - 120.0, lo[1] + 60.0]);
    assert_ne!(h.app.view.offset, off, "the view moved");
}

/// A made-up Hayai answer: a filled rectangle mask of class `label` over `b` (page pixels).
fn instance(label: &str, b: [u32; 4], fill: impl Fn(u32, u32) -> bool) -> crate::zoo::Instance {
    let mask = image::GrayImage::from_fn(b[2] - b[0], b[3] - b[1], |x, y| image::Luma([if fill(b[0] + x, b[1] + y) { 255 } else { 0 }]));
    crate::zoo::Instance { label: label.into(), score: 0.9, bbox: [b[0] as f64, b[1] as f64, b[2] as f64, b[3] as f64], origin: [b[0], b[1]], mask }
}

#[test]
fn hayai_proposes_only_the_chosen_classes() {
    use super::model_masks::{Found, apply_found};
    let h = H::new("hayai");
    let cfg = h.app.cfg();
    let mut page = h.page().clone();
    let line = page.annotations.iter().find(|a| a.level == Level::Line && a.text() == "いらっしゃいませ").unwrap().clone();
    let (lo, hi) = line.geometry.bounds();
    let text = instance("text", [lo[0] as u32 - 20, lo[1] as u32, hi[0] as u32 + 20, hi[1] as u32], |x, _| x % 2 == 0);
    let stray = instance("panel", [5, 5, 30, 30], |_, _| true);
    let model = crate::ocr::ModelRef { adapter: "zoo".into(), name: "hayai-test".into(), provider: "test".into(), repo: "test/hayai".into(), version: "1".into(), revision: "abc".into(), artifacts: Vec::new(), runtime: "test".into() };
    let found = Found { sha256: "x".into(), options: Default::default(), instances: Arc::new(vec![text, stray]), model, config: Default::default() };
    let regions = page.annotations.iter().filter(|a| a.level == Level::Region).count();
    // used for panels only: the panel nobody drew is added, the text block is not, no masks
    let out = apply_found(&mut page, &cfg, "you", "now", &found, &["panel".to_string()]);
    assert_eq!(out.added, 1, "the stray panel only");
    let p = page.annotations.iter().find(|a| a.level == Level::Panel && a.geometry.bounds().0[0] < 10.0).expect("the new panel");
    assert!(p.provenance.origin == Origin::Ai && p.masks.is_empty());
    assert_eq!(page.annotations.iter().filter(|a| a.level == Level::Region).count(), regions);
    // used for text regions too: the text block becomes a region
    let out = apply_found(&mut page, &cfg, "you", "now", &found, &["panel".to_string(), "text".to_string()]);
    assert_eq!(out.added, 1, "the text block as a region (the panel is there already)");
}

#[test]
fn text_masks_look_at_the_text_boxes_alone() {
    use super::model_masks::{Target, TextMasks, apply_masks, mask_job};
    let h = H::new("textmask");
    let root = h.app.store.as_ref().unwrap().root.clone();
    let mut page = h.page().clone();
    // the picture the mask model sees: the page inside the text boxes, white elsewhere
    let s = h.app.store.as_ref().unwrap();
    let img = crate::util::open_image(&s.image_path(s.entry(&page.page_id).unwrap())).unwrap().to_rgba8();
    let job = mask_job(&page, &Target::Page);
    assert!(!job.targets.is_empty() && job.targets.iter().all(|(id, _)| page.get(id).is_some_and(|a| crate::assist::takes_masks(&page, a))));
    let only = crate::zoo::text_only(&img, &job.boxes);
    let balloon = page.annotations.iter().find(|a| a.level == Level::Container).unwrap();
    let inside_text = |x: u32, y: u32| job.boxes.iter().any(|g| g.contains([x as f64 + 0.5, y as f64 + 0.5], 0.5));
    let (blo, _) = balloon.geometry.bounds();
    let (x, y) = (blo[0] as u32 + 2, (blo[1] as u32 + 2).min(img.height() - 1));
    if !inside_text(x, y) {
        assert_eq!(only.get_pixel(x, y).0, [255, 255, 255, 255], "outside the text boxes is white");
    }
    let line = page.annotations.iter().find(|a| a.level == Level::Line && a.text() == "いらっしゃいませ").unwrap().clone();
    let c = line.geometry.bounds();
    let (cx, cy) = (((c.0[0] + c.1[0]) / 2.0) as u32, ((c.0[1] + c.1[1]) / 2.0) as u32);
    assert_eq!(only.get_pixel(cx, cy), img.get_pixel(cx, cy), "inside them the page is kept");
    // a made-up answer reaching past the line: only what is inside the line is kept
    let (lo, hi) = (c.0, c.1);
    let (x0, y0) = (lo[0] as u32 - 10, lo[1] as u32);
    let (w, hh) = ((hi[0] - lo[0]) as u32 + 20, (hi[1] - lo[1]) as u32);
    let mk = image::GrayImage::from_fn(w, hh, |x, _| image::Luma([if x % 2 == 0 { 255 } else { 0 }]));
    let model = crate::ocr::ModelRef { adapter: "zoo".into(), name: "birefnet-test".into(), provider: "test".into(), repo: "test/birefnet".into(), version: "1".into(), revision: "abc".into(), artifacts: Vec::new(), runtime: "test".into() };
    let tm = TextMasks { sha256: "x".into(), model: model.clone(), config: Default::default(), masks: vec![(line.id.clone(), [x0, y0], mk.clone())] };
    let out = apply_masks(&mut page, "you", "now", &root, &tm);
    assert_eq!(out.masks, 1);
    let m = page.get(&line.id).unwrap().masks.iter().find(|m| m.role == "ink").unwrap().clone();
    assert!(m.offset[0] as f64 >= lo[0] - 1.0 && (m.offset[0] + m.size[0]) as f64 <= hi[0] + 1.0, "clipped to the line: {m:?}");
    assert_eq!(page.get(&line.id).unwrap().provenance.fields.get("masks"), Some(&FieldState::Proposed));
    assert!(page.annotations.iter().filter(|a| matches!(a.level, Level::Panel | Level::Container)).all(|a| a.masks.is_empty()));
    // a mask a person checked is kept, and the job leaves it out
    crate::assist::set_check(page.get_mut(&line.id).unwrap(), "masks", CheckState::Confirmed, "you", "now", "", false);
    let out = apply_masks(&mut page, "you", "now", &root, &TextMasks { sha256: "x".into(), model, config: Default::default(), masks: vec![(line.id.clone(), [x0, y0], mk)] });
    assert_eq!((out.masks, out.kept), (0, 1));
    assert!(mask_job(&page, &Target::Page).targets.iter().all(|(id, _)| *id != line.id));
}

/// BiRefNet itself on the sample page, when it is converted on this computer.
#[test]
fn birefnet_masks_the_sample_page() {
    use super::model_masks::{Target, apply_masks, mask_job, text_masks};
    let o = crate::zoo::Options::default();
    let ready = crate::zoo::locate(crate::zoo::ZooId::BiRefNet, &o).map(|l| l.files.onnx.is_some()).unwrap_or(false);
    if crate::runtime::locate(crate::runtime::Component::OnnxRuntime, None).is_none() || !ready {
        eprintln!("BiRefNet not converted here; skipping");
        return;
    }
    let h = H::new("birefnet-real");
    let s = h.app.store.as_ref().unwrap();
    let e = s.entry(&h.page().page_id).unwrap().clone();
    let img = crate::util::open_image(&s.image_path(&e)).unwrap().to_rgba8();
    let mut page = h.page().clone();
    let line = page.annotations.iter().find(|a| a.level == Level::Line && a.text() == "いらっしゃいませ").unwrap().id.clone();
    let tm = text_masks(&o, &img, &e.sha256, &mask_job(&page, &Target::Labels(vec![line.clone()]))).unwrap();
    let out = apply_masks(&mut page, "you", "now", &s.root, &tm);
    assert_eq!(out.masks, 1);
    let a = page.get(&line).unwrap();
    let ink = a.masks.iter().find(|m| m.role == "ink").expect("the line's letters");
    let (lo, hi) = a.geometry.bounds();
    let px = image::open(s.root.join(&ink.path)).unwrap().to_luma8().pixels().filter(|p| p[0] > 0).count() as f64;
    let share = px / ((hi[0] - lo[0]) * (hi[1] - lo[1]));
    assert!(share > 0.03 && share < 0.6, "letters, not the whole box: {share:.2}");
}

/// Pre-annotation with every local model in one go, then a second reading to audit (skipped
/// when the models or ONNX Runtime are not on this computer).
#[test]
fn pre_annotation_runs_the_local_models_in_order() {
    let o = crate::zoo::Options::default();
    let here = |z| crate::zoo::locate(z, &o).is_ok();
    if crate::runtime::locate(crate::runtime::Component::OnnxRuntime, None).is_none() || !here(crate::zoo::ZooId::HayaiSeg) || !here(crate::zoo::ZooId::Charspot) || crate::ocr::find_candidates().is_empty() {
        eprintln!("models or ONNX Runtime not here; skipping");
        return;
    }
    let mut h = H::new("pipeline");
    h.app.page = 0;
    h.app.op(|p, _, _, _| p.annotations.clear());
    let plan = h.app.pipeline_plan();
    assert_eq!((plan.hayai.clone(), plan.anime, plan.reader, plan.second), (vec![(crate::zoo::ZooId::HayaiSeg, vec!["panel", "bubble", "text", "onomatopoeia"])], false, Some(Reader::Charspot), Some(Reader::PpOcr)));
    let ctx = h.ctx.clone();
    h.app.pre_annotate(&[0], &ctx);
    assert!(h.app.pipeline.busy());
    for _ in 0..2400 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        h.frame(vec![]);
        if !h.app.pipeline.busy() {
            break;
        }
    }
    assert!(!h.app.pipeline.busy(), "finished: {:?}", h.app.message);
    let page = h.page().clone();
    let n = |l: Level| page.annotations.iter().filter(|a| a.level == l).count();
    assert!(n(Level::Panel) >= 3 && n(Level::Container) >= 2 && n(Level::Region) >= 3, "layout: {} {} {}", n(Level::Panel), n(Level::Container), n(Level::Region));
    let line = page.annotations.iter().find(|a| a.level == Level::Line && crate::assist::same_reading(a.text(), "いらっしゃいませ")).expect("charspot read the line");
    assert!(crate::assist::chars_of(&page, &line.id).len() == 8, "with its characters");
    assert!(page.annotations.iter().all(|a| a.masks.is_empty()), "no masks while pre-annotating: they come at the end");
    let second = crate::assist::second_reading(&page, line).expect("PP-OCR read it a second time");
    assert!(second.model.contains("PP-OCR"), "{second:?}");
    let lines = page.annotations.iter().filter(|a| a.level == Level::Line && !a.text().is_empty()).count();
    let read_twice = page.annotations.iter().filter(|a| a.level == Level::Line && crate::assist::second_reading(&page, a).is_some()).count();
    assert_eq!(read_twice, lines, "every line was read twice");
    let cfg = h.app.cfg();
    assert!(page.annotations.iter().filter(|a| a.level == Level::Line && crate::assist::in_sequence(&page, a, &cfg)).all(|a| a.reading_order.is_some()), "reading order suggested");
    // charspot read the regions' crops into lines: the first balloon's two columns
    for t in ["どうして", "ここに?"] {
        assert!(page.annotations.iter().any(|a| a.level == Level::Line && crate::assist::same_reading(a.text(), t)), "line {t} from its region");
    }
    let read = page.inference_runs.iter().find(|r| r.predictions.iter().any(|p| p.level == Some(Level::Char))).expect("charspot's run");
    assert_eq!(read.model.repo, "muscgab/manga-ocr-charspot-v2-base");
    assert!(read.config.contains_key("fitted_to_ink"), "its boxes were fitted to the ink");
    assert!(crate::assist::sureness(&page, line).weakest.is_some(), "how sure the model was of each character is known");
    // nothing is accepted for the person
    assert!(page.annotations.iter().all(|a| a.checks.get("transcription").is_none()));
}

/// A second-reading run as PP-OCR would make it: `texts` per line id.
fn second_run(texts: &[(String, &str)]) -> InferenceRun {
    let model = crate::ocr::ModelRef { adapter: "ppocr".into(), name: "PP-OCRv6 manga".into(), provider: "test".into(), repo: "Kellenok/PP-OCRv6_manga".into(), version: "0.3".into(), revision: "abc".into(), artifacts: Vec::new(), runtime: "test".into() };
    let mut config = std::collections::BTreeMap::new();
    config.insert("task".to_string(), serde_json::Value::from(ai::SECOND_READING));
    let predictions = texts.iter().enumerate().map(|(i, (id, t))| Prediction { index: i, annotation_id: Some(id.clone()), text: t.to_string(), recognition_score: Some(0.9), status: PredictionStatus::Alternative, ..Default::default() }).collect();
    InferenceRun { id: util::new_id("run"), at: util::now(), by: "you".into(), model, config, scope: RunScope::Page, image_sha256: "x".into(), predictions }
}

#[test]
fn second_readings_show_agreement_and_differences() {
    assert!(crate::assist::same_reading("ここに？", "ここに?"), "full-width punctuation is the same reading");
    assert!(crate::assist::same_reading("どうして\nここに", "どうして ここに"));
    assert!(!crate::assist::same_reading("ここに", "ここで"));
    let h = H::new("second");
    let mut page = h.page().clone();
    let a = line_id(&h, "いらっしゃいませ");
    let lines: Vec<String> = page.annotations.iter().filter(|x| x.level == Level::Line && !x.text().is_empty() && x.id != a).map(|x| x.id.clone()).collect();
    let b = lines[0].clone();
    let cfg = h.app.cfg();
    let res = ai::apply_run(&mut page, second_run(&[(a.clone(), "いらっしゃいませ"), (b.clone(), "ちがう")]), &cfg);
    assert_eq!(res.alternatives, 1, "only the different reading becomes an alternative");
    let sa = crate::assist::second_reading(&page, page.get(&a).unwrap()).unwrap();
    assert!(sa.agrees && sa.model == "PP-OCRv6 manga");
    let sb = crate::assist::second_reading(&page, page.get(&b).unwrap()).unwrap();
    assert!(!sb.agrees && sb.text == "ちがう");
    assert!(page.get(&b).unwrap().transcription.as_ref().unwrap().alternatives.iter().any(|x| x.text == "ちがう"));
    assert_ne!(page.get(&b).unwrap().text(), "ちがう", "the line's own text is kept");
    assert_eq!(page.inference_runs.last().unwrap().predictions[0].reason, "agrees");
    // Find knows both
    let none = std::collections::HashSet::new();
    assert!(find::meets(&find::Crit::SecondReading(true), page.get(&a).unwrap(), &page, &cfg, &none));
    assert!(find::meets(&find::Crit::SecondReading(false), page.get(&b).unwrap(), &page, &cfg, &none));
    // a correction that matches the other reading turns it into agreement
    page.get_mut(&b).unwrap().transcription.as_mut().unwrap().text = "ちがう".into();
    assert!(crate::assist::second_reading(&page, page.get(&b).unwrap()).unwrap().agrees);
}

#[test]
fn the_transcription_sheet_confirms_ticked_lines_together() {
    let mut h = H::new("sheet");
    let a = line_id(&h, "いらっしゃいませ");
    let b = h.page().annotations.iter().find(|x| x.level == Level::Line && !x.text().is_empty() && x.id != a).unwrap().id.clone();
    let cfg = h.app.cfg();
    let run = second_run(&[(a.clone(), "いらっしゃいませ"), (b.clone(), "ちがう")]);
    h.app.op(move |p, _, _, _| {
        ai::apply_run(p, run, &cfg);
    });
    h.key(Key::F7, Modifiers::NONE);
    assert!(h.app.sheet.open, "F7 opens the sheet");
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.app.sheet.ticked.contains(&a), "lines two models read the same way start ticked");
    assert!(!h.app.sheet.ticked.contains(&b), "lines they read differently do not");
    let rows = sheet::rows(h.page());
    assert!(rows.iter().any(|r| r.id == a && r.vertical), "vertical lines are shown as columns");
    let ticked: Vec<String> = h.app.sheet.ticked.iter().cloned().collect();
    assert_eq!(h.app.sheet_confirm(&ticked), ticked.len());
    let pa = h.page().get(&a).unwrap();
    let c = &pa.checks["transcription"];
    assert_eq!((c.state, c.batch, c.source.as_str()), (CheckState::Confirmed, true, "checked on the transcription sheet"));
    assert!(h.page().get(&b).unwrap().checks.get("transcription").is_none());
    // taking the other reading is a correction of that line only
    h.app.sheet_set_text(&b, "ちがう");
    assert_eq!(h.page().get(&b).unwrap().text(), "ちがう");
    h.key(Key::Z, Modifiers::COMMAND);
    assert_ne!(h.page().get(&b).unwrap().text(), "ちがう", "Ctrl+Z undoes it");
}

fn check_run(texts: &[(String, &str)], flags: serde_json::Value) -> InferenceRun {
    let model = crate::ocr::ModelRef { adapter: "modernbert_large_japanese_manga_char".into(), name: "modernbert-large-japanese-manga-char".into(), provider: "test".into(), repo: "muscgab/modernbert-large-japanese-manga-char".into(), version: "rev 0c16e4fb".into(), revision: "abc".into(), artifacts: Vec::new(), runtime: "test".into() };
    let mut config = std::collections::BTreeMap::new();
    config.insert("task".to_string(), serde_json::Value::from(ai::TEXT_CHECK));
    config.insert("flags".to_string(), flags);
    let predictions = texts.iter().enumerate().map(|(i, (id, t))| Prediction { index: i, annotation_id: Some(id.clone()), text: t.to_string(), status: PredictionStatus::Proposed, label: Some(ai::TEXT_CHECK.into()), ..Default::default() }).collect();
    InferenceRun { id: util::new_id("run"), at: util::now(), by: "you".into(), model, config, scope: RunScope::Page, image_sha256: "x".into(), predictions }
}

#[test]
fn the_text_check_marks_doubts_without_changing_anything() {
    let mut h = H::new("textcheck");
    let a = line_id(&h, "いらっしゃいませ");
    let b = h.page().annotations.iter().find(|x| x.level == Level::Line && !x.text().is_empty() && x.id != a).unwrap().id.clone();
    let tb = h.page().get(&b).unwrap().text().to_string();
    let first: String = tb.chars().next().unwrap().to_string();
    // the texts of the page: each region's lines together, in reading order
    let groups = h.app.text_check_groups(h.app.page, false);
    assert!(groups.iter().flatten().any(|x| x.0 == a) && groups.iter().flatten().any(|x| x.0 == b));
    assert_eq!(groups.iter().map(|g| g.len()).sum::<usize>(), h.page().annotations.iter().filter(|x| matches!(x.level, Level::Line | Level::Word) && !x.text().trim().is_empty()).count());
    let cfg = h.app.cfg();
    let before = h.page().clone();
    let flags = serde_json::json!({ b.clone(): [{"at": 0, "found": first, "suggest": "ソ", "p_found": 0.0001, "p_suggest": 0.99, "rtd": 1.0}] });
    let all: Vec<(String, String)> = groups.iter().flatten().map(|x| (x.0.clone(), x.1.clone())).collect();
    let texts: Vec<(String, &str)> = all.iter().map(|(i, t)| (i.clone(), t.as_str())).collect();
    let run = check_run(&texts, flags);
    // both readers agree on both lines
    let second = second_run(&[(a.clone(), "いらっしゃいませ"), (b.clone(), &tb)]);
    h.app.op(move |p, _, _, _| {
        ai::apply_run(p, second, &cfg);
        ai::apply_run(p, run, &cfg);
    });
    for x in &before.annotations {
        assert_eq!(h.page().get(&x.id).map(|y| y.text()), Some(x.text()), "the check changes no text");
    }
    let page = h.page().clone();
    let ca = crate::assist::text_check(&page, page.get(&a).unwrap()).unwrap();
    assert!(!ca.doubtful());
    let cb = crate::assist::text_check(&page, page.get(&b).unwrap()).unwrap();
    assert!(cb.doubtful() && cb.flags[0].suggest.as_deref() == Some("ソ"));
    let want = format!("ソ{}", tb.chars().skip(1).collect::<String>());
    assert_eq!(cb.suggested(&tb).as_deref(), Some(want.as_str()));
    assert!(h.app.text_check_groups(h.app.page, true).is_empty(), "nothing left to check");
    // Find
    let none = std::collections::HashSet::new();
    assert!(find::meets(&find::Crit::TextCheck(true), page.get(&b).unwrap(), &page, &h.app.cfg(), &none));
    assert!(find::meets(&find::Crit::TextCheck(false), page.get(&a).unwrap(), &page, &h.app.cfg(), &none));
    // the sheet: agreement alone ticks a line, a doubt keeps it unticked
    h.key(Key::F7, Modifiers::NONE);
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.app.sheet.ticked.contains(&a));
    assert!(!h.app.sheet.ticked.contains(&b), "a line the text check doubts is not ticked even when the readers agree");
    // taking the suggestion is a person's correction; the old check no longer applies
    h.app.sheet_set_text(&b, &want);
    assert!(crate::assist::text_check(h.page(), h.page().get(&b).unwrap()).is_none(), "an edit makes the check out of date");
    assert_eq!(h.app.text_check_groups(h.app.page, true).iter().flatten().filter(|x| x.0 == b).count(), 1, "the changed text is checked again next time");
    // optional: not part of pre-annotation unless switched on
    assert!(!pipeline::Steps::default().check);
}

#[test]
fn the_least_sure_lines_come_first() {
    let mut h = H::new("sure");
    let a = line_id(&h, "いらっしゃいませ");
    let b = h.page().annotations.iter().find(|x| x.level == Level::Line && !x.text().is_empty() && x.id != a).unwrap().id.clone();
    // charspot's characters for both lines, all sure but one of the first line
    let (pid, page_text_a, page_text_b) = (h.page().page_id.clone(), h.page().get(&a).unwrap().text().to_string(), h.page().get(&b).unwrap().text().to_string());
    let cfg = h.app.cfg();
    let (a0, b0) = (a.clone(), b.clone());
    h.app.op(move |p, _, _, _| {
        let (a, b) = (a0, b0);
        p.annotations.retain(|c| !(c.level == Level::Char && (c.parent.as_deref() == Some(a.as_str()) || c.parent.as_deref() == Some(b.as_str()))));
        for (line, text, weak) in [(a.clone(), page_text_a.clone(), Some(3)), (b.clone(), page_text_b.clone(), None)] {
            let (lo, hi) = p.get(&line).unwrap().geometry.bounds();
            let gs: Vec<String> = { use unicode_segmentation::UnicodeSegmentation; text.graphemes(true).filter(|g| !g.trim().is_empty()).map(|g| g.to_string()).collect() };
            let step = (hi[1] - lo[1]) / gs.len() as f64;
            for (i, g) in gs.iter().enumerate() {
                let mut c = Annotation::new(format!("{line}-c{i}"), Level::Char, &pid, Geometry::Box { x: lo[0], y: lo[1] + step * i as f64, w: hi[0] - lo[0], h: step, rotation_deg: 0.0 }, "ai", "now");
                c.parent = Some(line.clone());
                c.reading_order = Some(i as u32 + 1);
                c.transcription = Some(Transcription { text: g.clone(), ..Default::default() });
                c.provenance.origin = Origin::Ai;
                c.provenance.ai = Some(AiOrigin { run_id: "r".into(), prediction: i, model: "manga-ocr-charspot-base".into(), model_version: "1.0.0".into(), model_revision: "x".into(), detection_score: Some(if weak == Some(i) { 0.41 } else { 0.97 }), recognition_score: None });
                p.annotations.push(c);
            }
        }
        // both readers agree on both lines
        ai::apply_run(p, second_run(&[(a.clone(), &page_text_a), (b.clone(), &page_text_b)]), &cfg);
    });
    let a = line_id(&h, "いらっしゃいませ");
    let page = h.page().clone();
    let sa = crate::assist::sureness(&page, page.get(&a).unwrap());
    assert_eq!(sa.weakest, Some(0.41));
    assert_eq!(sa.weak, vec![(3, 0.41)], "the unsure character is known by its place in the text");
    let sb = crate::assist::sureness(&page, page.get(&b).unwrap());
    assert!(sb.weak.is_empty() && sb.weakest == Some(0.97));
    assert!(crate::assist::doubt(&page, page.get(&a).unwrap()).0 > crate::assist::doubt(&page, page.get(&b).unwrap()).0);
    // Review Mode: least sure first, or reading order
    let cfg = h.app.cfg();
    let first = crate::assist::pass_items(&page, &cfg, crate::assist::Pass::Transcription, None, false, true);
    let pos = |v: &Vec<String>, id: &str| v.iter().position(|x| x == id).unwrap();
    assert!(pos(&first, &a) < pos(&first, &b));
    assert!(pos(&first, &a) == 0 || crate::assist::doubt(&page, page.get(&first[0]).unwrap()).0 >= crate::assist::doubt(&page, page.get(&a).unwrap()).0);
    // Find
    let none = std::collections::HashSet::new();
    assert!(find::meets(&find::Crit::Unsure(crate::assist::WEAK_CHAR), page.get(&a).unwrap(), &page, &cfg, &none));
    assert!(!find::meets(&find::Crit::Unsure(crate::assist::WEAK_CHAR), page.get(&b).unwrap(), &page, &cfg, &none));
    // the sheet: agreement alone is not enough when the model was unsure
    h.key(Key::F7, Modifiers::NONE);
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.app.sheet.ticked.contains(&b));
    assert!(!h.app.sheet.ticked.contains(&a), "a line with an unsure character does not start ticked");
    // a character a person retyped no longer counts as the model's
    let c3 = format!("{a}-c3");
    h.app.op(move |p, _, _, _| {
        let t = p.get_mut(&a).unwrap().transcription.as_mut().unwrap();
        let mut gs: Vec<char> = t.text.chars().collect();
        gs[3] = 'や';
        t.text = gs.into_iter().collect();
        let _ = c3;
    });
    let a = h.page().annotations.iter().find(|x| x.level == Level::Line && x.text().starts_with("いらっ")).unwrap().clone();
    assert!(crate::assist::sureness(h.page(), &a).weak.is_empty());
}

#[test]
fn the_pipeline_uses_each_model_for_what_it_is_chosen_for() {
    let mut h = H::new("pipe-choice");
    let mut st = pipeline::Steps::default();
    let (m, l) = (crate::zoo::ZooId::HayaiSeg, crate::zoo::ZooId::HayaiSegL);
    assert_eq!(st.hayai_classes(m), vec!["panel", "bubble", "text", "onomatopoeia"]);
    // Hayai for panels only, AnimeText for the text regions, no sound effects
    st.set_model(pipeline::Find::Balloons, None);
    st.set_model(pipeline::Find::Sfx, None);
    st.set_model(pipeline::Find::Regions, Some(crate::zoo::ZooId::AnimeText));
    assert_eq!(st.hayai_classes(m), vec!["panel"]);
    // the large Hayai for balloons: two Hayai runs, each for its own classes
    st.set_model(pipeline::Find::Balloons, Some(l));
    assert_eq!(st.hayai_groups(), vec![(l, vec!["bubble"]), (m, vec!["panel"])]);
    st.set_model(pipeline::Find::Balloons, None);
    h.app.settings.pipeline = st.clone();
    let plan = h.app.pipeline_plan();
    let o = crate::zoo::Options::default();
    if crate::zoo::locate(crate::zoo::ZooId::HayaiSeg, &o).is_ok() {
        assert_eq!(plan.hayai, vec![(m, vec!["panel"])]);
    } else {
        assert!(plan.missing.iter().any(|(s, _)| s == "Panels"), "{:?}", plan.missing);
    }
    // choices survive a restart; old settings without them get Hayai for everything
    let back: pipeline::Steps = serde_json::from_str(&serde_json::to_string(&st).unwrap()).unwrap();
    assert_eq!(back, st);
    let old: pipeline::Steps = serde_json::from_str(r#"{"layout":true,"read":true,"second":true,"order":true}"#).unwrap();
    assert_eq!(old.hayai_classes(m).len(), 4);
    // the window opens from the AI menu's button
    h.app.pipeline.open = true;
    h.frame(vec![]);
    assert!(h.app.pipeline.open);
}

#[test]
fn a_pinned_ppocr_that_left_the_cache_is_replaced_not_refused() {
    let cands = crate::ocr::find_candidates();
    if cands.is_empty() {
        eprintln!("PP-OCR not here; skipping");
        return;
    }
    let mut gone = crate::ocr::model_ref(&cands[0]).unwrap();
    gone.revision = "dc5deb9513aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into();
    let (c, note) = crate::ocr::resolve_pin(&cands, Some(&gone));
    assert_eq!(c.version_str(), gone.version, "the same version under its new revision");
    let note = note.expect("the person is told");
    assert!(note.contains("dc5deb95") && note.contains(&c.revision[..8]), "{note}");
    let here = crate::ocr::model_ref(&cands[0]).unwrap();
    assert!(crate::ocr::resolve_pin(&cands, Some(&here)).1.is_none(), "a pin still in the cache stays");
    assert!(crate::ocr::load_adapter(Some(&gone)).is_ok(), "loading no longer fails");
}

#[test]
fn advanced_model_settings_are_used_and_recorded() {
    let mut o = crate::zoo::Options::default();
    o.tune.anime_iou = 0.33;
    o.tune.hayai_class.insert("panel".into(), 0.6);
    o.tune.charspot_line_gap = 0.9;
    let back: crate::zoo::Options = serde_json::from_str(&serde_json::to_string(&o).unwrap()).unwrap();
    assert_eq!(back, o);
    let mut t = o.tune.clone();
    t.reset(Some(crate::zoo::ZooId::HayaiSeg));
    assert!(t.hayai_class.is_empty() && (t.anime_iou - 0.33).abs() < 1e-9, "only that model goes back to its defaults");
    if let Ok(m) = crate::zoo::AnimeText::load(&o) {
        assert_eq!(m.config().get("nms_iou"), Some(&serde_json::json!(0.33)));
    }
    if let Ok(m) = crate::zoo::HayaiSeg::load(&o) {
        assert_eq!(m.config()["class_thresholds"]["panel"].as_f64().map(|x| (x * 100.0).round()), Some(60.0));
    }
    if let Ok(m) = crate::zoo::Charspot::load(&o) {
        assert!((m.line_gap - 0.9).abs() < 1e-9);
    }
}

#[test]
fn a_page_whose_labels_were_all_deleted_is_to_do_again() {
    let mut h = H::new("todo");
    // every page has a page-wide run recorded, but the first one lost all its labels
    h.app.op(|p, _, _, _| {
        p.annotations.retain(|a| a.level == Level::Page);
        p.inference_runs.push(InferenceRun { id: "r".into(), at: "now".into(), by: "you".into(), model: crate::ocr::ModelRef { adapter: "x".into(), name: "x".into(), provider: "x".into(), repo: "x".into(), version: "1".into(), revision: "x".into(), artifacts: Vec::new(), runtime: "x".into() }, config: Default::default(), scope: RunScope::Page, image_sha256: "x".into(), predictions: Vec::new() });
    });
    let todo: Vec<usize> = (0..h.app.pages().len()).filter(|&i| h.app.pages()[i].annotations.iter().all(|a| a.level == Level::Page)).collect();
    assert!(todo.contains(&h.app.page), "the emptied page is to do");
    h.app.settings.pipeline = pipeline::Steps { panels: None, balloons: None, regions: None, sfx: None, read: false, second: false, order: true, check: false, fit: false, model_lines: true, actions: Vec::new() };
    let ctx = h.ctx.clone();
    h.app.pre_annotate_todo(&ctx);
    let msg = h.app.message.as_ref().map(|m| m.0.clone()).unwrap_or_default();
    assert!(!msg.contains("has labels already"), "{msg}");
}

#[test]
fn review_shows_the_level_in_focus_fills_the_view_and_zooms_on_a_resized_side() {
    let mut h = H::new("review-focus");
    let id = review_pass(&mut h, "いらっしゃいませ", Pass::LineBoxes);
    // only lines (and this line's characters) are drawn
    let focus = h.app.review_focus().expect("a focus set");
    let page = h.page().clone();
    assert!(focus.contains(&id));
    assert!(page.annotations.iter().filter(|a| a.level == Level::Line).all(|a| focus.contains(&a.id)), "every line shows");
    assert!(page.annotations.iter().filter(|a| matches!(a.level, Level::Panel | Level::Container | Level::Region)).all(|a| !focus.contains(&a.id)), "no panel, balloon or region");
    // a tap on O shows the others, another hides them again
    h.key(Key::O, Modifiers::NONE);
    assert!(h.app.review_focus().is_none(), "O shows every label");
    h.key(Key::O, Modifiers::NONE);
    assert!(h.app.review_focus().is_some());
    // the box fills about 70% of the view
    let canvas = h.app.canvas_rect;
    let r = screen_rect(&h, &id);
    let share = (r.width() / (canvas.width() - 30.0)).max(r.height() / (canvas.height() - 70.0));
    assert!((share - 0.7).abs() < 0.05, "fills {share:.2} of the view");
    // resizing a side from the keyboard zooms in on that side
    let z = h.app.view.zoom;
    h.app.selection = vec![id.clone()];
    h.key(Key::ArrowRight, Modifiers::SHIFT);
    h.frame(vec![]);
    assert!(h.app.view.zoom > z * 1.8, "closer: {} vs {z}", h.app.view.zoom);
    let r = screen_rect(&h, &id);
    assert!((r.right() - canvas.center().x).abs() < 20.0, "the right side is in the middle: {} vs {}", r.right(), canvas.center().x);
}

#[test]
fn language_and_script_are_answered_separately() {
    let (cfg, page) = { let h = H::new("lang"); (h.app.cfg(), h.page().clone()) };
    let mut a = page.annotations.iter().find(|a| a.text() == "いらっしゃいませ").unwrap().clone();
    let t = a.transcription.as_mut().unwrap();
    t.language = Some("ja".into());
    t.script = None;
    a.checks.clear();
    let n = crate::assist::needs(&a, &page, &cfg);
    assert!(!n.iter().any(|x| x.field == "language" && x.kind == crate::assist::NeedKind::Missing), "the language is known");
    let s = n.iter().find(|x| x.field == "script").expect("the script is asked for on its own");
    assert!(matches!(&s.suggestion, Some((crate::assist::Suggest::Script(sc), _)) if sc == "Jpan"), "detected from the text: {:?}", s.suggestion);
    assert!(QUICK_FIELDS.iter().any(|f| f.0 == "script") && cfg.quick.required_fields.iter().any(|f| f == "script"));
}

#[test]
fn the_order_review_focuses_on_a_parent_and_its_children() {
    let mut h = H::new("order-focus");
    h.key(Key::F6, Modifiers::NONE);
    h.key(Key::Enter, Modifiers::NONE);
    let items = h.app.review.as_ref().unwrap().session.items.clone();
    let pos = items.iter().position(|i| i.pass == Pass::ReadingOrder && i.annotation_id.is_some()).expect("a parent to order");
    h.app.review_goto(pos);
    h.frame(vec![]);
    let parent = items[pos].annotation_id.clone().unwrap();
    let focus = h.app.review_focus().unwrap();
    let page = h.page().clone();
    let kids: std::collections::HashSet<String> = crate::assist::ordered_children(&page, &h.app.cfg(), Some(&parent)).iter().map(|a| a.id.clone()).collect();
    assert!(focus.contains(&parent) && kids.iter().all(|k| focus.contains(k)));
    assert_eq!(focus.len(), kids.len() + 1, "nothing else");
    // Enter accepts this parent's order only
    h.key(Key::Enter, Modifiers::NONE);
    let page = h.page().clone();
    assert_eq!(page.get(&parent).unwrap().checks["children_order"].state, CheckState::Confirmed);
    assert!(kids.iter().all(|k| page.get(k).unwrap().checks.get("reading_order").is_some_and(|c| c.state == CheckState::Confirmed)));
}

#[test]
fn reading_a_line_again_redoes_its_characters_and_refreshes_its_own_reading() {
    let mut h = H::new("reread");
    let id = line_id(&h, "いらっしゃいませ");
    let cfg = h.app.cfg();
    let (lo, hi) = h.page().get(&id).unwrap().geometry.bounds();
    // the line as charspot left it: its reading and character boxes, untouched
    let model = crate::ocr::ModelRef { adapter: "zoo".into(), name: "manga-ocr-charspot-base".into(), provider: "test".into(), repo: "muscgab/manga-ocr-charspot-base".into(), version: "1".into(), revision: "x".into(), artifacts: Vec::new(), runtime: "test".into() };
    let id2 = id.clone();
    let (pid, m2) = (h.page().page_id.clone(), model.clone());
    h.app.op(move |p, _, _, _| {
        p.annotations.retain(|c| c.parent.as_deref() != Some(id2.as_str()));
        let a = p.get_mut(&id2).unwrap();
        a.transcription.as_mut().unwrap().text = "いらっしやいませ".into();
        a.provenance.origin = Origin::Ai;
        a.provenance.ai = Some(AiOrigin { run_id: "r0".into(), prediction: 0, model: m2.name.clone(), model_version: "1".into(), model_revision: "x".into(), detection_score: None, recognition_score: Some(0.8) });
        a.provenance.fields.insert("transcription".into(), FieldState::Proposed);
        a.review.state = ReviewState::AiProposed;
        let mut c = Annotation::new("old-char".into(), Level::Char, &pid, Geometry::Box { x: lo[0], y: lo[1], w: hi[0] - lo[0], h: 20.0, rotation_deg: 0.0 }, "ai", "now");
        c.parent = Some(id2.clone());
        c.provenance.origin = Origin::Ai;
        c.provenance.fields.insert("geometry".into(), FieldState::Proposed);
        c.review.state = ReviewState::AiProposed;
        p.annotations.push(c);
    });
    // the same model reads it again (after a box fix): eight characters
    let step = (hi[1] - lo[1]) / 8.0;
    let predictions = "いらっしゃいませ".chars().enumerate().map(|(i, ch)| Prediction { index: i, quad: crate::ai::box_quad(&[lo[0], lo[1] + step * i as f64, hi[0], lo[1] + step * (i + 1) as f64]), text: ch.to_string(), detection_score: Some(0.95), level: Some(Level::Char), parent_id: Some(id.clone()), ..Default::default() }).collect();
    let run = InferenceRun { id: "r1".into(), at: "now".into(), by: "you".into(), model, config: Default::default(), scope: RunScope::Annotation { annotation_id: id.clone(), transform: "rectified".into(), quad: crate::ai::box_quad(&[lo[0], lo[1], hi[0], hi[1]]), target_size: [10, 80] }, image_sha256: "x".into(), predictions };
    h.app.op(move |p, _, _, _| {
        ai::apply_run(p, run, &cfg);
    });
    let page = h.page().clone();
    assert_eq!(page.get(&id).unwrap().text(), "いらっしゃいませ", "its own earlier reading is replaced");
    assert!(page.get(&id).unwrap().transcription.as_ref().unwrap().alternatives.iter().any(|a| a.text == "いらっしやいませ"), "and kept as an alternative");
    assert!(page.get("old-char").is_none(), "the old character box made way");
    assert_eq!(crate::assist::chars_of(&page, &id).len(), 8, "the new ones are there");
}

#[test]
fn paint_first_then_make_a_box_from_it() {
    let mut h = H::new("paint-first");
    h.app.selection.clear();
    h.app.set_tool(Tool::Mask);
    h.app.loose.on = true;
    h.frame(vec![]);
    assert!(h.app.loose_active());
    let (w, hh) = (h.page().image.width, h.page().image.height);
    let mut buf = crate::masks::Buffer { origin: [0, 0], img: image::GrayImage::new(w, hh) };
    buf.stroke([400.0, 600.0], [400.0, 700.0], 4.0, false);
    h.app.loose.buf = Some(buf);
    let before = h.page().annotations.len();
    h.app.draw_level = Level::Line;
    let ctx = h.ctx.clone();
    h.app.box_from_loose(&ctx);
    assert_eq!(h.page().annotations.len(), before + 1);
    let a = h.page().get(&h.app.selection[0]).unwrap().clone();
    assert_eq!(a.level, Level::Line);
    let (lo, hi) = a.geometry.bounds();
    assert!(lo[0] >= 394.0 && hi[0] <= 406.0 && lo[1] >= 594.0 && hi[1] <= 706.0, "fitted to the painting: {lo:?} {hi:?}");
    assert!(a.masks.iter().any(|m| m.role == "ink"), "with the painting as its mask");
    assert!(h.app.loose.buf.is_none());
}

#[test]
fn the_panel_tool_cuts_out_neighbours_and_clicked_boxes() {
    let mut h = H::new("panel-cut");
    let panels: Vec<Annotation> = h.page().annotations.iter().filter(|a| a.level == Level::Panel).cloned().collect();
    assert!(!panels.is_empty());
    h.app.selection.clear();
    let ctx = h.ctx.clone();
    // an area reaching into the first panel: the panel's part is taken out
    let (plo, phi) = panels[0].geometry.bounds();
    let (lo, hi) = ([plo[0] + 50.0, phi[1] - 60.0], [phi[0] - 50.0, phi[1] + 30.0]);
    h.app.panel_from_area(lo, hi, &ctx);
    let id = h.app.selection[0].clone();
    let new = h.page().get(&id).unwrap().clone();
    assert_eq!(new.level, Level::Panel);
    let (nlo, nhi) = new.geometry.bounds();
    assert!(nlo[1] >= phi[1] - 2.0 && nhi[1] <= hi[1] + 1.0, "only what lies below the panel: {nlo:?} {nhi:?} (panel ends at {})", phi[1]);
    // the selected panel loses a box clicked with the tool
    h.app.op(|p, _, _, _| p.annotations.retain(|a| a.level != Level::Panel));
    h.app.panel_from_area([100.0, 100.0], [500.0, 500.0], &ctx);
    let pid = h.app.selection[0].clone();
    let before = h.page().get(&pid).unwrap().geometry.area();
    let id2 = h.app.new_annotation(Geometry::Box { x: 400.0, y: 400.0, w: 200.0, h: 200.0, rotation_deg: 0.0 }).unwrap();
    h.app.selection = vec![pid.clone()];
    h.app.cut_from_panel(&pid, &id2, &ctx);
    let after = h.page().get(&pid).unwrap().geometry.area();
    assert!(after < before - 5000.0, "{after} vs {before}");
    h.key(Key::Z, Modifiers::COMMAND);
    assert!((h.page().get(&pid).unwrap().geometry.area() - before).abs() < 1.0, "Ctrl+Z puts it back");
}

#[test]
fn review_can_convert_and_rotate_a_line_box() {
    let mut h = H::new("review-rotate");
    let id = review_pass(&mut h, "いらっしゃいませ", Pass::LineBoxes);
    h.app.selection = vec![id.clone()];
    let rot = |h: &H| match h.page().get(&id).unwrap().geometry { Geometry::Box { rotation_deg, .. } => rotation_deg, _ => f64::NAN };
    let r0 = rot(&h);
    h.key(Key::Period, Modifiers::NONE);
    assert!((rot(&h) - r0 - 1.0).abs() < 1e-6, "period turns one degree");
    h.key(Key::Comma, Modifiers::SHIFT);
    assert!((rot(&h) - r0 - 0.9).abs() < 1e-6, "Shift+comma turns back a tenth");
    let ctx = h.ctx.clone();
    h.app.convert_selection(&ctx, "quad");
    assert!(matches!(h.page().get(&id).unwrap().geometry, Geometry::Quad { .. }));
}

#[test]
fn the_order_review_starts_with_the_top_level_only() {
    let mut h = H::new("order-top");
    h.key(Key::F6, Modifiers::NONE);
    h.key(Key::Enter, Modifiers::NONE);
    let items = h.app.review.as_ref().unwrap().session.items.clone();
    let pos = items.iter().position(|i| i.pass == Pass::ReadingOrder && i.annotation_id.is_none()).expect("the page step");
    h.app.review_goto(pos);
    h.frame(vec![]);
    let focus = h.app.review_focus().expect("not everything");
    let page = h.page().clone();
    assert!(focus.iter().all(|id| page.get(id).is_some_and(|a| a.parent.is_none())), "only top-level labels");
}

#[test]
fn split_follows_the_writing_direction() {
    let mut h = H::new("split-dir");
    let id = h.app.new_annotation(Geometry::Box { x: 100.0, y: 100.0, w: 300.0, h: 80.0, rotation_deg: 0.0 }).unwrap();
    h.app.op(|p, _, _, _| {
        if let Some(a) = p.get_mut(&id) {
            let t = a.transcription.get_or_insert_with(Default::default);
            t.text = "ONE\nTWO".into();
            t.writing_mode = WritingMode::HorizontalTb;
            t.direction = Direction::Ltr;
        }
    });
    h.app.selection = vec![id.clone()];
    let ctx = h.ctx.clone();
    h.app.split_selection(&ctx);
    let a = h.page().get(&h.app.selection[0]).unwrap().clone();
    let b = h.page().get(&h.app.selection[1]).unwrap().clone();
    let ((alo, ahi), (blo, _)) = (a.geometry.bounds(), b.geometry.bounds());
    // the cut moves to the thinnest ink within a third of a part of the middle
    assert!((ahi[0] - alo[0] - 300.0).abs() < 1.0 && (ahi[1] - alo[1] - 40.0).abs() < 14.0, "a row, full width: {alo:?} {ahi:?}");
    assert!(blo[1] > alo[1] + 30.0, "the second row below");
    assert_eq!((a.text(), b.text()), ("ONE", "TWO"));
}

#[test]
fn order_steps_follow_each_level_and_take_clicks_in_order() {
    let mut h = H::new("order-click");
    h.key(Key::F6, Modifiers::NONE);
    h.key(Key::Enter, Modifiers::NONE);
    let items = h.app.review.as_ref().unwrap().session.items.clone();
    // the first order step comes right after a level's boxes, not at the very end
    let first = items.iter().position(|i| i.pass == Pass::ReadingOrder).unwrap();
    assert!(items[first + 1..].iter().any(|i| i.pass != Pass::ReadingOrder && i.pass != Pass::Masks), "more passes follow the first order step");
    let pos = items.iter().position(|i| i.pass == Pass::ReadingOrder && i.annotation_id.is_some()).unwrap();
    h.app.review_goto(pos);
    h.frame(vec![]);
    assert_eq!(h.app.tool, Tool::Order, "the order steps take clicks in reading order");
    let parent = items[pos].annotation_id.clone().unwrap();
    let kids: Vec<String> = crate::assist::ordered_children(h.page(), &h.app.cfg(), Some(&parent)).iter().map(|a| a.id.clone()).collect();
    // click them last to first: the order follows the clicks
    for k in kids.iter().rev() {
        let (lo, hi) = h.page().get(k).unwrap().geometry.bounds();
        h.click([(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0]);
    }
    let page = h.page().clone();
    for (n, k) in kids.iter().rev().enumerate() {
        assert_eq!(page.get(k).unwrap().reading_order, Some(n as u32 + 1), "clicked {}th", n + 1);
    }
}

#[test]
fn e_edits_a_character_in_the_character_transcription_review() {
    let mut h = H::new("char-e");
    h.app.settings.workflow.passes.push(Pass::CharText);
    h.key(Key::F6, Modifiers::NONE);
    h.key(Key::Enter, Modifiers::NONE);
    let items = h.app.review.as_ref().unwrap().session.items.clone();
    let pos = items.iter().position(|i| i.pass == Pass::CharText).expect("a character step");
    h.app.review_goto(pos);
    h.frame(vec![]);
    h.key(Key::E, Modifiers::NONE);
    h.frame(vec![]);
    let id = items[pos].annotation_id.clone().unwrap();
    let focused = h.ctx.memory(|m| m.focused());
    assert!(focused.is_some(), "E puts the cursor in the character's text");
    h.frame(vec![Event::Text("X".into())]);
    h.frame(vec![]);
    assert!(h.page().get(&id).unwrap().text().contains('X'), "typing goes into the character");
}

#[test]
fn l_takes_the_lines_reading_for_a_character() {
    let mut h = H::new("char-l");
    h.app.settings.workflow.passes.push(Pass::CharText);
    h.key(Key::F6, Modifiers::NONE);
    h.key(Key::Enter, Modifiers::NONE);
    let items = h.app.review.as_ref().unwrap().session.items.clone();
    let pos = items.iter().position(|i| i.pass == Pass::CharText).unwrap();
    let id = items[pos].annotation_id.clone().unwrap();
    let want = crate::assist::char_text_from_line(h.page(), h.page().get(&id).unwrap()).unwrap();
    let id2 = id.clone();
    h.app.op(move |p, _, _, _| p.get_mut(&id2).unwrap().transcription.as_mut().unwrap().text = "X".into());
    h.app.review_goto(pos);
    h.frame(vec![]);
    h.key(Key::L, Modifiers::NONE);
    h.frame(vec![]);
    assert_eq!(h.page().get(&id).unwrap().text(), want);
}

#[test]
fn review_asks_only_what_the_project_chose_per_level() {
    let mut h = H::new("fields");
    let cfg0 = h.app.cfg();
    let id = line_id(&h, "いらっしゃいませ");
    let ask = |cfg: &ProjectConfig, page: &PageFile, f: &str| crate::assist::applicable(f, page.get(&id).unwrap(), page, cfg);
    assert!(ask(&cfg0, h.page(), "language") && ask(&cfg0, h.page(), "script"));
    // the script but not the language
    let mut cfg = cfg0.clone();
    cfg.quick.field_levels.insert("language".into(), Default::default());
    assert!(!ask(&cfg, h.page(), "language") && ask(&cfg, h.page(), "script"));
    // confidence for every character too
    cfg.quick.field_levels.insert("confidence".into(), [Level::Line, Level::Char].into_iter().collect());
    let steps = crate::assist::page_steps(h.page(), &cfg, &[Pass::Confidence], None, false, false);
    let chars = h.page().annotations.iter().filter(|a| a.level == Level::Char).count();
    let lines = h.page().annotations.iter().filter(|a| a.level == Level::Line).count();
    assert_eq!(steps.len(), chars + lines);
    // the setting is the project's
    h.app.store.as_mut().unwrap().manifest.config.quick = cfg.quick.clone();
    assert!(!ask(&h.app.cfg(), h.page(), "language"));
}

#[test]
fn nothing_to_order_means_no_order_step_and_labels_with_nothing_open_approve_together() {
    let mut h = H::new("no-order");
    // everything at the top level is read outside the order
    h.app.op(|p, _, _, _| {
        for a in p.annotations.iter_mut().filter(|a| a.parent.is_none()) {
            a.classes = ["paratext".to_string()].into_iter().collect();
        }
    });
    let cfg = h.app.cfg();
    let steps = crate::assist::page_steps(h.page(), &cfg, &[Pass::ReadingOrder], None, false, false);
    assert!(steps.iter().all(|i| i.annotation_id.is_some()), "no step for the page's top level: {steps:?}");
}

#[test]
fn the_order_tool_keeps_to_one_parent_until_its_labels_are_done() {
    let mut h = H::new("order-parent");
    let cfg = h.app.cfg();
    let page = h.page().clone();
    // a parent with at least two labels to order, and a label of another parent
    let parent = page.annotations.iter().find(|a| crate::assist::ordered_children(&page, &cfg, Some(&a.id)).len() >= 2).unwrap().id.clone();
    let kids: Vec<String> = crate::assist::ordered_children(&page, &cfg, Some(&parent)).iter().map(|a| a.id.clone()).collect();
    let other = page.annotations.iter().find(|a| a.parent.as_deref() != Some(parent.as_str()) && a.level != Level::Char && !crate::assist::is_unordered(a, &cfg) && a.id != parent).unwrap().id.clone();
    h.app.set_tool(Tool::Order);
    let centre = |h: &H, id: &str| {
        let (lo, hi) = h.page().get(id).unwrap().geometry.bounds();
        [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0]
    };
    let c0 = centre(&h, &kids[0]);
    h.click(c0);
    let focus = h.app.canvas_focus().expect("focused on the parent");
    assert!(focus.contains(&parent) && kids.iter().all(|k| focus.contains(k)) && !focus.contains(&other));
    // a label of another parent is refused until this one is done
    let before = h.page().get(&other).unwrap().reading_order;
    h.app.selection.clear();
    let ctx = h.ctx.clone();
    h.app.assign_order_for_test(&other, &ctx);
    assert_eq!(h.page().get(&other).unwrap().reading_order, before);
    for k in &kids[1..] {
        let c = centre(&h, k);
        h.click(c);
    }
    assert!(h.app.canvas_focus().is_none() || h.app.review.is_some(), "done: the page shows everything again");
}

#[test]
fn edits_outside_review_reopen_a_complete_page_and_problems_block_completion() {
    let mut h = H::new("reopen");
    h.app.op(|p, _, _, _| p.completeness.complete = true);
    let id = line_id(&h, "いらっしゃいませ");
    h.app.cur_mut().unwrap().get_mut(&id).unwrap().transcription.as_mut().unwrap().text = "いらっしゃい".into();
    h.app.commit();
    assert!(!h.page().completeness.complete, "the page has to be checked again");
    // the wheel with Shift moves the view, without zooming
    let (z, off) = (h.app.view.zoom, h.app.view.offset);
    let c = h.app.canvas_rect.center();
    h.frame(vec![Event::PointerMoved(c), Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, 40.0), modifiers: Modifiers::SHIFT, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel }]);
    for _ in 0..10 {
        h.frame(vec![]);
    }
    assert_eq!(h.app.view.zoom, z, "no zoom");
    assert_ne!(h.app.view.offset, off, "the view moved");
    // open proposals can be listed
    h.app.list_open_proposals();
    assert!(h.app.find.open);
}

#[test]
fn split_into_several_rows_and_take_a_page_out() {
    let mut h = H::new("split-n");
    let id = h.app.new_annotation(Geometry::Box { x: 40.0, y: 40.0, w: 300.0, h: 90.0, rotation_deg: 0.0 }).unwrap();
    h.app.op(|p, _, _, _| {
        if let Some(a) = p.get_mut(&id) {
            let t = a.transcription.get_or_insert_with(Default::default);
            t.text = "ONE\nTWO\nSIX".into();
            t.writing_mode = WritingMode::HorizontalTb;
            t.direction = Direction::Ltr;
        }
    });
    h.app.selection = vec![id.clone()];
    let ctx = h.ctx.clone();
    h.app.split_into(3, crate::app::SplitAxis::Auto, &ctx);
    assert_eq!(h.app.selection.len(), 3);
    let texts: Vec<String> = h.app.selection.iter().map(|i| h.page().get(i).unwrap().text().to_string()).collect();
    assert_eq!(texts, ["ONE", "TWO", "SIX"]);
    let tops: Vec<f64> = h.app.selection.iter().map(|i| h.page().get(i).unwrap().geometry.bounds().0[1]).collect();
    assert!(tops[0] < tops[1] && tops[1] < tops[2], "rows from the top: {tops:?}");
    // read one after the other
    let orders: Vec<Option<u32>> = h.app.selection.iter().map(|i| h.page().get(i).unwrap().reading_order).collect();
    if let (Some(a), Some(b), Some(c)) = (orders[0], orders[1], orders[2]) {
        assert!(b == a + 1 && c == b + 1, "{orders:?}");
    }
    // taking the page out keeps its files aside
    let n = h.app.pages().len();
    let pid = h.app.cur_id().unwrap();
    let root = h.app.store.as_ref().unwrap().root.clone();
    h.app.remove_pages(std::slice::from_ref(&pid), &ctx);
    assert_eq!(h.app.pages().len(), n - 1);
    assert!(h.app.store.as_ref().unwrap().entry(&pid).is_none());
    let kept = std::fs::read_dir(root.join(".labeldesk/removed")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(&pid));
    assert!(kept, "its files are kept in .labeldesk/removed");
}

#[test]
fn every_action_has_a_name_and_runs_without_a_selection() {
    let mut h = H::new("actions");
    let ctx = h.ctx.clone();
    for id in crate::app::RUN_ACTIONS {
        assert!(crate::app::ACTIONS.iter().any(|a| a.0 == *id), "{id} is listed in the shortcuts");
        if matches!(*id, "delete_page" | "pre_annotate_todo" | "read_regions" | "second_reading" | "text_check" | "masks_selection") {
            continue; // need models or open a dialog
        }
        h.app.run_action(id, &ctx);
    }
    // ids are unique
    let mut ids: Vec<&str> = crate::app::ACTIONS.iter().map(|a| a.0).collect();
    ids.sort();
    let before = ids.len();
    ids.dedup();
    assert_eq!(ids.len(), before);
}

#[test]
fn the_pipeline_runs_steps_without_a_model() {
    let mut h = H::new("pipe-actions");
    // take the regions away: grouping nearby lines brings them back
    let regions: Vec<String> = h.page().annotations.iter().filter(|a| a.level == Level::Region).map(|a| a.id.clone()).collect();
    h.app.op(move |p, _, _, _| p.annotations.retain(|a| !regions.contains(&a.id)));
    assert!(!h.page().annotations.iter().any(|a| a.level == Level::Region));
    let pid = h.app.cur_id().unwrap();
    let idx = h.app.page;
    let n = h.app.run_pipe_action(idx, &pid, pipeline::PipeAction::GroupLines);
    assert!(n > 0 && h.page().annotations.iter().any(|a| a.level == Level::Region), "regions made");
    // a whole pipeline of steps without models runs page by page
    h.app.settings.pipeline = pipeline::Steps { panels: None, balloons: None, regions: None, sfx: None, read: false, second: false, order: true, check: false, fit: false, model_lines: true, actions: vec![pipeline::StepAction { action: pipeline::PipeAction::OutlineRegions, at_end: true }] };
    let ctx = h.ctx.clone();
    h.app.pre_annotate(&[idx], &ctx);
    for _ in 0..50 {
        h.frame(vec![]);
        if !h.app.pipeline.busy() {
            break;
        }
    }
    assert!(!h.app.pipeline.busy(), "{:?}", h.app.message);
}

#[test]
fn concave_outlines_fill_only_inside() {
    // testser page 014, panel 2: the region's stepped outline (with corners on straight sides)
    let pts: Vec<Pos2> = [[719.86, 357.37], [741.25, 357.37], [741.25, 359.82], [763.37, 359.82], [763.37, 400.02], [741.25, 400.02], [741.25, 473.97], [719.86, 473.97]].iter().map(|p| egui::pos2(p[0] as f32 * 3.0, p[1] as f32 * 3.0)).collect();
    let tris = super::canvas::triangulate(&pts);
    let area = |a: Pos2, b: Pos2, c: Pos2| ((b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)).abs() / 2.0;
    let filled: f32 = tris.iter().map(|t| area(pts[t[0]], pts[t[1]], pts[t[2]])).sum();
    let n = pts.len();
    let poly: f32 = ((0..n).map(|i| pts[i].x * pts[(i + 1) % n].y - pts[(i + 1) % n].x * pts[i].y).sum::<f32>() / 2.0).abs();
    assert!((filled - poly).abs() < poly * 0.001, "filled {filled} of {poly}");
    // every triangle's centre lies inside the shape
    let inside = |p: Pos2| {
        let mut c = false;
        for i in 0..n {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
                c = !c;
            }
        }
        c
    };
    assert!(tris.iter().all(|t| inside(egui::pos2((pts[t[0]].x + pts[t[1]].x + pts[t[2]].x) / 3.0, (pts[t[0]].y + pts[t[1]].y + pts[t[2]].y) / 3.0))));
    // with corners in the middle of straight sides
    let mut more = pts.clone();
    more.insert(1, egui::pos2((pts[0].x + pts[1].x) / 2.0, pts[0].y));
    let t2 = super::canvas::triangulate(&more);
    let f2: f32 = t2.iter().map(|t| area(more[t[0]], more[t[1]], more[t[2]])).sum();
    assert!((f2 - poly).abs() < poly * 0.001);
}

#[test]
fn every_region_gets_its_own_step_even_those_made_in_the_page_step() {
    let mut h = H::new("regions-one-by-one");
    h.app.settings.workflow = crate::assist::Workflow { passes: vec![Pass::Regions], skip_checked: false, ..Default::default() };
    h.key(Key::F6, Modifiers::NONE);
    h.key(Key::Enter, Modifiers::NONE);
    let items = h.app.review.as_ref().unwrap().session.items.clone();
    assert_eq!(items.first().map(|i| (i.pass, i.annotation_id.is_none())), Some((Pass::Regions, true)), "the page step first");
    // a region made during the page step
    h.app.draw_level = Level::Region;
    let id = h.app.new_annotation(Geometry::Box { x: 10.0, y: 10.0, w: 60.0, h: 60.0, rotation_deg: 0.0 }).unwrap();
    h.app.new_annotation(Geometry::Box { x: 10.0, y: 100.0, w: 60.0, h: 60.0, rotation_deg: 0.0 }).unwrap();
    let ctx = h.ctx.clone();
    h.app.review_confirm(&ctx);
    let regions = h.page().annotations.iter().filter(|a| a.level == Level::Region).count();
    let steps: Vec<String> = h.app.review.as_ref().unwrap().session.items.iter().filter(|i| i.pass == Pass::Regions).filter_map(|i| i.annotation_id.clone()).collect();
    assert_eq!(steps.len(), regions, "one step per region");
    assert!(steps.contains(&id), "the new one too");
    // leaving the first region's step keeps the others
    h.app.review_confirm(&ctx);
    let r = h.app.review.as_ref().unwrap();
    let left = r.session.items.iter().skip(r.session.pos).filter(|i| i.pass == Pass::Regions && i.annotation_id.is_some()).count();
    assert_eq!(left, regions - 1, "the other regions are still to come");
}
