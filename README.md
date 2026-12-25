# LabelDesk — comic OCR annotation

LabelDesk is a desktop application for building **gold-standard OCR datasets from comics and
manga**. It draws and checks text at every level (panels, balloons, text regions, lines,
characters), records exact transcriptions, reading order, legibility and who verified what, and
keeps everything in plain, Git-friendly JSON files.

It runs fully offline. The intended way to work: **local models pre-annotate, you audit.** One
click runs them in order: panels, balloons, text regions and sound effects with their masks
(Hayai segmentation), lines, text and character boxes read from each text region
(manga-ocr-charspot-base, fitted to the ink), a **second reading** of every line by an
independent, less accurate model (PP-OCRv6 manga), and the reading order. You then audit, the
least sure lines first:
the **transcription sheet** shows every line of a page at once, picture beside text, with the
lines both models read the same way already ticked and the ones they read differently flagged,
so most of a page is confirmed in one look; Review Mode goes through the rest step by step.
Every proposal stays a proposal until a person accepts it. Models run on the processor with
ONNX Runtime, or on any graphics card with a Vulkan driver through ncnn.

![Review Mode](shots/review.png)

## Features

- **Drawing**: rotatable boxes, quadrilaterals, polygons; resize from any edge or corner;
  Ctrl+drag a corner to distort, Ctrl+Shift+drag to skew, Ctrl+Alt+drag for perspective
  (handy to flatten slanted text); keyboard resizing (Shift/Ctrl/Alt + arrows in Review Mode).
- **Hierarchy**: page → panel → container (balloon, caption, sign) → text region → line → word
  → character. Ctrl+G groups the selected labels into a new parent of the next coarser level.
- **Fit to the text** (Ctrl+T, Edit → Fit to the text, or the green suggestion on the page):
  grows a box over strokes it cuts off (a character clipped by a few pixels, a dakuten left
  outside) or shrinks it to its strokes, keeping its angle. Each connected stroke that lies
  mostly in the box belongs to it, small strokes right beside a character are added, and
  balloon outlines, panel borders, furigana beside the line and the neighbours' strokes stay
  out. **Fit every line and character box of this page** does them all in one undo step (boxes
  a person approved are left alone); boxes the models propose are fitted as they arrive (a
  pre-annotation step you can switch off).
- **Character boxes**: proposed from the transcription and the line's shape (including
  perspective), sized cell by cell; monospaced lines get equal cells; two- or three-digit
  numbers in vertical Japanese share one cell, split side by side.
- **Review Mode** (F6): a per-page, multi-pass workflow you configure — line boxes, missing
  boxes, re-reading with AI, transcriptions, character boxes, text regions, containers, panels,
  legibility, text type, confidence, everything else, and finally reading order. Comments and
  tags on any label. Resumes where you left off.
- **Quick answers first, details later**: legibility and confidence take a two-way answer
  (perfectly readable / not perfectly readable, certain / uncertain) that you refine later.
- **Find** (Ctrl+F): combine any criteria (text, level, type, attribute, tag, state, problems,
  legibility, uncertainty, origin, models differ, text check doubts, model sure below a score…),
  then select, hide, review or edit the results in bulk.
  Ctrl+click pages in the page list for bulk page actions.
- **Instance masks** come last, once everything else is annotated, and only for the text:
  lines, words, and text regions without lines (balloons and panels get none). The **Mask tool**
  (W) paints one text label's mask on a virtual picture of that label alone: everything outside
  its shape is hidden, other labels are not drawn, and nothing outside the shape is kept in its
  mask. Brush (B), eraser (E), fill a letter in one click (G), lasso (L) and box (M); right-drag
  or Alt removes, [ ] change the brush size, 1–3 pick the kind of mask (text pixels, what covers
  the text, text area). A floating bar shows the label, the tools and **Masks are right, next**
  (Enter); N / Shift+N walk through the labels. The Mask tab lists the page's text labels by mask
  state (to check, no mask, done) and makes masks in bulk (this page, the selection or every
  page) with **BiRefNet** (muscgab/manga-text-mask-birefnet, glyph): it looks at a picture of the
  page that keeps only the text boxes (everything else white), one text label's crop at a time,
  and each label keeps the letters inside its own shape. Or from the picture, without a model. The last review pass, Masks,
  goes through every text label with the same tools.
