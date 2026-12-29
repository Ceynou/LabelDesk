//! Acceptance checks for assisted annotation (spec v1.1, sections 18–25), on the data layer.

use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::assist::{self, CharStatus, NeedKind, QueueKind, Suggest};
use crate::schema::*;
use crate::store::Store;
use crate::{geom, review, util};

fn sample(name: &str) -> (Store, PathBuf) {
    let d = std::env::temp_dir().join(format!("labeldesk-assist-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let s = crate::sample::create_project(&d, "tester").unwrap();
    (s, d)
}

fn find<'a>(p: &'a PageFile, text: &str) -> &'a Annotation {
    p.annotations.iter().find(|a| a.text() == text && a.level == Level::Line).unwrap_or_else(|| panic!("no line {text}"))
}

fn centre(q: &[[f64; 2]; 4]) -> [f64; 2] {
    [(q[0][0] + q[1][0] + q[2][0] + q[3][0]) / 4.0, (q[0][1] + q[1][1] + q[2][1] + q[3][1]) / 4.0]
}

#[test]
fn eight_ordered_boxes_for_an_eight_character_japanese_line() {
    let (mut s, _d) = sample("eight");
    let cfg = s.manifest.config.clone();
    let page = &mut s.pages[0];
    let line = find(page, "いらっしゃいませ").clone();
    assert!(assist::chars_of(page, &line.id).is_empty());
    assert_eq!(assist::char_status(page, &line, &cfg), CharStatus::None(8));
    let (added, _, _) = assist::regenerate_chars(page, &line.id, &cfg, "tester", "t");
    assert_eq!(added, 8);
    let mut kids: Vec<&Annotation> = assist::chars_of(page, &line.id);
    kids.sort_by_key(|c| c.reading_order);
    let text: String = kids.iter().map(|c| c.text()).collect();
    assert_eq!(text, "いらっしゃいませ");
    let ys: Vec<f64> = kids.iter().map(|c| c.geometry.bounds().0[1]).collect();
    assert!(ys.windows(2).all(|w| w[1] > w[0]), "vertical text goes down: {ys:?}");
    for c in &kids {
        let q = c.geometry.corners().unwrap();
        assert!(line.geometry.contains(centre(&q), 1.0));
        assert_eq!(c.provenance.origin, Origin::Heuristic);
        assert_eq!(c.provenance.fields["geometry"], FieldState::HeuristicProposal);
        assert_eq!(c.review.state, ReviewState::AiProposed);
        let h = c.provenance.heuristic.as_ref().unwrap();
        assert_eq!(h.algorithm, assist::CHAR_ALGO);
        assert_eq!(h.source_text, "いらっしゃいませ");
        assert_eq!(h.source_transcription_revision, line.revision);
        assert_eq!(h.span[1] - h.span[0], 1);
    }
    assert_eq!(assist::char_status(page, &line, &cfg), CharStatus::Proposed(8));
}

#[test]
fn graphemes_not_code_points_and_proportional_latin() {
    let (s, _d) = sample("graph");
    let mut page = s.pages[0].clone();
    let mut a = Annotation::new("a-x".into(), Level::Line, &page.page_id, Geometry::Box { x: 0.0, y: 0.0, w: 400.0, h: 40.0, rotation_deg: 0.0 }, "t", "t");
    a.transcription = Some(Transcription { text: "e\u{301}👩‍👩‍👧 Wil".into(), ..Default::default() });
    page.annotations.push(a.clone());
    let (props, frame) = assist::propose_chars(&a, &page, &CharPolicy::default());
    assert_eq!(frame, "quad");
    let texts: Vec<&str> = props.iter().map(|p| p.text.as_str()).collect();
    assert_eq!(texts, vec!["e\u{301}", "👩‍👩‍👧", "W", "i", "l"], "space skipped, clusters kept whole");
    assert_eq!(props[1].span, [1, 2]);
    let width = |p: &assist::CharProposal| p.quad[1][0] - p.quad[0][0];
    assert!(width(&props[2]) > width(&props[3]) * 2.0, "W is wider than i");
    // right-to-left text runs the other way
    let mut b = a.clone();
    b.transcription.as_mut().unwrap().direction = Direction::Rtl;
    let (rtl, _) = assist::propose_chars(&b, &page, &CharPolicy::default());
    assert!(rtl[0].quad[0][0] > rtl[4].quad[0][0]);
}

#[test]
fn perspective_aware_boxes_follow_the_sign() {
    let (s, _d) = sample("persp");
    let page = &s.pages[0];
    let line = find(page, "喫茶店");
    let (props, frame) = assist::propose_chars(line, page, &CharPolicy::default());
    assert_eq!(frame, "rectified");
    assert_eq!(props.len(), 3);
    // compare with the generator's true character quads (drawn through the same perspective)
    let truth: Vec<&Annotation> = assist::chars_of(page, &line.id);
    for (p, t) in props.iter().zip(truth.iter()) {
        let (pc, tc) = (centre(&p.quad), centre(&t.geometry.corners().unwrap()));
        assert!(geom::dist(pc, tc) < 12.0, "{} proposed at {pc:?}, truth {tc:?}", p.text);
        assert!(geom::quad_order_ok(&p.quad));
    }
    // mapping back and forth through the homography is consistent
    let r = line.rectification.as_ref().unwrap();
    let h = geom::homography(&r.source, &[[0.0, 0.0], [r.target_size[0] as f64, 0.0], [r.target_size[0] as f64, r.target_size[1] as f64], [0.0, r.target_size[1] as f64]]).unwrap();
    let inv = geom::homography(&[[0.0, 0.0], [r.target_size[0] as f64, 0.0], [r.target_size[0] as f64, r.target_size[1] as f64], [0.0, r.target_size[1] as f64]], &r.source).unwrap();
    let c = centre(&props[1].quad);
    assert!(geom::dist(geom::apply_h(&inv, geom::apply_h(&h, c)), c) < 1e-6);
}

