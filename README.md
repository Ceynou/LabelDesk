# LabelDesk — comic OCR annotation

LabelDesk is a desktop application for building **gold-standard OCR datasets from comics and
manga**. It draws and checks text at every level (panels, balloons, text regions, lines,
characters), records exact transcriptions, reading order, legibility and who verified what, and
keeps everything in plain, Git-friendly JSON files.

It runs fully offline. The intended way to work: **local models pre-annotate, you audit.** One
click runs them in order: panels, balloons, text regions and sound effects with their masks
(Hayai segmentation), lines, text and character boxes read from each text region
(manga-ocr-charspot v2, fitted to the ink), a **second reading** of every line by an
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
- **Lines that go together without a box**: Edit → **Link the selected lines as one text** links
  spread-out lines (a title over a cover) in reading order, drawn as a dotted path, with no region
  around them; Ctrl+G does this by itself when a region around them would cover other text. The
  text check reads linked lines as one text.
- **Split** (S) follows the writing direction: a horizontal-writing box splits into rows, a
  vertical one into columns (the right one first for right-to-left text).
- **Panel cut** (U): drag an area; it becomes a panel minus the panels it touches (and any boxes
  you had selected). With that panel selected, click another box to take it out too. Panels
  lying wholly inside the area stay (a panel can't have holes).
- **Regions that follow their lines**: grouping tilted lines (Ctrl+G) gives a box at the same
  tilt; charspot's lines that slant get a rotated box along their characters; a text region
  whose lines have different lengths offers **Outline its lines (polygon)**, a step per line.
- **Paint first, box after** (Mask tool, nothing selected): paint over a text with the brush,
  then **Make a box from it**: a label of the drawing level fitted to the painting, with the
  painting as its text-pixel mask.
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
hf download muscgab/manga-ocr-charspot-v2-base model.onnx config.json vocab.json   # or -small, -tiny, -nano
                                               # the main reader: lines, characters with boxes and scores (Apache-2.0)
                                               # (add model_fast.onnx for the faster file)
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
| manga-ocr-charspot v2 (base, small, tiny or nano; choose in the Models window) | `model.onnx`, or `model_fast.onnx` (about 1.5× faster on processors without VNNI, slightly less accurate on hard text; choose in the Models window) | not possible (decoding inside the graph); well under a second per region on a processor |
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
line; PP-OCR's language model (on/off, weight, beam width);
the text check's doubt thresholds. Each has a “Back to the defaults” button, and every run
records the values it used.

The text check model ships as safetensors only (each conversion writes `conversion.json`: sources with SHA-256, tools, outputs). Its converter (`convert/export_modernbert.py`)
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

All shortcuts are listed (and can be changed) in **Help → Keyboard shortcuts**: every action of
the menus is there, with a search field; ✕ leaves an action without a key, and a key used twice
is shown in orange. **Right-click** a label for what can be done with it (read it again, fit,
split into rows or columns, group, link, text type, level, shape, review, order from it…), the
empty page for the page (pre-annotate, review, order, mark complete, delete from the project),
and a page in the page list to open, review, pre-annotate, mark or delete it (with several pages
picked, on all of them). A deleted page's files are kept in `.labeldesk/removed/` in the project
folder.

**Project settings** (File → Project settings…) are split into sections with a search field
and a "Go to" row; **presets** save the settings on this computer and load them into any
project. The section "This computer" gathers your name, autosave, Review Mode options and the
buttons for shortcuts, the pipeline and the models.

**Picture levels** (Project settings): grey, black and white points, midtones and an optional
pure black-and-white threshold, applied to each picture before any model (and the magic wand)
reads it; the pictures themselves never change. The settings show a before/after preview, and
**Shift+L** (or right-click the page) shows the page as the models see it.

**Magic wand** (**J**): click inside a balloon and its outline (the light area closed by its
dark line, small gaps closed) becomes a polygon label, a balloon unless a panel or region is
the level chosen on the left. Project settings → Tools sets how light counts as inside and how
wide a gap is closed.

**Splitting**: S splits a box in two along its writing (rows for horizontal text, columns for
vertical); right-click → Split, or Edit → Split into…, makes 3, 4 or any number of rows or
columns. The cuts go to the thinnest ink near even spacing, the text is shared out in reading
order, and the parts are read one after the other.

**Panels of 4-koma pages**: Project settings → Reading order sets how panels are read: in rows
(usual pages), in columns (4-koma strips, right column first), or by distance. The page is cut
along clear gaps, rows first or columns first, then each part the other way, so a wide panel
above a block of strips is read first and the strips column by column. A single page can differ:
right-click the page (or a page in the list, or the Page tab) → **Panels read…**, which also
suggests that page's panel order again from the layout chosen.

**The pipeline** (AI → Pipeline…) can also run steps without a model on each page, in the order
you arrange them, right after the reading or at the end: group nearby lines into text regions,
fit every box to the ink, find ruby, propose character boxes, straighten nearly level boxes,
turn rectangular quadrilaterals into boxes, and outline regions or lines with polygons.

**Reading with the AI** is the same from every menu and key (Ctrl+Shift+R, the Flatten tab's
button): a text region without lines is read into lines and characters, a region with lines has
its lines read again, and a line is read again with its characters. Turned and distorted shapes
(quadrilaterals, turned boxes, or a flattening) are flattened along their own corners first, and
what is found is mapped back through the same perspective.

### Review passes

While reviewing, only the labels of the level in focus are drawn (reviewing lines: lines, and
the line's own characters; no panels, balloons or regions): tap **O** to show the others, or
hold it to peek. The reviewed box fills 70% of the view (Project settings, quick review:
20–95%); resizing a side from the keyboard zooms twice as close on that side. **Shift+T** (View
→ Text beside each line) draws each line's text next to it on the page, in blue, each character
level with its own glyph (from the character boxes, or cells proposed from the line), sized to
the gap so the next line stays visible.

Each box step can change the shape (box, quadrilateral, polygon) and its angle: the ±90°, ±1°
and ±0.1° buttons, an angle field, comma and period (1°; with Shift 0.1°), or the round handle on
the page, as outside Review Mode; the corner and side handles show too. Lines whose characters
differ in size offer **Outline its character boxes (polygon)**. Two optional passes check
character boxes: **Missing character boxes** (draw them) and **Character box shapes** (each box
one by one); switch them on in the review setup.

Text regions, balloons and panels are checked like lines: after the page step for drawing and
grouping, each box gets its own step, shown alone. The reading order is a sub-step of each
level: right after a level's boxes, the order inside each of its labels (the lines of each
region, the regions and lines of each balloon, the balloons of each panel; the panels after
them all), each shown with only that parent and its children. Click the children on the page in
reading order (the first click starts again at 1), or use Alt+↑/↓, Reverse, or Suggest; Enter
accepts. An order step only appears where there are at least two labels to put in order (text
read outside the order, like titles & publishing by default, doesn't count).

**What is asked, level by level** (Review setup → Advanced): for transcription, legibility, text
type, language, script, writing direction, reading order, partly hidden, mirrored, picture
quality, perspective and your confidence, tick the levels (panel, text container, text region,
line, word, character) where it is asked and whether it must be answered before approval; a
question with no level ticked is never asked (e.g. the script but not the language, or your
confidence for every character). These settings belong to the project.

**Your review setup**: in the setup (F6), the steps that run are listed in order: **+ Add a
step** brings in any other (missing line, text region, text container, panel or character
boxes, each character box's shape, character transcriptions, confidence…), ✕ takes one out,
↑ ↓ move them, and each step that visits labels can take every label, only those not approved
yet, or only AI proposals. A missing-box step
placed late sends what you draw there through the earlier steps it missed. Also choose when the
reading order is checked (right after each level, or all at the end of the page), what
may hold up "Right & next" (whether the default language and script count as answers, whether
values passed down must be confirmed one by one), how large the reviewed box is, and what each
level is asked. **Save this setup** under a name and pick it again later (saved on this
computer; the last one used stays chosen).

**Characters first**: a review can start from the characters: text regions, then their
character boxes (missing character boxes, each character box's shape and text), then the step
**Lines from the character boxes**, which makes each region's columns (or rows) of characters
into lines with their text in order; the line steps come after. The lines the model made and
nobody approved are replaced (their reading stays as an alternative when it differs); lines a
person approved keep their characters. To start without the model's lines at all, untick "keep
the lines charspot makes" in AI → Pipeline…: only its character boxes are kept, in their text
regions. The same is in the right-click menu of a region, Edit, and the pipeline.

**Only the level under review** is drawn (Review setup: "Show only the level being reviewed"):
a step about regions shows only regions (grouping lines into regions also shows the lines still
outside any region), a line step shows lines and that line's characters. O shows the others.

**Defaults**: with "Default language and script count as answers" on (the default), nobody
presses Y for them: every label, even one drawn by hand without text yet, gets them from the
page or the project, and only what you change differs. Off, each top label's default waits for
Y (or a change) before it can be approved.

**Legibility and confidence are yes/no**: "perfectly readable" or not, and if not, "partly
hidden by something" or not (the finer answers stay available but are never required). Every
label counts as **certain** unless you say otherwise: **U** marks the reviewed label as not
certain of what the step checks (the reading, the shape or the order) and back. The Confidence
pass is optional.

**Text regions** show a violet dashed outline when their lines have different lengths:
**Shift+O** turns the box into that polygon (lines with characters of different sizes too). A
slanted region or line is outlined along its slant, and ends a few pixels apart are lined up
(no tiny notches). Shift+O on a shape already outlined makes its outline again (after its lines
changed).

The optional **Character transcriptions** pass checks each character's text, with its
line's reading at that place one click away (**L** takes it; Enter takes it when the character is empty; a character that differs from its line is shown in red).

**What flows down**: project → page → panel → balloon → region → line → character. The project's
default language and script (or the page's own language, Page → Source) are given to the top
text labels already confirmed, so nobody presses Y for them; the labels inside take them on, and
a label's text type and confirmed writing direction flow down the same way. Anything set on a
label by hand stays: a region changed to English makes its lines and their characters English.
A script the text clearly contradicts is still reported.

**Which label is inside which**: a label goes into the smallest box of the level above that holds
its centre, kept up to date as you draw, move, delete or regroup (a line you draw inside a region
belongs to it). It is left alone when you chose its parent yourself, or when two boxes of the same
level could both hold it (then you choose). A line in no region and no balloon is asked once
whether it **stands alone** on purpose. In the side panel, **Structure → Inside** lists the
possible parents with their level, number, size and text (the one holding the label first, hover
one to outline it on the page); choosing one there applies to every selected label of that level.

**Reading order**: one sequence per parent, whatever the levels inside it (a page's panels and
free balloons, a panel's balloons, a balloon's regions and free lines, a region's lines);
characters keep their own order in their line. Numbers always run 1, 2, 3… with no repeats or
gaps: a new label gets a place in its parent's order, a label that moves to another parent
leaves the old order (which closes up), and a split part is read right after the part it came
from. Types read outside the order (titles & publishing, sound effects, in-world text by
default) leave out only their outermost label: the lines inside a title region are still read
in order. Projects saved by earlier versions are repaired this way when opened.

**Reading order tool** (O, or right-click a label → Order the labels beside this one): click a
label and the page shows only its parent and the labels beside it. Each click gives the next
number; the labels not clicked yet follow as they were, so the order is never left half done.
Click the last one again to take it back; finish one parent before another (a click on
something inside one of them counts as that label; Esc stops). In the side panel a label shows
"n of N in its balloon" with Earlier / Later (Alt+↑/↓) and "outside the order".

**Starting over**: Edit → **Reset the review of the selection** (or **…and what is inside**)
puts the selected labels back to unreviewed, keeping their notes.

**A complete page stays complete only while it is unchanged**: an edit outside Review Mode marks
the page as not complete and its changed labels as to be reviewed again, and a page with errors
can't be marked complete. **Review → AI proposals not yet accepted or rejected** lists every
proposal still open, on all pages.

**Moving the view**: the wheel zooms; **Shift+wheel** moves the view up and down, **Alt+wheel**
sideways.


| Pass | What you do |
|---|---|
| Line boxes | Check every line box; Shift/Ctrl+arrows grow/shrink a side, Alt+arrows move, Ctrl+T fits it to the ink (grow or shrink) |
| Missing line / text region / text container / panel / character boxes | Draw what is still missing at that level, wherever you put the step (new boxes then get the earlier steps they missed) |
| Re-read lines | Read all line boxes again with the AI model once their shapes are right |
| Transcriptions | Check each reading side by side, against the model, or blind |
| Character boxes of each line | One step per line: propose its character boxes, resize them (they stay proposals), accept them together |
| Each character box's shape (optional) | One step per character box: check its shape on its own |
| Text regions | Accept suggested groups or group the selection with Ctrl+G |
| Text containers / Panels | Check, draw, and group balloons, captions, signs and panels |
| Legibility / Text type | One answer per text region, passed on to its lines |
| Confidence (optional) | Mark what you are not certain of; everything else counts as certain |
| Approve each label | Whatever the other passes left open, then the label is approved (marked as reviewed by you: what counts as checked data for progress, releases and Git); labels with nothing open can be approved all at once |
| Reading order | A sub-step of each level (see above); a parent with fewer than two labels to order gets no step |

### Text types and attributes

Four broad types, so choosing is quick: **Story text** (dialogue, thoughts, narration, asides),
**Diegetic** (in-world text the characters could see: signs, screens, labels, book covers,
posters, packaging, writing in the background), **Sound effect**, **Titles & publishing**
(titles and logos, credits, publishing details, page numbers), and Other. More precision is a
tag, offered under the chosen type on each label (dialogue / thought / narration / aside; sign
/ screen / label / book / poster / packaging / background; title / credits / page number).
Diegetic text, sound effects, titles & publishing and furigana are read outside the reading
order (configurable). Older projects are updated from Project settings: each label gets the
broad type and keeps its old type as a tag.

Attributes are optional and configurable: handwritten, furigana, monospace (shown as “equal
width”: every character takes the same width, as on a typewriter or a digital display, so its
character boxes are proposed in equal cells), stylized, outlined, curved. Rotation and
mirroring belong to the orientation, not to attributes. Language and script are separate
answers: Japanese text can be all kana or all kanji; “from the text” sets the script each
label's own text shows.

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