- **Focus**: H hides the selection (Shift+H shows it again); View → Highlight problems outlines
  labels with validation problems; F8 jumps to the next one.
- **Pre-annotation** (AI pre-annotate button, Ctrl+R, or AI → Pre-annotate every page not done
  yet) runs a pipeline you choose, page by page, in the background. **AI → Pipeline…** (or ⚙
  next to the button) sets which model finds each kind of label — panels, balloons, text
  regions and sound effects separately (Hayai M for all four by default; Hayai L can do any of
  them instead, AnimeText the text regions; any can be switched off, e.g. Hayai for panels only) — and
  which steps follow: charspot reading each text region's crop (lines inferred from the
  character boxes and their reading order, their text and one box per character with a
  score), fitting the boxes to the ink, a second reading by PP-OCR, the reading order, and the
  optional text check. Each row says whether its model is ready here. PP-OCR, less accurate,
  never writes the text: its reading is only compared and offered. No masks are made here. The
  top bar shows the progress and a Stop button.
- **Second readings**: each line is read by two independent models. Where they agree, a green
  “reads the same” shows in Review Mode and on the sheet; where they differ, the other reading
  is shown (and kept as an alternative) and is one click from replacing the text. Find has
  “models agree / models differ”. Full- and half-width punctuation and spacing don't count as a
  difference.
- **Model confidence**: charspot gives every character a score. Characters it was unsure of
  (below 70%) are marked in orange on the sheet and in Review Mode; a line starts ticked only
  when both readers agree, the text check has no doubt and its least sure character is at least
  85%. The sheet and Review Mode's transcription pass show the **least sure lines first** (the
  readers differ, then text check doubts, then unsure characters, then by score), so the lines
  most likely to be wrong are fixed first; Find has “model unsure” with a score slider. A
  character a person retyped no longer counts as the model's.
- **Text check** (optional; AI → Check the text of this page / every page, “Check the text” on
  the sheet, or switch it on as the last pre-annotation step): a character-level language model
  trained on manga and novel dialogue (muscgab/modernbert-large-japanese-manga-char) reads each
  balloon's lines together and points out characters that look wrong in their sentence, such as
  ソ read as ン, ゃ as や or ー as 一, with what it would put there. It never sees the picture
  and changes nothing: doubted characters are marked in red on the sheet and in Review Mode with
  a “Use …” button, a doubted line never starts ticked, and Find has “text check doubts”. It
  only judges letters (not punctuation) and only Japanese lines; editing a line makes its check
  out of date until the next check.
- **Transcription sheet** (F7, Review → Transcription sheet…): every line of the page at once,
  crop beside text (columns for vertical text). Lines both models agree on start ticked; untick
  what is wrong, type a correction (that ticks it) or click the other reading, then **Confirm the
  ticked transcriptions** in one step (recorded as checked on the sheet, one undo step). Filters:
  to check, models differ, model unsure, text check doubts, models agree, all; least sure first
  (or reading order). Click a crop to open the line on the page.
- **AI, one model at a time** (AI → Run one model): text blocks, layout, text masks, Hayai masks,
  reading regions into lines and characters, characters of selected lines (Ctrl+Shift+K); the AI
  region tool (drag around text: it becomes a text region that charspot reads), read the
  selection again (Ctrl+Shift+R). Every run records the exact model files with
  their SHA-256 and what ran them.
- **Models window** (AI → Models…): installs the runtimes, chooses where each model runs
  (processor or graphics card), converts PyTorch-only models to ONNX and any model to ncnn.
- **Version control**: a page is committed to Git once its review is complete; unfinished pages
  stay as uncommitted changes.
- **Releases**: reproducible dataset exports (native JSON, JSONL, COCO, flattened crops) with
  checksums and train/validation/test splits.
- Pictures: PNG, JPEG, WebP, BMP, TIFF and **JPEG XL**.

## Installation

LabelDesk is written in Rust and builds into a single program.

### 1. Install Rust

Install Rust 1.85 or newer (edition 2024) from <https://rustup.rs>:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

### 2. System libraries