#[test]
fn text_change_makes_boxes_stale_and_regeneration_keeps_manual_fixes() {
    let (mut s, _d) = sample("stale");
    let cfg = s.manifest.config.clone();
    let policy = cfg.review.clone();
    let page = &mut s.pages[0];
    let line = find(page, "いらっしゃいませ").clone();
    assist::regenerate_chars(page, &line.id, &cfg, "tester", "t");
    // a person nudges the first box
    let mut kids: Vec<Annotation> = assist::chars_of(page, &line.id).into_iter().cloned().collect();
    kids.sort_by_key(|c| c.reading_order);
    let first = kids[0].id.clone();
    {
        let c = page.get_mut(&first).unwrap();
        let old = c.clone();
        c.geometry.translate([1.0, 0.5]);
        review::on_edit(&old, c, &policy, "alice", "t2");
        assert_eq!(c.provenance.fields["geometry"], FieldState::Corrected);
        assert!(!assist::untouched_proposal(c));
    }
    // the transcription changes: boxes are flagged, not deleted
    {
        let l = page.get_mut(&line.id).unwrap();
        let old = l.clone();
        l.transcription.as_mut().unwrap().text = "いらっしゃい".into();
        review::on_edit(&old, l, &policy, "alice", "t3");
    }
    let l2 = page.get(&line.id).unwrap().clone();
    assert!(matches!(assist::char_status(page, &l2, &cfg), CharStatus::Stale(8)));
    assert_eq!(assist::chars_of(page, &line.id).len(), 8, "nothing silently deleted");
    let issues = crate::validate::validate_page(&cfg, page, None);
    assert!(issues.iter().any(|i| i.rule == "char_stale"));
    // regenerate: untouched proposals are replaced, the manual fix survives
    let (added, kept, removed) = assist::regenerate_chars(page, &line.id, &cfg, "alice", "t4");
    assert_eq!((kept, removed), (1, 7));
    assert_eq!(added, 5, "6 characters now, the first one is kept");
    assert!(page.get(&first).is_some());
    let kids = assist::chars_of(page, &line.id);
    assert_eq!(kids.len(), 6);
}

#[test]
fn reading_order_follows_conventions_and_manual_fixes_survive() {
    let (s, _d) = sample("order");
    let cfg = s.manifest.config.clone();
    let mut page = s.pages[1].clone(); // empty webtoon page used as canvas
    page.annotations.clear();
    // three vertical Japanese columns inside one balloon, created without any order
    let mut bubble = Annotation::new("a-b".into(), Level::Container, &page.page_id, Geometry::Box { x: 100.0, y: 100.0, w: 300.0, h: 300.0, rotation_deg: 0.0 }, "t", "t");
    bubble.classes.insert("story".into());
    page.annotations.push(bubble);
    for (i, x) in [150.0, 330.0, 240.0].iter().enumerate() {
        let mut l = Annotation::new(format!("a-l{i}"), Level::Line, &page.page_id, Geometry::Box { x: *x, y: 120.0, w: 40.0, h: 220.0, rotation_deg: 0.0 }, "t", "t");
        l.parent = Some("a-b".into());
        l.transcription = Some(Transcription { text: "テスト".into(), writing_mode: WritingMode::VerticalRl, direction: Direction::Ttb, ..Default::default() });
        page.annotations.push(l);
    }
    assert!(assist::apply_order(&mut page, &cfg, Direction::Rtl) >= 3);
    let o = |p: &PageFile, id: &str| p.get(id).unwrap().reading_order.unwrap();
    assert_eq!((o(&page, "a-l1"), o(&page, "a-l2"), o(&page, "a-l0")), (1, 2, 3), "rightmost column first");
    assert!(!assist::manual_order(page.get("a-l1").unwrap()));
    // a person decides the left column comes first
    {
        let policy = cfg.review.clone();
        let l = page.get_mut("a-l0").unwrap();
        let old = l.clone();
        l.reading_order = Some(1);
        review::on_edit(&old, l, &policy, "alice", "t");
    }
    assert!(assist::manual_order(page.get("a-l0").unwrap()));
    assist::apply_order(&mut page, &cfg, Direction::Rtl);
    assert_eq!(o(&page, "a-l0"), 1, "manual order survives recalculation");
    assert_eq!((o(&page, "a-l1"), o(&page, "a-l2")), (2, 3));
    // the same columns set horizontal on a left-to-right page read top to bottom, left to right
    let mut h = page.clone();
    for a in h.annotations.iter_mut() {
        a.reading_order = None;
        a.reading = None;
        if let Some(t) = &mut a.transcription {
            t.writing_mode = WritingMode::HorizontalTb;
            t.direction = Direction::Ltr;
        }
    }
    assist::apply_order(&mut h, &cfg, Direction::Ltr);
    assert_eq!((o(&h, "a-l0"), o(&h, "a-l2"), o(&h, "a-l1")), (1, 2, 3));
    // keyboard reordering swaps neighbours and marks them manual
    assert!(assist::nudge_order(&mut h, "a-l1", -1));
    assert_eq!((o(&h, "a-l1"), o(&h, "a-l2")), (2, 3));
}

#[test]
fn quick_review_points_at_missing_fields_and_approves_in_one_action() {
    let (mut s, _d) = sample("quick");
    let cfg = s.manifest.config.clone();
    let page = &mut s.pages[0];
    let id = find(page, "いらっしゃいませ").id.clone();
    let needs = assist::needs(page.get(&id).unwrap(), page, &cfg);
    let fields: Vec<&str> = needs.iter().map(|n| n.field).collect();
    assert_eq!(fields, vec!["recognizability", "classes"], "{needs:#?}");
    assert!(matches!(needs[1].suggestion, Some((Suggest::Class(ref c), _)) if c == "story"), "text type suggested from the balloon");
    // nothing is invented: approval stops at the first unresolved field
    let err = assist::quick_approve(page, &id, &cfg, "reviewer.b", "t").unwrap_err();
    assert!(err.starts_with("Legibility"), "{err}");
    assert_eq!(page.get(&id).unwrap().recognizability, None);
    for n in &needs {
        let (sugg, _) = n.suggestion.clone().unwrap();
        assist::apply_suggestion(page, &id, &sugg, &cfg, "reviewer.b", "t");
    }
    assist::quick_approve(page, &id, &cfg, "reviewer.b", "t").unwrap();
    let a = page.get(&id).unwrap();
    assert_eq!(a.review.state, ReviewState::HumanReviewed);
    assert_eq!(a.checks["classes"].state, CheckState::Confirmed);
    assert_eq!(a.checks["recognizability"].by, "reviewer.b");
}

