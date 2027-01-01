# AGENTS.md — working on LabelDesk

Guidance for people and coding agents changing this repository.

## Build, test, check

```sh
cargo build                                 # must succeed with no warnings
cargo test                                  # all tests must pass (about 30 s with the real models here)
cargo run -- --screenshot shots/review.png  # renders ~120 frames, saves a PNG, exits
```

- The screenshot run removes `WAYLAND_DISPLAY` so it renders through X11/XWayland without vsync;
  it works with the screen off.
- Tests create projects in the system temp folder; never point them at real data.
- Never start long-running servers; the app is a desktop program.

## Layout

| Path | What lives there |
|---|---|
| `src/main.rs` | command line (`[project]`, `--screenshot out.png`), window setup |
| `src/schema.rs` | the data format: annotations, pages, project config, `SCHEMA_VERSION`, defaults (text types, attributes) |
| `src/store.rs` | project folders: open/create/import (incl. JPEG XL), atomic saves, history, recovery, merge |
| `src/review.rs` | review rules: `on_edit` (what an edit invalidates), approvals, notes |
| `src/validate.rs` | validation rules (`RULES`), severities per project |
| `src/assist.rs` | assisted annotation: character proposals (incl. monospace and tate-chu-yoko), reading order, quick-review needs, review workflow passes (`Pass`, `Workflow`, `page_steps`), grouping, shape helpers, fitting boxes to the ink (`fit_to_ink`, `fit_label`), model confidence (`sureness`, `doubt`), taxonomy migration |
| `src/ai.rs`, `src/ocr.rs`, `src/ctc_lm.rs` | background OCR worker, PP-OCRv6 manga adapter, CTC + language-model decoder |
| `src/models.rs` | model capabilities (lines, reading, characters, regions, balloons, panels, masks, order) and known/planned models |
| `src/zoo.rs` | AnimeText, charspot v2 (muscgab/manga-ocr-charspot-v2-<size>, `ZooId::repo_for`), Hayai segmentation (M and L), BiRefNet text masks and the text check's options; per-model advanced settings (`Options::tune`): locating files in the HF cache, pre/post-processing, line grouping, instance masks, mask outlines |
| `src/textcheck.rs` | the optional text check (ModernBERT manga characters): the model card's normalization with each character's origin, its own ONNX Runtime session (int64 inputs), doubtful characters and suggestions |
| `src/hfget.rs` | downloading a model into the Hugging Face cache layout (blobs by SHA-256, snapshot links, `refs/main`) |
| `src/masks.rs` | instance mask buffers: brush, fill, lasso, flood fill, paste, crop, content-addressed PNGs |
| `src/wand.rs` | the magic wand: a balloon's polygon from one click (flood fill of the light area, gaps closed, outer edge traced and simplified) |
| `src/app/mask_edit.rs`, `src/app/model_masks.rs` | the Mask tool (text labels only, painted on a virtual picture of the label alone), its floating bar and the Mask tab; page models in the background: Hayai M or L proposing the chosen classes, BiRefNet's text masks on a picture of the text boxes alone (`zoo::text_only`) |
| `src/engine.rs`, `src/ncnn.rs` | one `Engine` over ONNX Runtime or ncnn (Vulkan GPU / CPU); ncnn's C API loaded at run time |
| `src/runtime.rs` | data folder, pinned official downloads (ONNX Runtime, ncnn, pnnx) with SHA-256, probing libraries in a child process, cached file hashes |
| `src/convert.rs`, `convert/export_birefnet.py`, `convert/export_modernbert.py` | conversions: PyTorch → ONNX in the chosen Python venv, ONNX → ncnn with pnnx; `conversion.json` records |
| `src/app/models_window.rs` | the Models window |
| `src/app/pipeline.rs` | pre-annotation as the person chose it (`Steps`: which model finds panels, balloons, text regions, sound effects; which steps run; the Pipeline window): layout (Hayai, no masks) → text regions (AnimeText) → reading (charspot on each text region) → second reading (PP-OCR) → reading order → text check (optional), page by page, each step waiting for the previous; the texts the text check gets; the AI region tool |
| `src/app/paint_first.rs` | painting a free mask with the Mask tool, then making a label from it |
| `src/app/sheet.rs` | the transcription sheet: every line of a page with its crop, agreement of the two readers, confirming many lines in one step |
| `src/zoo_tests.rs` | proposals from the added models; real models on the sample page when installed |
| `src/git.rs` | committing reviewed pages (only that page's files) |
| `src/export.rs` | releases (native, JSONL, COCO, crops) and imports |
| `src/docs.rs` | `FORMAT.md` and JSON Schemas written into projects |
| `src/app.rs` | the `App` state, settings, shortcuts (`ACTIONS`), undo/redo, frame layout |
| `src/app/canvas.rs` | drawing, hit testing, handles, transforms, level of detail |
| `src/app/review_mode.rs` | Review Mode logic: sessions, steps, answers, keys |
| `src/app/review_cards.rs` | Review Mode screens: setup, pass bar, one card per pass |
| `src/app/find.rs` | multi-criteria search, bulk edits, hide, problems, re-read, Git menu |
| `src/app/inspector.rs`, `panels.rs`, `batch.rs`, `dialogs.rs` | side panels, menus, batch tools, dialogs |
| `src/app/tests.rs`, `src/assist_tests.rs`, `src/acceptance.rs` | interface tests (simulated input), assisted-annotation and acceptance tests |

## Rules that keep the data trustworthy

- **Proposals are never ground truth.** Anything from a model or a heuristic carries
  `provenance.origin` `ai`/`heuristic` and review state `ai_proposed` until a person accepts it.
  Resizing a proposal keeps it a proposal.
- **Every change ends in `assist::tidy`** (called by `App::commit` / `op` / `op_on`, AI results
  and on opening a project): parents by containment, whole reading sequences (one per parent,
  1..n), defaults flowing down. Code that adds or moves labels should not number them itself;
  `assist::insert_after` places a label right after another.
- **Edits go through `review::on_edit`** (via `App::commit` / `App::op` / `App::op_on`), which bumps
  the revision, records field states and invalidates approvals. Do not mutate pages outside
  these paths in the UI.
- **One undo step per operation.** Use `App::op` for the current page and `App::op_on` for others.
- **Deterministic files.** Serialize with `schema::to_json`; keep new fields
  `#[serde(default, skip_serializing_if = ...)]` so older files load and diffs stay small.
  Bump `SCHEMA_VERSION` (minor for additions) and document the field in `docs.rs`
  (`FORMAT_MD` and the schema) in the same change.
- **Grapheme clusters, not chars**, for every text offset.
- **Git**: the app commits a page only when its review is complete, and only that page's files.

## Adding things

- **A shortcut**: add it to `ACTIONS` in `app.rs` (it then appears in the shortcut editor). For
  a menu action, also list it in `RUN_ACTIONS` and handle it in `App::run_action`: its key then
  works everywhere and menus show it with `App::action_item`. Otherwise check it with
  `App::shortcut`. Longer combinations must be checked before shorter ones
  (Ctrl+Shift+R before Ctrl+R).
- **A review pass**: add a `Pass` variant (name, hint, `per_page`, `edits_shapes`), its items in
  `assist::pass_items` / done test in `pass_checked`, its Enter behaviour in
  `App::review_confirm`, and its card in `review_cards.rs`.
- **A model**: add a `ZooId` (repo, files in `zoo::locate`, capabilities, whether ncnn can run
  it), an adapter over `engine::Engine` in `zoo.rs`, a `JobKind` handled in `ai::run_zoo`, and
  a menu entry. Its output is an inference run whose predictions carry `level`, `class`,
  `polygon` and `parent`/`parent_id`; `ai::apply_run` turns them into proposals. PP-OCR keeps
  its own `ocr::OcrAdapter` path and per-project pin.
- **Never link ONNX Runtime at build time.** `ort` uses `load-dynamic`: a prebuilt library
  compiled for AVX stops the process before `main` on older processors. Libraries are probed in
  a child process (`--probe-runtime`) before loading. Try models with
  `cargo run -- --try-model animetext picture.png [onnx|ncnn-gpu|ncnn-cpu]`; point
  `LABELDESK_DATA_DIR` at `target/ld-data` to keep test installs out of the real data folder.
- **A validation rule**: add it to `validate::RULES` with a default severity and a test.
- **A model in pre-annotation**: add it to the choices of the jobs it can do (`Find::choices`,
  or a step in `Steps`), work out in `App::pipeline_plan` whether it runs, and start it in
  `App::pipeline_step`; return `true` when the step started background work so the next step
  waits. Its thresholds go in `zoo::Tuning` with a row in the Models window's advanced
  settings, and into its run's `config`. A reader that can read single lines also
  works for `JobKind::SecondReading` (`config.task` = `second reading`, one prediction per line
  with `annotation_id`); `assist::second_reading` finds it for the audit. A checker that only
  reads text works like `JobKind::TextCheck` (`config.task` = `text check`, the checked text in
  each prediction, details in `config`); `assist::text_check` returns it only while the line
  still has that text.

## Style

- Rust 2024, egui/eframe 0.37 (`App::ui`, `Panel::…show(ui, …)`, `ui.close()`).
- Comments explain *why*, briefly; user-facing text is plain language for non-programmers.
- Commit messages: imperative summary line, then details; end with the co-author line used in
  this repository's history.