- **Linux**: a C compiler, `pkg-config`, and the usual desktop libraries for OpenGL, X11 or
  Wayland and file dialogs. On Debian/Ubuntu:
  ```sh
  sudo apt install build-essential pkg-config libgl1-mesa-dev libx11-dev libxcursor-dev \
       libxrandr-dev libxi-dev libxkbcommon-dev libwayland-dev libgtk-3-dev
  ```
  On Arch: `sudo pacman -S base-devel gtk3 libxkbcommon wayland`.
- **macOS**: Xcode command line tools (`xcode-select --install`).
- **Windows**: Visual Studio Build Tools with the C++ workload.
- **Git** (optional) to keep track of reviewed pages.

### 3. Build and run

```sh
git clone <this repository>
cd labeldesk
cargo build --release
./target/release/labeldesk                 # opens the welcome screen
./target/release/labeldesk path/to/project  # opens a project folder
```

The first build downloads the Rust dependencies (`cargo build --offline` works once they are
cached). No AI runtime is built in: the app starts the same on every processor.

### 4. AI models (optional)

Models are read from the Hugging Face cache (`~/.cache/huggingface/hub`, or
`$HF_HOME`/`$HF_HUB_CACHE`); nothing is downloaded behind your back. Download the ones you want:

```sh
pip install -U huggingface_hub
hf download Kellenok/PP-OCRv6_manga            # the second reader (v0.2 or newer)
hf download deepghs/AnimeText_yolo             # text blocks
hf download muscgab/manga-ocr-charspot-base model.onnx config.json vocab.json
                                               # the main reader: lines, characters with boxes and scores (Apache-2.0)
                                               # (add model_fast.onnx for the faster file)
hf download mayocream/koharu-text-sam-ts-l     # text masks
hf download JustANormalTinkerer/hayai-yolo26m-segmentation-better
                                               # panels, balloons, text regions, sound effects (Hayai M)
hf download JustANormalTinkerer/hayai-yolo26l-segmentation
                                               # the same, larger (Hayai L, optional)
hf download muscgab/manga-text-mask-birefnet manga-text-mask-birefnet-glyph.safetensors config.json modeling.py
                                               # text masks (BiRefNet; DINOv3 licence)
hf download muscgab/modernbert-large-japanese-manga-char model.safetensors config.json vocab.txt rtd_head.safetensors
                                               # optional text check (850 MB, Apache-2.0)
```

Or press **Download** next to a missing model in **AI → Models…** (or run
`labeldesk --download <repo> [file…]`): files go into the same cache, each checked against the
SHA-256 Hugging Face lists for it.

Then open **AI → Models…**:

![Models window](shots/models.png)