#[test]
fn proposed_characters_are_never_promoted_silently() {
    let (mut s, _d) = sample("promote");
    let mut cfg = s.manifest.config.clone();
    cfg.level_overrides.push(LevelOverride { class: "story".into(), level: Level::Char, requirement: Requirement::Required });
    let page = &mut s.pages[0];
    let id = find(page, "どうして").id.clone();
    let n = assist::needs(page.get(&id).unwrap(), page, &cfg);
    assert!(n.iter().any(|x| x.field == "char_boxes" && x.kind == NeedKind::Missing));
    assist::regenerate_chars(page, &id, &cfg, "reviewer.b", "t");
    let err = assist::quick_approve(page, &id, &cfg, "reviewer.b", "t").unwrap_err();
    assert!(err.starts_with("Character boxes"), "{err}");
    assert!(assist::chars_of(page, &id).iter().all(|c| c.review.state == ReviewState::AiProposed && c.review.approvals.is_empty()));
    // accepting makes them drafts owned by a person, still not verified
    assist::apply_suggestion(page, &id, &Suggest::AcceptChars(4), &cfg, "reviewer.b", "t");
    assert!(assist::chars_of(page, &id).iter().all(|c| c.review.state == ReviewState::Draft && c.provenance.fields["geometry"] == FieldState::Accepted));
    assist::quick_approve(page, &id, &cfg, "reviewer.b", "t").unwrap();
    assert!(assist::chars_of(page, &id).iter().all(|c| c.review.approvals.is_empty()), "approving the line does not approve its characters");
}

#[test]
fn queues_metrics_and_sessions() {
    let (mut s, _d) = sample("queue");
    let cfg = s.manifest.config.clone();
    let id = find(&s.pages[0], "いらっしゃいませ").id.clone();
    assist::regenerate_chars(&mut s.pages[0], &id, &cfg, "t", "t");
    let q: usize = s.pages.iter().map(|p| p.annotations.iter().filter(|a| assist::matches_kind(QueueKind::HeuristicChars, a, p, &cfg)).count()).sum();
    assert_eq!(q, 8);
    // the review workflow visits lines in reading order, pass by pass
    let wf = assist::Workflow::default();
    let steps = assist::page_steps(&s.pages[0], &cfg, &wf.order(), None, false, false);
    let first: Vec<&str> = steps.iter().filter(|i| i.pass == assist::Pass::LineBoxes).filter_map(|i| s.pages[0].get(i.annotation_id.as_ref().unwrap())).map(|a| a.text()).collect();
    assert_eq!(first.first(), Some(&"その夜"), "reading order: the caption in panel 1 comes first: {first:?}");
    let passes: Vec<assist::Pass> = steps.iter().map(|i| i.pass).collect();
    // passes run one after the other; the reading order comes as sub-steps of each level
    let main: Vec<assist::Pass> = passes.iter().copied().filter(|p| *p != assist::Pass::ReadingOrder).collect();
    assert!(main.windows(2).all(|w| w[0] <= w[1]), "passes run one after the other");
    let first_order = passes.iter().position(|p| *p == assist::Pass::ReadingOrder).expect("order steps");
    assert!(passes[..first_order].contains(&assist::Pass::Panels) || passes[..first_order].contains(&assist::Pass::Containers) || passes[..first_order].contains(&assist::Pass::Regions), "after a level's boxes");
    assert!(passes[first_order..].contains(&assist::Pass::Legibility), "before the later passes, not all at the end");
    assert_eq!(passes.last(), Some(&assist::Pass::Masks), "masks come last, once everything else is annotated");
    let masked: Vec<&Annotation> = steps.iter().filter(|i| i.pass == assist::Pass::Masks).filter_map(|i| s.pages[0].get(i.annotation_id.as_ref().unwrap())).collect();
    assert!(!masked.is_empty() && masked.iter().all(|a| matches!(a.level, Level::Line | Level::Word | Level::Region)), "only text is masked");
    assert!(steps.iter().any(|i| i.pass == assist::Pass::MissingBoxes && i.annotation_id.is_none()), "page steps have no label");
    // missing boxes at the end move before the reading order
    let late = assist::Workflow { missing_at_end: true, ..Default::default() };
    let o = late.order();
    let k = o.iter().position(|p| *p == assist::Pass::ReadingOrder).unwrap();
    assert_eq!(o[k - 1], assist::Pass::MissingBoxes);
    // a search filter keeps only those labels and leaves out page steps
    let only: BTreeSet<String> = [id.clone()].into_iter().collect();
    let f = assist::page_steps(&s.pages[0], &cfg, &wf.order(), Some(&only), false, false);
    assert!(!f.is_empty() && f.iter().all(|i| i.annotation_id.as_deref() == Some(id.as_str())));
    let missing = s.pages.iter().any(|p| p.get(&id).is_some_and(|a| assist::matches_kind(QueueKind::MissingFields, a, p, &cfg)));
    assert!(missing);
    let sess = assist::ReviewSession {
        workflow: wf,
        pages: s.pages.iter().map(|p| p.page_id.clone()).collect(),
        filter: None,
        page: 0,
        items: steps.clone(),
        pos: 3,
        done: [0, 1, 2].into_iter().collect(),
        known: Default::default(),
        completed_pages: Default::default(),
        reviewed: 3,
        started: util::now(),
        user: "t".into(),
    };
    let back: assist::ReviewSession = serde_json::from_str(&serde_json::to_string(&sess).unwrap()).unwrap();
    assert_eq!(back, sess);
    let refs: Vec<&PageFile> = s.pages.iter().collect();
    let m = assist::metrics(&refs, &cfg);
    assert_eq!(m.provisional_chars, 8);
    assert!(m.complete_required > m.fully_approved, "complete is not the same as verified: {m:?}");
    assert!(m.verified_transcription >= 4);
    assert_eq!(m.pages_awaiting_inspection, 4);
}

