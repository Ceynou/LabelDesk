//! Text check with a character-level masked language model
//! (muscgab/modernbert-large-japanese-manga-char, trained on manga and novel dialogue).
//!
//! The model never sees the picture: it only judges whether each character of a transcription is
//! plausible in its context (the other lines of the same text region, in reading order). One
//! unhidden pass over the whole text gives every character the score of the model's
//! replaced-token head and the model's own guess at that place. The characters that look
//! suspect, and those just before punctuation or at the end of the text (where that pass is
//! blind: a misread last character passes it), are then hidden in turn ([MASK]) to measure how
//! likely the transcribed character is there and what the model would put instead. A character
//! is doubtful when it is very unlikely and another letter is far likelier.
//!
//! The answer is a list of doubtful characters with a suggestion each. Nothing is changed: the
//! audit shows them, and a person decides.

use std::collections::HashMap;
use std::path::Path;

use ort::session::Session;
use ort::value::Tensor as OrtTensor;
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

use crate::engine::Backend;
use crate::ocr::ModelRef;
use crate::zoo::{self, ZooId};

/// Positions the model was trained on, including [CLS] and [SEP].
pub const MAX_POSITIONS: usize = 256;
/// A character is hidden and looked at when the replaced-token head gives it at least this ...
pub const RTD_LOOK: f64 = 0.2;
/// ... or when, unhidden, the model gives it less than this.
pub const KEEP_LOOK: f64 = 0.9;
/// Doubtful when, hidden, the model gives the transcribed character less than this ...
pub const DOUBT_BELOW: f64 = 0.01;
/// ... and the suggestion is at least this many times as likely.
pub const SUGGEST_RATIO: f64 = 20.0;
/// At most this many characters of one text are hidden in turn (the most suspect first).
const MAX_LOOKS: usize = 48;
/// Context kept on each side of a hidden character.
const WINDOW: usize = 32;
const BATCH: usize = 16;

/// One normalized character of the checked text and where it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct NChar {
    pub ch: String,
    /// (line, grapheme of that line's text) it stands for; `None` for a space put between lines.
    pub from: Option<(usize, usize)>,
    /// The original grapheme became exactly this one character (a suggestion can replace it).
    pub one_to_one: bool,
}

fn points(c: char) -> Option<usize> {
    match c {
        '.' | '．' | '・' | '･' | '·' => Some(1),
        '…' | '⋯' => Some(3),
        '‥' => Some(2),
        _ => None,
    }
}

/// The model card's normalization of one grapheme (NFC; NFKC only for full-width ASCII and
/// half-width katakana; a few symbols spelled out).
pub fn normalize_grapheme(g: &str) -> String {
    let mut c = g.chars();
    let (first, single) = (c.next().unwrap_or(' '), c.next().is_none());
    let mapped: Option<&str> = match first {
        '￥' => Some("¥"),
        '‼' => Some("!!"),
        '⁉' => Some("!?"),
        '⁈' => Some("?!"),
        '℃' => Some("°C"),
        'Ⅰ' => Some("I"),
        'Ⅱ' => Some("II"),
        'Ⅲ' => Some("III"),
        'Ⅳ' => Some("IV"),
        'Ⅴ' => Some("V"),
        'Ⅵ' => Some("VI"),
        'Ⅶ' => Some("VII"),
        'Ⅷ' => Some("VIII"),
        'Ⅸ' => Some("IX"),
        'Ⅹ' => Some("X"),
        '㈱' => Some("(株)"),
        '㎏' => Some("kg"),
        '㎜' => Some("mm"),
        '㎝' => Some("cm"),
        '㎞' => Some("km"),
        '㏄' => Some("cc"),
        '～' | '〰' => Some("〜"),
        'ｰ' => Some("ー"),
        '·' => Some("・"),
        '◯' => Some("○"),
        '―' => Some("—"),
        '−' | '‐' | '‑' => Some("-"),
        _ => None,
    };
    if let Some(m) = mapped.filter(|_| single) {
        return m.to_string();
    }
    let u = first as u32;
    if (0xFF01..=0xFF5E).contains(&u) || (0xFF61..=0xFF9F).contains(&u) {
        return g.nfkc().collect();
    }
    g.nfc().collect()
}