| Program | What for | Install |
|---|---|---|
| ONNX Runtime 1.31.1 | runs models on the processor | button (Microsoft's official build, 11 MB, SHA-256 checked) |
| ncnn 20261020 | runs converted models on the graphics card (Vulkan) | button (Tencent's official build, 10 MB) |
| pnnx 20261020 | converts ONNX models to ncnn | installed when you first convert |

The official ONNX Runtime runs on processors without AVX too (copies built for newer processors
are tested in a separate process first and refused instead of stopping the app).

| Model | Runs from | Graphics card |
|---|---|---|
| PP-OCRv6 manga (second reader) | its ONNX files | — |
| AnimeText YOLO (n/s/m/l/x) | its ONNX files | convert to ncnn |
| manga-ocr-charspot-base | `model.onnx` (177 MB), or `model_fast.onnx` (about 1.5× faster on processors without VNNI, slightly less accurate on hard text; choose in the Models window) | not possible (decoding inside the graph); well under a second per region on a processor |
| Koharu text masks | **Convert to ONNX** first | then convert to ncnn |
| Hayai segmentation (YOLO26m) | its ONNX file (95 MB), about 2–3 s per page on a processor | convert to ncnn |
| Hayai segmentation (YOLO26l) | its ONNX file, about 3 s per page on a processor | convert to ncnn |
| Text masks (BiRefNet, glyph) | **Convert to ONNX** first (under a minute, 380 MB); about a second per text label on a processor | — |
| Text check (ModernBERT manga characters) | **Convert to ONNX** first (about 1.5 minutes, 1.8 GB); then 0.2–1.5 s per balloon on a processor | not needed (it reads text, not pictures) |

Hayai segmentation looks at the whole page (letterboxed to 1024×1024) and returns every panel,
balloon, text block and sound effect. In the pipeline it proposes the kinds of label it is
chosen for. Two sizes: **M** (yolo26m-segmentation-better, trained on 24k real and synthetic
pages) and **L** (yolo26l-segmentation, 28M parameters, trained on Manga109-s). Their model
cards measure them on different test pages, so their numbers can't be compared directly: L's
boxes score 0.846 mAP50-95 on its own test, M's 0.832 on its own. On the drawn sample page M
found all three panels and L missed one, but it also took a sign for a balloon where L didn't;
try both on a few of your pages (the Pipeline window lets you pick per kind of label). Licences:
AGPL-3.0 (L) and "other", exported with Ultralytics (AGPL-3.0) (M): check them before using
either commercially.

**BiRefNet text masks** come last: the instance masks of text labels. The page is first turned
into a picture that keeps only the text boxes (every region, line, word and character) and is
white elsewhere; each text label's crop of it goes to the model at its own resolution, cut into
overlapping 384×384 pieces; the label keeps the letters inside its own shape (role `ink`). All
of it is a proposal, one undo step per page; masks a person drew, checked or declined are never
replaced. Its converter (`convert/export_birefnet.py`) builds the network with the model's own
`modeling.py` and needs only PyTorch; one step the ONNX exporter can't write (cutting the
picture into patches) is replaced by an equal convolution, checked against the original before
exporting. Its licence is the DINOv3 licence (in the repository).

**Advanced settings** (under each model in AI → Models…): AnimeText's score threshold and
overlap (IoU) for merging boxes; Hayai's score threshold, one per class if you like (panels,
balloons, text, sound effects), overlap, mask threshold and most instances per page;
charspot's least character score and how far sideways a character must jump to start a new
line; PP-OCR's language model (on/off, weight, beam width); the text masks' pixel threshold;
the text check's doubt thresholds. Each has a “Back to the defaults” button, and every run
records the values it used.