#[test]
fn two_digit_numbers_share_one_cell_in_vertical_text() {
    let (mut s, _d) = sample("tcy");
    let cfg = s.manifest.config.clone();
    let id = find(&s.pages[0], "いらっしゃいませ").id.clone();
    let line = s.pages[0].get_mut(&id).unwrap();
    line.transcription.as_mut().unwrap().text = "あと12分".into();
    let a = line.clone();
    let (cells, _) = assist::propose_chars(&a, &s.pages[0], &cfg.quick.chars);
    assert_eq!(cells.len(), 5);
    let (one, two) = (&cells[2], &cells[3]);
    assert_eq!((one.text.as_str(), two.text.as_str()), ("1", "2"));
    assert!((one.cell[1] - two.cell[1]).abs() < 1e-9 && (one.cell[3] - two.cell[3]).abs() < 1e-9, "same place in the column");
    assert!(one.cell[2] <= two.cell[0] + 1e-9, "side by side, 1 on the left: {:?} {:?}", one.cell, two.cell);
    let span = |c: &assist::CharProposal| c.cell[3] - c.cell[1];
    assert!((span(one) - span(&cells[0])).abs() < 1e-6, "the pair takes one character's height");
    // the shared cell has no draggable border inside it
    let borders = assist::preview_borders(&a, &s.pages[0], &cfg.quick.chars, None);
    assert_eq!(borders.len(), 3);
}

#[test]
fn monospaced_lines_get_equal_cells() {
    let (mut s, _d) = sample("mono");
    let cfg = s.manifest.config.clone();
    let id = find(&s.pages[0], "いらっしゃいませ").id.clone();
    let line = s.pages[0].get_mut(&id).unwrap();
    {
        let t = line.transcription.as_mut().unwrap();
        t.text = "Hi, Wim!".into();
        t.writing_mode = WritingMode::HorizontalTb;
        t.direction = Direction::Ltr;
    }
    let width = |a: &Annotation, p: &PageFile| assist::propose_chars(a, p, &cfg.quick.chars).0.iter().map(|c| ((c.cell[2] - c.cell[0]) * 1e4).round() as i64).collect::<BTreeSet<_>>().len();
    let a = line.clone();
    assert!(width(&a, &s.pages[0]) > 1, "proportional by default");
    s.pages[0].get_mut(&id).unwrap().attributes.insert("monospace".into());
    let a = s.pages[0].get(&id).unwrap().clone();
    assert_eq!(width(&a, &s.pages[0]), 1, "monospace: one width");
}

#[test]
fn grouping_the_selection_makes_one_parent() {
    let (mut s, _d) = sample("group");
    let cfg = s.manifest.config.clone();
    let lines: Vec<String> = s.pages[0].annotations.iter().filter(|a| a.level == Level::Line).take(2).map(|a| a.id.clone()).collect();
    let (gid, level, n) = assist::group_into(&mut s.pages[0], &lines, &cfg, "t", "t").unwrap();
    assert_eq!((level, n), (Level::Region, 2));
    for l in &lines {
        assert_eq!(s.pages[0].get(l).unwrap().parent.as_deref(), Some(gid.as_str()));
        let (lo, hi) = s.pages[0].get(l).unwrap().geometry.bounds();
        assert!(s.pages[0].get(&gid).unwrap().geometry.contains(lo, 0.5) && s.pages[0].get(&gid).unwrap().geometry.contains(hi, 0.5));
    }
    let (_, l2, _) = assist::group_into(&mut s.pages[0], &[gid], &cfg, "t", "t").unwrap();
    assert_eq!(l2, Level::Container, "regions group into a container");
}

#[test]
fn old_text_types_move_to_the_new_ones_and_order_skips_background() {
    let (mut s, _d) = sample("migrate");
    let mut cfg = s.manifest.config.clone();
    cfg.text_classes.push(ClassDef { id: "handwritten".into(), name: "Handwritten".into(), color: [1, 2, 3] });
    let id = find(&s.pages[0], "いらっしゃいませ").id.clone();
    s.pages[0].get_mut(&id).unwrap().classes = ["handwritten".to_string()].into_iter().collect();
    assert_eq!(assist::retired_labels(&s.pages[0]), 1);
    assert!(assist::migrate_config(&mut cfg));
    assert!(cfg.class("handwritten").is_none() && cfg.attributes.iter().any(|a| a == "handwritten") && cfg.class("story").is_some());
    assert_eq!(assist::migrate_classes(&mut s.pages[0]), 1);
    let a = s.pages[0].get(&id).unwrap();
    assert!(a.classes.is_empty() && a.attributes.contains("handwritten"));
    // the fine types of before go under the broad ones, and stay as tags
    let mut old = a.clone();
    for (fine, broad, tag) in [("dialogue", "story", "dialogue"), ("signage", "diegetic", "sign"), ("page_number", "paratext", "page_number"), ("secondary", "story", "aside")] {
        old.classes = [fine.to_string()].into_iter().collect();
        old.tags.clear();
        let mut p = PageFile { annotations: vec![old.clone()], ..s.pages[0].clone() };
        assert_eq!(assist::migrate_classes(&mut p), 1);
        assert!(p.annotations[0].classes.contains(broad) && p.annotations[0].tags.contains(tag), "{fine}");
    }
    let mut old_cfg = cfg.clone();
    old_cfg.text_classes.insert(0, ClassDef { id: "signage".into(), name: "Signage".into(), color: [1, 1, 1] });
    old_cfg.level_overrides.push(LevelOverride { class: "signage".into(), level: Level::Char, requirement: Requirement::Required });
    old_cfg.reading.unordered_classes = vec!["background".into(), "sfx".into(), "page_number".into()];
    assert!(assist::migrate_config(&mut old_cfg));
    assert!(old_cfg.class("signage").is_none() && old_cfg.class("diegetic").is_some());
    assert!(old_cfg.level_overrides.iter().any(|o| o.class == "diegetic"));
    assert_eq!(old_cfg.reading.unordered_classes, vec!["diegetic", "sfx", "paratext"]);
    // background text, sound effects and page numbers are read outside the order
    let mut bg = a.clone();
    bg.classes = ["sfx".to_string()].into_iter().collect();
    assert!(assist::is_unordered(&bg, &cfg));
    assert!(!cfg.reading.auto_suggest, "order is computed at the end by default");
}