/// Normalize the lines of one text as the model expects, keeping where each character came from.
/// Lines are joined directly (Japanese) or with one space (when both sides are Latin).
pub fn normalize(lines: &[&str]) -> Vec<NChar> {
    // characters before the run rules, with their origin
    let mut raw: Vec<NChar> = Vec::new();
    for (li, line) in lines.iter().enumerate() {
        let gs: Vec<&str> = line.graphemes(true).collect();
        if li > 0 && !raw.is_empty() {
            let prev_latin = raw.last().is_some_and(|c| c.ch.chars().all(|x| x.is_ascii_alphanumeric()));
            let next_latin = gs.iter().find(|g| !g.trim().is_empty()).is_some_and(|g| g.chars().all(|x| x.is_ascii_alphanumeric()));
            if prev_latin && next_latin {
                raw.push(NChar { ch: " ".into(), from: None, one_to_one: false });
            }
        }
        for (gi, g) in gs.iter().enumerate() {
            let n = normalize_grapheme(g);
            let parts: Vec<char> = n.chars().collect();
            let one = parts.len() == 1;
            for p in parts {
                raw.push(NChar { ch: p.to_string(), from: Some((li, gi)), one_to_one: one });
            }
        }
    }
    let mut out: Vec<NChar> = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        let c = raw[i].ch.chars().next().unwrap_or(' ');
        if c.is_whitespace() {
            let mut j = i;
            while j < raw.len() && raw[j].ch.chars().all(char::is_whitespace) {
                j += 1;
            }
            if !out.is_empty() && j < raw.len() {
                out.push(NChar { ch: " ".into(), from: raw[i].from, one_to_one: false });
            }
            i = j;
            continue;
        }
        if points(c).is_some() {
            let (mut j, mut total) = (i, 0);
            while j < raw.len() {
                let Some(p) = raw[j].ch.chars().next().and_then(points) else { break };
                total += p;
                j += 1;
            }
            if total == 1 {
                out.push(raw[i].clone());
            } else {
                let n = if total >= 6 { 2 } else { 1 };
                for _ in 0..n {
                    out.push(NChar { ch: "…".into(), from: raw[i].from, one_to_one: j == i + 1 && n == 1 });
                }
            }
            i = j;
            continue;
        }
        if c == 'ー' || c == '〜' {
            let mut j = i;
            while j < raw.len() && raw[j].ch == raw[i].ch {
                j += 1;
            }
            let keep = (j - i).min(2);
            for k in 0..keep {
                let mut x = raw[i + k].clone();
                x.one_to_one = x.one_to_one && j - i <= 2;
                out.push(x);
            }
            i = j;
            continue;
        }
        out.push(raw[i].clone());
        i += 1;
    }
    out
}

/// A doubtful character of a line.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Flag {
    /// Grapheme index in the line's text.
    pub at: usize,
    /// The transcribed character.
    pub found: String,
    /// What the model would put there (none when nothing is clearly better).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggest: Option<String>,
    /// How likely the model finds the transcribed character there (hidden).
    pub p_found: f64,
    /// How likely it finds the suggestion.
    #[serde(default)]
    pub p_suggest: f64,
    /// The replaced-token head's score (0-1): the character looks substituted.
    #[serde(default)]
    pub rtd: f64,
}

/// The check of one line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineCheck {
    /// The text that was checked (a later edit makes the check out of date).
    pub text: String,
    pub flags: Vec<Flag>,
}

/// The line with every suggestion put in.
pub fn suggested_text(text: &str, flags: &[Flag]) -> String {
    let mut gs: Vec<String> = text.graphemes(true).map(|s| s.to_string()).collect();
    for f in flags {
        if let (Some(s), Some(g)) = (&f.suggest, gs.get_mut(f.at)) {
            *g = s.clone();
        }
    }
    gs.concat()
}

