//! Finding ruby (furigana) boxes in text regions, from the app.

use super::*;

impl App {
    /// Propose ruby boxes in these regions (or every region of the page whose lines are drawn and
    /// which has no furigana yet). One undo step.
    pub fn find_ruby(&mut self, regions: Option<Vec<String>>, ctx: &egui::Context) {
        let Some(pid) = self.cur_id() else { return };
        let Some(img) = self.page_image(&pid) else { return };
        let Some(page) = self.cur() else { return };
        let regions = regions.unwrap_or_else(|| crate::ruby::candidate_regions(page));
        if regions.is_empty() {
            self.error("No text region to look in: select a text region whose lines are all drawn (regions that already have furigana are skipped).");
            return;
        }
        let found: Vec<(String, Vec<crate::ruby::RubyBox>)> = regions.iter().map(|r| (r.clone(), crate::ruby::find(page, r, &img))).collect();
        let n = self
            .op(|p, _, user, now| found.iter().map(|(r, boxes)| crate::ruby::add(p, r, boxes, user, now)).sum::<usize>())
            .unwrap_or(0);
        let ids: Vec<String> = self.cur().map(|p| p.annotations.iter().filter(|a| crate::assist::is_furigana(a) && a.review.state == ReviewState::AiProposed && regions.iter().any(|r| a.parent.as_deref() == Some(r.as_str()))).map(|a| a.id.clone()).collect()).unwrap_or_default();
        if n == 0 {
            self.flash(format!("No ruby found beside the lines of {} region(s)", regions.len()), ctx);
        } else {
            self.selection = ids;
            self.flash(format!("{n} ruby box(es) proposed beside their lines in {} region(s); type their text, adjust and accept them (Ctrl+Z undoes)", regions.len()), ctx);
        }
    }
}