#[test]
fn keyboard_nudges_grow_shrink_and_move() {
    let g = Geometry::Box { x: 10.0, y: 10.0, w: 20.0, h: 40.0, rotation_deg: 0.0 };
    assert_eq!(assist::nudge_shape(&g, assist::Side::Right, 2.0, false), Geometry::Box { x: 10.0, y: 10.0, w: 22.0, h: 40.0, rotation_deg: 0.0 });
    assert_eq!(assist::nudge_shape(&g, assist::Side::Left, -1.0, false), Geometry::Box { x: 11.0, y: 10.0, w: 19.0, h: 40.0, rotation_deg: 0.0 });
    assert_eq!(assist::nudge_shape(&g, assist::Side::Top, 3.0, true), Geometry::Box { x: 10.0, y: 7.0, w: 20.0, h: 40.0, rotation_deg: 0.0 });
    let q = Geometry::Quad { points: [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]] };
    assert_eq!(assist::nudge_shape(&q, assist::Side::Bottom, 1.0, false), Geometry::Quad { points: [[0.0, 0.0], [10.0, 0.0], [10.0, 11.0], [0.0, 11.0]] });
}

#[test]
fn coarse_answers_need_refining() {
    let (mut s, _d) = sample("coarse");
    let cfg = s.manifest.config.clone();
    let id = find(&s.pages[0], "いらっしゃいませ").id.clone();
    s.pages[0].get_mut(&id).unwrap().recognizability = Some(Recognizability::NotPerfect);
    s.pages[0].get_mut(&id).unwrap().confidence.transcription = Some(Confidence::Uncertain);
    let a = s.pages[0].get(&id).unwrap().clone();
    let n = assist::needs(&a, &s.pages[0], &cfg);
    assert!(n.iter().any(|x| x.field == "recognizability" && x.message.contains("not perfectly")));
    assert!(n.iter().any(|x| x.field == "confidence"));
}

/// A white page with black strokes (filled rectangles) for the box-fitting tests.
fn strokes(rects: &[[u32; 4]]) -> image::RgbaImage {
    let mut img = image::RgbaImage::from_pixel(200, 220, image::Rgba([255, 255, 255, 255]));
    for r in rects {
        for y in r[1]..r[3] {
            for x in r[0]..r[2] {
                img.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
            }
        }
    }
    img
}

fn bx(x: f64, y: f64, w: f64, h: f64) -> Geometry {
    Geometry::Box { x, y, w, h, rotation_deg: 0.0 }
}

#[test]
fn fitting_grows_a_clipped_box_and_shrinks_a_loose_one() {
    // a character (two strokes) with a dakuten beside it, the next character just below, and a
    // balloon outline running down the left
    let img = strokes(&[[40, 40, 70, 46], [52, 40, 58, 72], [73, 36, 76, 42], [40, 76, 70, 108], [20, 0, 22, 220]]);
    let fit = |g: Geometry, others: &[Geometry]| {
        let a = Annotation::new("c".into(), Level::Char, "p", g, "t", "now");
        assist::fit_to_ink(&img, &a, others, None, 1.0, 1.0).map(|g| g.bounds())
    };
    let next = vec![bx(40.0, 76.0, 30.0, 32.0)];
    // clipped by several pixels on every side: grows over the strokes and the dakuten
    let (lo, hi) = fit(bx(45.0, 44.0, 20.0, 24.0), &next).expect("a clipped box grows");
    assert!((lo[0] - 39.0).abs() <= 1.5 && (lo[1] - 35.0).abs() <= 1.5, "{lo:?}");
    assert!((hi[0] - 77.0).abs() <= 1.5 && (hi[1] - 73.0).abs() <= 1.5, "{hi:?}");
    // the next character and the outline stay out
    assert!(hi[1] < 76.0 && lo[0] > 22.0);
    // a loose box (taking in a bit of the outline) shrinks to the same strokes
    let (lo2, hi2) = fit(bx(18.0, 30.0, 64.0, 44.0), &next).expect("a loose box shrinks");
    assert!((lo2[0] - lo[0]).abs() <= 1.5 && (hi2[0] - hi[0]).abs() <= 1.5 && (lo2[1] - lo[1]).abs() <= 1.5 && (hi2[1] - hi[1]).abs() <= 1.5, "{lo2:?} {hi2:?}");
    // a box that already fits is left alone
    assert!(fit(bx(lo[0], lo[1], hi[0] - lo[0], hi[1] - lo[1]), &next).is_none());
    // a blank area has nothing to fit
    assert!(fit(bx(120.0, 120.0, 30.0, 30.0), &[]).is_none());
}

#[test]
fn fitting_a_character_leaves_furigana_beside_its_line() {
    // a character in a vertical line, its furigana just right of the line, clipped on the left
    let img = strokes(&[[40, 40, 70, 46], [52, 40, 58, 72], [72, 44, 76, 50], [72, 56, 76, 62]]);
    let mut c = Annotation::new("c".into(), Level::Char, "p", bx(44.0, 42.0, 24.0, 28.0), "t", "now");
    c.parent = Some("l".into());
    let line = bx(38.0, 30.0, 33.0, 160.0);
    let (lo, hi) = assist::fit_to_ink(&img, &c, &[], Some(&line), 1.0, 1.0).expect("it grows to the left").bounds();
    assert!((lo[0] - 39.0).abs() <= 1.5, "{lo:?}");
    assert!(hi[0] < 72.0, "the furigana stays out: {hi:?}");
    // a line is fitted to the strokes inside it only
    let l = Annotation::new("l".into(), Level::Line, "p", bx(42.0, 38.0, 26.0, 36.0), "t", "now");
    let (_, lhi) = assist::fit_to_ink(&img, &l, &[], None, 2.0, 1.0).expect("the line grows").bounds();
    assert!(lhi[0] < 72.0, "{lhi:?}");
}