The Koharu text mask model ships as PyTorch weights only. **Convert to ONNX** needs Python
3.10+ once: LabelDesk uses the Python environment set in the Models window (PyTorch processor
build and Hi-SAM's code at a fixed commit, about 1 GB on disk) and runs
`convert/export_koharu.py`, which computes attention in slices so the exported model needs a
fraction of the memory. Each conversion writes `conversion.json` (sources with SHA-256, tools,
outputs) next to its result.

The text check model also ships as safetensors only. Its converter (`convert/export_modernbert.py`)
writes the network out in plain PyTorch, so it needs only PyTorch, safetensors and onnx in the
chosen Python environment (no `transformers`); when `transformers` is there it compares the two
(they agree to within 0.00001), and it checks the ONNX file with ONNX Runtime when that is
installed in the environment. The model card says its replaced-token head was not evaluated on
its own, so LabelDesk uses it only to choose which characters to look at; the doubts come from
hiding each of those characters and asking the model what belongs there.

Data folder: `~/.local/share/labeldesk` (Linux), `%LOCALAPPDATA%\LabelDesk` (Windows),
`~/Library/Application Support/LabelDesk` (macOS), or `$LABELDESK_DATA_DIR`.

From the command line: `labeldesk --install onnxruntime|ncnn|pnnx`,
`labeldesk --download <repo> [file…]`,
`labeldesk --convert animetext|textmask|hayai|hayai-l|birefnet|textcheck [onnx|ncnn]`,
`labeldesk --try-model animetext|charspot|textmask|hayai|hayai-l|birefnet picture.png [onnx|ncnn-gpu|ncnn-cpu]`,
`labeldesk --check-text <line> [line…]` (the text check on the lines of one text).

The PP-OCR version a project uses is pinned in its settings (Project settings → AI → Second
reader version: the only model a project pins, so its second readings stay comparable); newer cached versions are offered
but not switched to on their own. When the pinned copy has left the cache (for example after
the repository was re-uploaded), the cached copy of the same version is used instead (else the
newest), the project's pin follows, and a message says so; each run records which one read.

## Using it

1. **File → New project…** (or open the sample project from the welcome screen), then
   **Import…** pictures. Each picture becomes a page.
2. Choose what the models do in **AI → Pipeline…** (once), then **AI pre-annotate** (this page)
   or **AI on all pages**: the local models propose everything in the background while you
   work.
3. Press **F7** for the transcription sheet: check the ticked lines against their pictures, fix
   or untick the rest, confirm. Repeat page by page (◀ ▶ in the sheet). With the text check
   model converted, press **Check the text** first: its doubts are marked in red.
4. Draw and correct labels (V select, B box, Q quadrilateral, P polygon, 1–6 choose the level).
5. Press **F6** for Review Mode: choose the passes and the pages, press Enter. Enter confirms a
   step and moves on, ↓/↑ skip and go back, PgDn jumps to the next pass, Esc leaves (and you
   resume later where you stopped).
6. Once everything else is annotated, the masks: the Masks review pass (or the Mask tab) goes
   through every text label on a picture of that label alone.
7. **Review → Track this project with Git** to commit each page when its review is complete.
8. **File → Create dataset release…** to export a dataset.

All shortcuts are listed (and can be changed) in **Help → Keyboard shortcuts**.

### Review passes

| Pass | What you do |
|---|---|
| Line boxes | Check every line box; Shift/Ctrl+arrows grow/shrink a side, Alt+arrows move, Ctrl+T fits it to the ink (grow or shrink) |
| Missing boxes | Draw lines that are still missing — now, or at the end of the page (new boxes then get the passes they missed) |
| Re-read lines | Read all line boxes again with the AI model once their shapes are right |
| Transcriptions | Check each reading side by side, against the model, or blind |
| Character boxes | Propose, resize (stays a proposal) and accept the boxes of each line |
| Text regions | Accept suggested groups or group the selection with Ctrl+G |
| Text containers / Panels | Check, draw, and group balloons, captions, signs and panels |
| Legibility / Text type | One answer per text region, passed on to its lines |
| Confidence | Certain or uncertain, per line |
| Everything else | The remaining required fields, then approve |
| Reading order | Suggested inside each parent among labels of the same level; fix with Alt+↑/↓ |

### Text types and attributes

Types: Dialogue, Thought, Narration, Signage, **Secondary text** (meant to be read but not story
text: screens, notes, labels), **Background text** (part of the drawing), Sound effect, Title,
Credits, Page number, Other. Background text, sound effects, page numbers and furigana are read
outside the reading order (configurable).

Attributes are optional and configurable: handwritten, furigana, monospace, stylized, outlined,
curved. Rotation and mirroring belong to the orientation, not to attributes.

## Ruby (furigana) boxes

Once every line box of a text region is drawn, **Find ruby beside the lines** (Annotation tab of
the region, Edit menu for the whole page, or the Text regions review pass) looks at the ink left
in the region outside the line boxes. Pieces that are small next to the lines' characters and sit
right beside one line (to its side in vertical text, above or below in horizontal text) are
grouped into runs. A piece between two lines goes to the line it is the usual ruby of (right of a
vertical column, above a horizontal line) unless it is clearly nearer the other; two runs side by
side in the same row are one ruby split between two lines and are merged. Ruby runs the way its
line does: beside a vertical line a run must be a column, never a wide row, and its box is written
vertically. Each run becomes a furigana box linked to its line (`furigana_of`), without a reading
order, as a proposal to type, adjust and accept.

## Data format

A project is a folder:

```text
project.json                 configuration, review policy, page list
annotations/<page-id>.json   one annotation file per page
history/<page-id>.jsonl      append-only change log
images/                      the imported pictures (never modified)
schema/  FORMAT.md           JSON Schemas and the format description
releases/                    dataset exports
.labeldesk/                  local state (recovery copies, review sessions) — not versioned
```

The full description is in [docs/FORMAT.md](docs/FORMAT.md) (also written into every project).

## Development

```sh
cargo test                                  # unit, acceptance and interface tests
cargo run -- --screenshot shots/review.png  # draw ~120 frames, save a picture, exit
```

See [AGENTS.md](AGENTS.md) for the code layout and conventions.

## License

Not yet chosen; all rights reserved by the author until a license file is added.