pub struct Vocab {
    ids: HashMap<String, i64>,
    pub tokens: Vec<String>,
    pub pad: i64,
    pub unk: i64,
    pub cls: i64,
    pub sep: i64,
    pub mask: i64,
}

impl Vocab {
    pub fn read(path: &Path) -> Result<Vocab, String> {
        let s = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let tokens: Vec<String> = s.lines().map(|l| l.trim_end_matches('\r').to_string()).collect();
        let ids: HashMap<String, i64> = tokens.iter().enumerate().map(|(i, t)| (t.clone(), i as i64)).collect();
        let id = |t: &str, d: i64| ids.get(t).copied().unwrap_or(d);
        Ok(Vocab { pad: id("[PAD]", 0), unk: id("[UNK]", 1), cls: id("[CLS]", 2), sep: id("[SEP]", 3), mask: id("[MASK]", 4), ids, tokens })
    }
    pub fn id(&self, c: &str) -> i64 {
        self.ids.get(c).copied().unwrap_or(self.unk)
    }
    fn special(&self, id: i64) -> bool {
        id == self.pad || id == self.unk || id == self.cls || id == self.sep || id == self.mask || self.tokens.get(id as usize).is_none_or(|t| t.starts_with('[') && t.ends_with(']') && t.len() > 2)
    }
}

/// What one pass over a batch gives, per sequence and position.
struct Out {
    len: usize,
    target_logp: Vec<f32>,
    top_logp: Vec<f32>,
    top_ids: Vec<i64>,
    k: usize,
    rtd: Vec<f32>,
}

impl Out {
    fn at(&self, b: usize, i: usize) -> usize {
        b * self.len + i
    }
    fn top(&self, b: usize, i: usize) -> impl Iterator<Item = (i64, f64)> + '_ {
        let o = self.at(b, i) * self.k;
        (0..self.k).map(move |j| (self.top_ids[o + j], (self.top_logp[o + j] as f64).exp()))
    }
}

pub struct TextChecker {
    session: Session,
    pub model: ModelRef,
    pub vocab: Vocab,
    /// Thresholds (advanced settings; the constants above are the defaults).
    doubt: f64,
    ratio: f64,
    rtd_look: f64,
    keep_look: f64,
}

fn sigmoid(x: f64) -> f64 {
    1.0 / (1.0 + (-x).exp())
}

impl TextChecker {
    pub fn load(o: &zoo::Options) -> Result<TextChecker, String> {
        let id = ZooId::ModernBertChar;
        let l = zoo::locate(id, o)?;
        let onnx = l.files.onnx.clone().ok_or("needs converting first: AI → Models…, Convert to ONNX next to the text check model")?;
        let vocab_path = l.sources.iter().find(|(r, _)| r == "vocabulary").map(|(_, p)| p.clone()).ok_or("vocab.txt missing")?;
        let vocab = Vocab::read(&vocab_path)?;
        let env = crate::runtime::ort_env(o.runtime().ort.as_deref())?;
        let threads = std::thread::available_parallelism().map(|n| n.get().clamp(1, 8)).unwrap_or(4);
        let session = Session::builder(env)
            .map_err(|e| e.to_string())?
            .with_intra_threads(threads)
            .map_err(|e| e.to_string())?
            .commit_from_file(&onnx)
            .map_err(|e| format!("{}: {e}", onnx.display()))?;
        let model = zoo::model_ref(&l, Backend::Onnx, &crate::runtime::ort_runtime_label())?;
        let t = &o.tune;
        Ok(TextChecker { session, model, vocab, doubt: t.check_doubt, ratio: t.check_ratio, rtd_look: t.check_rtd, keep_look: t.check_keep })
    }