#[test]
fn tilted_lines_make_a_tilted_group_and_slanted_charspot_lines_a_rotated_box() {
    // a rotated box comes back as itself
    let g = Geometry::Box { x: 100.0, y: 50.0, w: 30.0, h: 200.0, rotation_deg: 5.0 };
    let back = assist::oriented_box(&g.outline(), 5.0, 0.0).unwrap();
    let (Geometry::Box { x, y, w, h, rotation_deg }, Geometry::Box { x: x2, y: y2, w: w2, h: h2, .. }) = (&back, &g) else { panic!() };
    assert!((x - x2).abs() < 0.05 && (y - y2).abs() < 0.05 && (w - w2).abs() < 0.05 && (h - h2).abs() < 0.05 && (*rotation_deg - 5.0).abs() < 1e-9, "{back:?}");
    // three lines tilted alike: the group follows their tilt
    let mk = |dx: f64| Annotation::new(format!("l{dx}"), Level::Line, "p", Geometry::Box { x: 100.0 + dx, y: 50.0, w: 30.0, h: 200.0, rotation_deg: 5.0 }, "t", "now");
    let lines = vec![mk(0.0), mk(-40.0), mk(-80.0)];
    let group = assist::tilted_group_box(&lines, 2.0).expect("a tilted group");
    assert!(matches!(group, Geometry::Box { rotation_deg, .. } if (rotation_deg - 5.0).abs() < 1e-9));
    for l in &lines {
        for p in l.geometry.outline() {
            assert!(group.contains(p, 0.5), "holds {p:?}");
        }
    }
    let (lo, hi) = group.bounds();
    assert!(group.area() < (hi[0] - lo[0]) * (hi[1] - lo[1]) * 0.95, "tighter than an upright box");
    // upright lines keep an upright group
    let up: Vec<Annotation> = [0.0, -40.0].iter().map(|dx| Annotation::new("u".into(), Level::Line, "p", Geometry::Box { x: 100.0 + dx, y: 50.0, w: 30.0, h: 200.0, rotation_deg: 0.0 }, "t", "now")).collect();
    assert!(assist::tilted_group_box(&up, 2.0).is_none());
    // characters running down and to the right: the line's box leans along them
    let chars: Vec<[f64; 4]> = (0..8).map(|i| { let (cx, cy) = (100.0 + i as f64 * 3.0, 50.0 + i as f64 * 30.0); [cx - 12.0, cy - 12.0, cx + 12.0, cy + 12.0] }).collect();
    let deg = crate::ai::line_tilt(&chars, true).expect("a clear slant");
    let pts: Vec<crate::geom::P> = chars.iter().flat_map(|c| [[c[0], c[1]], [c[2], c[1]], [c[2], c[3]], [c[0], c[3]]]).collect();
    let b = assist::oriented_box(&pts, deg, 1.0).unwrap();
    let upright = assist::oriented_box(&pts, 0.0, 1.0).unwrap();
    assert!(b.area() < upright.area() * 0.8, "the leaning box is tighter: {} vs {}", b.area(), upright.area());
    assert!(crate::ai::line_tilt(&[[0.0, 0.0, 10.0, 10.0], [0.0, 20.0, 10.0, 30.0], [0.0, 40.0, 10.0, 50.0]], true).is_none(), "a straight column is not slanted");
}

#[test]
fn a_region_can_outline_its_lines() {
    let (mut s, _d) = sample("outline");
    let page = &mut s.pages[0];
    let pid = page.page_id.clone();
    let mut region = Annotation::new("r".into(), Level::Region, &pid, Geometry::Box { x: 300.0, y: 300.0, w: 100.0, h: 200.0, rotation_deg: 0.0 }, "t", "now");
    region.parent = None;
    page.annotations.push(region.clone());
    // three columns of different lengths
    for (k, len) in [200.0, 120.0, 60.0].iter().enumerate() {
        let mut l = Annotation::new(format!("c{k}"), Level::Line, &pid, Geometry::Box { x: 370.0 - k as f64 * 35.0, y: 300.0, w: 28.0, h: *len, rotation_deg: 0.0 }, "t", "now");
        l.parent = Some("r".into());
        page.annotations.push(l);
    }
    let poly = assist::outline_lines(page, &region, 3.0).expect("a polygon");
    let Geometry::Polygon { points } = &poly else { panic!() };
    assert!(points.len() >= 6, "steps: {points:?}");
    for l in page.annotations.iter().filter(|a| a.parent.as_deref() == Some("r")) {
        for p in l.geometry.outline() {
            assert!(poly.contains(p, 0.6), "holds {} at {p:?}", l.id);
        }
    }
    assert!(!poly.contains([310.0, 490.0], 0.0), "the empty corner is left out");
    // equal columns: the box is as good
    for k in 0..3 {
        if let Some(l) = page.get_mut(&format!("c{k}")) {
            l.geometry = Geometry::Box { x: 370.0 - k as f64 * 35.0, y: 300.0, w: 28.0, h: 200.0, rotation_deg: 0.0 };
        }
    }
    assert!(assist::outline_lines(page, &region, 3.0).is_none());
}

#[test]
fn boxes_of_every_level_and_the_order_of_every_parent_are_reviewed_one_by_one() {
    let (s, _d) = sample("passes");
    let cfg = s.manifest.config.clone();
    let page = &s.pages[0];
    let wf = assist::Workflow::default();
    let steps = assist::page_steps(page, &cfg, &wf.order(), None, false, false);
    for (pass, level) in [(assist::Pass::Panels, Level::Panel), (assist::Pass::Containers, Level::Container)] {
        let items: Vec<&String> = steps.iter().filter(|i| i.pass == pass).filter_map(|i| i.annotation_id.as_ref()).collect();
        let n = page.annotations.iter().filter(|a| a.level == level).count();
        assert_eq!(items.len(), n, "{pass:?}: every box gets its own step");
        assert!(steps.iter().any(|i| i.pass == pass && i.annotation_id.is_none()), "after the page step for drawing and grouping");
    }
    let parents: Vec<&String> = steps.iter().filter(|i| i.pass == assist::Pass::ReadingOrder).filter_map(|i| i.annotation_id.as_ref()).collect();
    assert!(!parents.is_empty());
    for p in &parents {
        assert!(assist::ordered_children(page, &cfg, Some(p)).len() >= 2, "a parent with something to order");
    }
}

#[test]
fn shapes_turn_and_panels_take_shapes_out() {
    // turning a box changes its rotation; a quadrilateral turns around its centre
    let b = Geometry::Box { x: 0.0, y: 0.0, w: 20.0, h: 40.0, rotation_deg: 179.5 };
    assert!(matches!(assist::rotate_shape(&b, 1.0), Geometry::Box { rotation_deg, .. } if (rotation_deg + 179.5).abs() < 1e-9));
    let q = Geometry::Quad { points: [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]] };
    let Geometry::Quad { points } = assist::rotate_shape(&q, 90.0) else { panic!() };
    assert!((points[0][0] - 10.0).abs() < 0.01 && points[0][1].abs() < 0.01, "{points:?}");
    // an area minus a panel overlapping its right side: an L-free rectangle that stops at it
    let area = Geometry::Box { x: 0.0, y: 0.0, w: 400.0, h: 300.0, rotation_deg: 0.0 };
    let right = Geometry::Box { x: 300.0, y: -50.0, w: 200.0, h: 400.0, rotation_deg: 0.0 };
    let cut = assist::carve(&area, std::slice::from_ref(&right)).unwrap();
    let (lo, hi) = cut.bounds();
    assert!(lo[0].abs() < 1.5 && (hi[0] - 300.0).abs() < 1.5 && lo[1].abs() < 1.5 && (hi[1] - 300.0).abs() < 1.5, "{lo:?} {hi:?}");
    assert!(matches!(cut, Geometry::Box { .. }), "a rectangle stays a box: {cut:?}");
    // a panel in one corner: an L-shaped polygon with few corners
    let corner = Geometry::Box { x: 250.0, y: 200.0, w: 200.0, h: 200.0, rotation_deg: 0.0 };
    let l = assist::carve(&area, std::slice::from_ref(&corner)).unwrap();
    let Geometry::Polygon { points } = &l else { panic!("{l:?}") };
    assert!(points.len() <= 8, "straight edges stay straight: {points:?}");
    assert!(l.contains([100.0, 250.0], 0.0) && !l.contains([300.0, 250.0], 0.0));
    assert!((l.area() - (400.0 * 300.0 - 150.0 * 100.0)).abs() < 1500.0, "{}", l.area());
    // nothing overlapping: the area as it is; everything covered: nothing
    assert_eq!(assist::carve(&area, &[Geometry::Box { x: 900.0, y: 900.0, w: 5.0, h: 5.0, rotation_deg: 0.0 }]), Some(area.clone()));
    assert!(assist::carve(&area, &[Geometry::Box { x: -10.0, y: -10.0, w: 500.0, h: 400.0, rotation_deg: 0.0 }]).is_none());
}

#[test]
fn a_line_can_outline_its_character_boxes_and_char_passes_are_optional() {
    let (mut s, _d) = sample("outline-chars");
    let page = &mut s.pages[0];
    let pid = page.page_id.clone();
    let mut line = Annotation::new("L".into(), Level::Line, &pid, Geometry::Box { x: 100.0, y: 100.0, w: 40.0, h: 120.0, rotation_deg: 0.0 }, "t", "now");
    line.transcription = Some(Transcription { text: "あいう".into(), writing_mode: WritingMode::VerticalRl, ..Default::default() });
    page.annotations.push(line.clone());
    // a wide character between two narrow ones
    for (k, (x, w)) in [(110.0, 20.0), (100.0, 40.0), (112.0, 16.0)].iter().enumerate() {
        let mut c = Annotation::new(format!("c{k}"), Level::Char, &pid, Geometry::Box { x: *x, y: 100.0 + k as f64 * 40.0, w: *w, h: 40.0, rotation_deg: 0.0 }, "t", "now");
        c.parent = Some("L".into());
        page.annotations.push(c);
    }
    let poly = assist::outline_chars(page, &line, 1.0).expect("a polygon");
    assert!(poly.contains([120.0, 160.0], 0.0) && !poly.contains([102.0, 110.0], 0.0), "steps with the characters: {poly:?}");
    // the character passes are there, off unless chosen
    let wf = assist::Workflow::default();
    assert!(!wf.passes.contains(&assist::Pass::CharShapes) && !wf.passes.contains(&assist::Pass::MissingChars));
    let mut old = wf.clone();
    old.known = 14;
    old.upgrade();
    assert!(!old.passes.contains(&assist::Pass::CharShapes), "an older workflow does not switch them on");
    let mut on = wf.clone();
    on.passes.extend([assist::Pass::MissingChars, assist::Pass::CharShapes]);
    let cfg = s.manifest.config.clone();
    let steps = assist::page_steps(&s.pages[0], &cfg, &on.order(), None, false, false);
    assert!(steps.iter().any(|i| i.pass == assist::Pass::MissingChars && i.annotation_id.is_none()));
    let shapes = steps.iter().filter(|i| i.pass == assist::Pass::CharShapes).count();
    assert_eq!(shapes, s.pages[0].annotations.iter().filter(|a| a.level == Level::Char).count(), "every character box gets a step");
}