    pub fn config(&self) -> std::collections::BTreeMap<String, serde_json::Value> {
        let mut m = std::collections::BTreeMap::new();
        m.insert("context".into(), "the lines of one text region joined in reading order, normalized as the model card says".into());
        m.insert("looked_at".into(), format!("hidden in turn with up to {WINDOW} characters of context on each side: replaced-token score ≥ {}, below {} unhidden, another best guess, the first and last two characters, and those before punctuation (at most {MAX_LOOKS} per text)", self.rtd_look, self.keep_look).into());
        m.insert("doubtful".into(), format!("hidden, below {}, with a letter at least {}× as likely (punctuation is not judged)", self.doubt, self.ratio).into());
        m
    }

    fn run(&mut self, seqs: &[Vec<i64>], targets: &[Vec<i64>]) -> Result<Out, String> {
        let b = seqs.len();
        let len = seqs.iter().map(|s| s.len()).max().unwrap_or(0);
        let (mut ids, mut mask, mut tg) = (Vec::with_capacity(b * len), Vec::with_capacity(b * len), Vec::with_capacity(b * len));
        for (s, t) in seqs.iter().zip(targets) {
            for i in 0..len {
                ids.push(s.get(i).copied().unwrap_or(self.vocab.pad));
                mask.push(i64::from(i < s.len()));
                tg.push(t.get(i).copied().unwrap_or(self.vocab.pad));
            }
        }
        let t = |v: Vec<i64>| OrtTensor::from_array(([b, len], v)).map_err(|e| e.to_string());
        let outputs = self.session.run(ort::inputs!["input_ids" => t(ids)?, "attention_mask" => t(mask)?, "target_ids" => t(tg)?]).map_err(|e| e.to_string())?;
        let f = |name: &str| -> Result<(Vec<usize>, Vec<f32>), String> {
            let (shape, d) = outputs.get(name).ok_or_else(|| format!("the model has no output {name}"))?.try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
            Ok((shape.iter().map(|x| *x as usize).collect(), d.to_vec()))
        };
        let (_, target_logp) = f("target_logp")?;
        let (shape, top_logp) = f("top_logp")?;
        let (_, rtd) = f("rtd")?;
        let (_, top_ids) = outputs.get("top_ids").ok_or("the model has no output top_ids")?.try_extract_tensor::<i64>().map_err(|e| e.to_string())?;
        Ok(Out { len, target_logp, top_logp, k: shape.last().copied().unwrap_or(1), top_ids: top_ids.to_vec(), rtd })
    }

    /// Check one text (its lines in reading order). Returns one result per line.
    pub fn check(&mut self, lines: &[&str]) -> Result<Vec<LineCheck>, String> {
        let mut res: Vec<LineCheck> = lines.iter().map(|t| LineCheck { text: t.to_string(), flags: Vec::new() }).collect();
        let chars = normalize(lines);
        let cap = MAX_POSITIONS - 2;
        for start in (0..chars.len()).step_by(cap) {
            let part = &chars[start..(start + cap).min(chars.len())];
            self.check_part(part, &mut res)?;
        }
        Ok(res)
    }