#[test]
fn lower_levels_take_on_what_was_set_on_their_parents() {
    let (mut s, _d) = sample("inherit");
    let page = &mut s.pages[0];
    let line_id = find(page, "いらっしゃいませ").id.clone();
    let region_id = {
        let line = page.get(&line_id).unwrap().clone();
        let mut r = Annotation::new("R".into(), Level::Region, &page.page_id, line.geometry.clone(), "t", "now");
        r.parent = line.parent.clone();
        r.transcription = Some(Transcription { text: String::new(), language: Some("en".into()), script: Some("Latn".into()), ..Default::default() });
        page.annotations.push(r);
        page.get_mut(&line_id).unwrap().parent = Some("R".into());
        "R".to_string()
    };
    let mut c = Annotation::new("C".into(), Level::Char, &page.page_id, page.get(&line_id).unwrap().geometry.clone(), "t", "now");
    c.parent = Some(line_id.clone());
    c.transcription = Some(Transcription { text: "い".into(), language: Some("ja".into()), ..Default::default() });
    page.annotations.push(c);
    page.get_mut(&line_id).unwrap().checks.clear();
    // not confirmed on the region yet: a default does not overwrite the lines
    assist::inherit(page, "you", "now");
    assert_eq!(page.get(&line_id).unwrap().transcription.as_ref().unwrap().language.as_deref(), Some("ja"));
    // confirmed on the region: its lines and their characters take it
    assist::set_check(page.get_mut(&region_id).unwrap(), "language", CheckState::Confirmed, "you", "now", "set by hand", false);
    assist::set_check(page.get_mut(&region_id).unwrap(), "script", CheckState::Confirmed, "you", "now", "set by hand", false);
    assist::inherit(page, "you", "now");
    let line = page.get(&line_id).unwrap();
    assert_eq!(line.transcription.as_ref().unwrap().script.as_deref(), Some("Latn"));
    assert!(line.checks["script"].source.starts_with(assist::INHERITED) && line.checks["script"].state == CheckState::Confirmed);
    let chars: Vec<&Annotation> = page.annotations.iter().filter(|c| c.parent.as_deref() == Some(line_id.as_str())).collect();
    assert!(!chars.is_empty() && chars.iter().all(|c| c.transcription.as_ref().unwrap().language.as_deref() == Some("en")), "down to the characters");
    // a line set by hand keeps its own value
    let l = page.get_mut(&line_id).unwrap();
    l.transcription.as_mut().unwrap().language = Some("ja".into());
    assist::set_check(l, "language", CheckState::Confirmed, "you", "now", "set by hand", false);
    assist::inherit(page, "you", "now");
    assert_eq!(page.get(&line_id).unwrap().transcription.as_ref().unwrap().language.as_deref(), Some("ja"));
}

#[test]
fn characters_are_suggested_their_lines_reading_and_lines_link_without_a_box() {
    let (mut s, _d) = sample("char-text");
    let page = &mut s.pages[0];
    let sign = find(page, "喫茶店").id.clone();
    let chars: Vec<String> = assist::chars_of(page, &sign).iter().map(|c| c.id.clone()).collect();
    assert_eq!(chars.len(), 3);
    let second = page.get(&chars[1]).unwrap().clone();
    assert_eq!(assist::char_text_from_line(page, &second).as_deref(), Some("茶"));
    // linking two lines as one text
    let a = find(page, "どうして").id.clone();
    let b = find(page, "いらっしゃいませ").id.clone();
    assert_eq!(assist::link_lines(page, &[b.clone(), a.clone()]), 1);
    let chain = assist::linked_text(page, &b);
    assert_eq!(chain.len(), 2);
    assert_eq!(chain, assist::linked_text(page, &a), "the same text from either end");
    assist::unlink_lines(page, &[a.clone()]);
    assert_eq!(assist::linked_text(page, &b).len(), 1);
}

#[test]
fn labels_go_into_the_box_that_holds_them_unless_a_person_chose() {
    let (mut s, _d) = sample("parents");
    let page = &mut s.pages[0];
    let pid = page.page_id.clone();
    // a region and three lines inside it with no parent (drawn before the region, or the
    // region was deleted and drawn again)
    page.annotations.push(Annotation::new("R".into(), Level::Region, &pid, Geometry::Box { x: 20.0, y: 1200.0, w: 200.0, h: 80.0, rotation_deg: 0.0 }, "t", "now"));
    for (k, x) in [30.0, 90.0, 150.0].iter().enumerate() {
        page.annotations.push(Annotation::new(format!("L{k}"), Level::Line, &pid, Geometry::Box { x: *x, y: 1210.0, w: 50.0, h: 60.0, rotation_deg: 0.0 }, "t", "now"));
    }
    // and one whose parent was deleted
    let mut d = Annotation::new("D".into(), Level::Line, &pid, Geometry::Box { x: 40.0, y: 1215.0, w: 10.0, h: 10.0, rotation_deg: 0.0 }, "t", "now");
    d.parent = Some("gone".into());
    page.annotations.push(d);
    assert!(assist::fix_parents(page) >= 4);
    for id in ["L0", "L1", "L2", "D"] {
        assert_eq!(page.get(id).unwrap().parent.as_deref(), Some("R"), "{id}");
    }
    // a parent chosen by hand stays, even outside
    let l = page.get_mut("L0").unwrap();
    l.parent = None;
    l.provenance.fields.insert("parent".into(), FieldState::Manual);
    assert_eq!(assist::fix_parents(page), 0);
    assert!(page.get("L0").unwrap().parent.is_none());
    // a free line confirmed to stand alone stays free; others are asked about it
    let mut free = Annotation::new("F".into(), Level::Line, &pid, Geometry::Box { x: 600.0, y: 1250.0, w: 40.0, h: 20.0, rotation_deg: 0.0 }, "t", "now");
    free.transcription = Some(Transcription { text: "x".into(), ..Default::default() });
    page.annotations.push(free);
    let cfg = s.manifest.config.clone();
    let page = &mut s.pages[0];
    assert!(assist::needs(page.get("F").unwrap(), page, &cfg).iter().any(|n| n.field == "parent"), "a free line is asked about");
    assist::set_check(page.get_mut("F").unwrap(), "parent", CheckState::Confirmed, "you", "now", "stands alone", false);
    assert!(!assist::needs(page.get("F").unwrap(), page, &cfg).iter().any(|n| n.field == "parent"));
    // resetting a review drops approvals and answers, keeps comments
    let a = page.get_mut("F").unwrap();
    a.review.state = ReviewState::HumanReviewed;
    a.review.notes.push(ReviewNote { kind: NoteKind::Comment, dimension: None, by: "you".into(), at: "now".into(), text: "hi".into(), resolved: None, resolution: String::new() });
    assist::reset_review(a);
    assert!(a.review.state == ReviewState::Draft && a.checks.is_empty() && a.review.notes.len() == 1);
}