    fn check_part(&mut self, part: &[NChar], res: &mut [LineCheck]) -> Result<(), String> {
        let v = &self.vocab;
        let ids: Vec<i64> = std::iter::once(v.cls).chain(part.iter().map(|c| v.id(&c.ch))).chain(std::iter::once(v.sep)).collect();
        let out = self.run(std::slice::from_ref(&ids), std::slice::from_ref(&ids))?;
        // the characters worth hiding, the most suspect first
        let n = part.len();
        let letter = |s: &str| s.chars().next().is_some_and(char::is_alphanumeric);
        let mut looks: Vec<(usize, f64)> = Vec::new();
        for (k, c) in part.iter().enumerate() {
            let i = k + 1;
            if !c.one_to_one || c.from.is_none() || ids[i] == self.vocab.unk || !letter(&c.ch) {
                continue;
            }
            let rtd = sigmoid(out.rtd[out.at(0, i)] as f64);
            let keep = (out.target_logp[out.at(0, i)] as f64).exp();
            let best = out.top(0, i).next().map(|(id, _)| id).unwrap_or(ids[i]);
            // where the unhidden pass is blind: little context on one side
            let edge = k == 0 || k + 2 >= n || !letter(&part[k + 1].ch);
            if rtd >= self.rtd_look || keep < self.keep_look || best != ids[i] || edge {
                looks.push((k, rtd.max(1.0 - keep)));
            }
        }
        looks.sort_by(|a, b| b.1.total_cmp(&a.1));
        looks.truncate(MAX_LOOKS);
        looks.sort_by_key(|x| x.0);
        for group in looks.chunks(BATCH) {
            // each hidden character with the context around it; `at` is its place in the window
            let (mut seqs, mut targets, mut at) = (Vec::new(), Vec::new(), Vec::new());
            for &(k, _) in group {
                let (w0, w1) = (k.saturating_sub(WINDOW), (k + WINDOW + 1).min(n));
                let mut s: Vec<i64> = std::iter::once(self.vocab.cls).chain(ids[w0 + 1..w1 + 1].iter().copied()).chain(std::iter::once(self.vocab.sep)).collect();
                targets.push(s.clone());
                s[k - w0 + 1] = self.vocab.mask;
                seqs.push(s);
                at.push(k - w0 + 1);
            }
            let o = self.run(&seqs, &targets)?;
            for (b, &(k, _)) in group.iter().enumerate() {
                let (i, j) = (k + 1, at[b]);
                let rtd = sigmoid(out.rtd[out.at(0, i)] as f64);
                let p_found = (o.target_logp[o.at(b, j)] as f64).exp();
                // a letter for a letter: punctuation choices are style, not misreadings
                let alt = o.top(b, j).find(|&(id, _)| id != ids[i] && !self.vocab.special(id) && self.vocab.tokens.get(id as usize).is_some_and(|t| letter(t)));
                let Some((line, at)) = part[k].from else { continue };
                if p_found >= self.doubt {
                    continue;
                }
                let (suggest, p_suggest) = match alt {
                    Some((id, p)) if p >= p_found * self.ratio => (self.vocab.tokens.get(id as usize).cloned(), p),
                    _ => continue,
                };
                let found = res[line].text.graphemes(true).nth(at).unwrap_or("").to_string();
                res[line].flags.push(Flag { at, found, suggest, p_found: crate::ai::r4(p_found), p_suggest: crate::ai::r4(p_suggest), rtd: crate::ai::r4(rtd) });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[NChar]) -> String {
        v.iter().map(|c| c.ch.as_str()).collect()
    }

    #[test]
    fn normalization_follows_the_model_card() {
        assert_eq!(s(&normalize(&["ＡＢＣ！？"])), "ABC!?");
        assert_eq!(s(&normalize(&["ｶﾞｷﾞ"])), "ガギ");
        assert_eq!(s(&normalize(&["えっ‼"])), "えっ!!");
        assert_eq!(s(&normalize(&["そう・・・"])), "そう…");
        assert_eq!(s(&normalize(&["そう………"])), "そう……");
        assert_eq!(s(&normalize(&["ああーーーっ"])), "ああーーっ");
        assert_eq!(s(&normalize(&["ね～"])), "ね〜");
        assert_eq!(s(&normalize(&["  a   b  "])), "a b");
        assert_eq!(s(&normalize(&["3.14"])), "3.14");
        // lines of one balloon are one text
        let n = normalize(&["どうして", "ここに？"]);
        assert_eq!(s(&n), "どうしてここに?");
        assert_eq!(n[4].from, Some((1, 0)));
        assert_eq!(n[7].from, Some((1, 3)));
        assert_eq!(s(&normalize(&["HELLO", "THERE"])), "HELLO THERE");
        // a run that became one character can't take a single suggestion
        let n = normalize(&["あ・・・"]);
        assert!(!n[1].one_to_one);
        assert!(normalize(&["あ…"])[1].one_to_one);
    }

    #[test]
    fn suggestions_replace_their_characters() {
        let f = Flag { at: 2, found: "ソ".into(), suggest: Some("ン".into()), p_found: 0.001, p_suggest: 0.9, rtd: 0.8 };
        assert_eq!(suggested_text("ミカソです", &[f]), "ミカンです");
    }
}
