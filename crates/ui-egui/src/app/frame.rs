use super::{SlideApp, json, media};
use craft::platform::autosave::{Autosave, AutosaveDoc, INTERVAL_CHOICES_MINUTES, interval_for_minutes};
use std::time::{Duration, Instant};

impl SlideApp {
    /// AutoRecover on a monotonic deadline, even when nothing is painted.
    pub(super) fn autosave_if_due(&mut self, ctx: &egui::Context) {
        // A page that keeps the presentation takes the saves itself: a changed file is written back through it.
        if self.host.files().saves_to_page() {
            self.autosave_to_page(ctx);
            return;
        }
        // The recovery timer is std's `Instant`, which panics on wasm32; the browser has no recovery directory to write to anyway.
        if cfg!(target_arch = "wasm32") || self.session.recovery_dir.is_none() {
            self.autosave = None;
            return;
        }
        let interval = Duration::try_from_secs_f64((self.session.prefs.recovery_minutes * 60.0).max(10.0))
            .ok()
            .or_else(|| INTERVAL_CHOICES_MINUTES.into_iter().max().and_then(interval_for_minutes));
        let autosave = self.autosave.get_or_insert_with(|| Autosave::new(interval));
        autosave.set_interval(interval);
        let docs: Vec<_> = self.session.documents().iter().map(|d| AutosaveDoc { id: d.uid, revision: d.revision, dirty: d.is_dirty() }).collect();
        let due = autosave.due(Instant::now(), docs.iter().copied());
        let mut failure = None;
        for uid in due.discard {
            if let Err(error) = self.session.execute("file.recovery.discard", &json!({"uid": uid})) {
                failure = Some(error.to_string());
            }
        }
        if !due.save.is_empty() {
            let result = self.session.execute("file.recovery.save", &json!({})).map(|_| ()).map_err(|error| error.to_string());
            for doc in docs.into_iter().filter(|doc| due.save.contains(&doc.id)) {
                let _ = autosave.finished(doc.id, doc.revision, result.clone());
            }
            if let Err(error) = result {
                failure = Some(error);
            }
        }
        if let Some(deadline) = autosave.deadline() {
            ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now()));
        }
        if let Some(error) = failure {
            self.set_status(format!("Couldn't save AutoRecover information: {error}"));
        }
    }

    /// Host mode: every few seconds, write each changed presentation that has a file back through the
    /// page. A refused save is shown in the status bar; the presentation stays changed.
    fn autosave_to_page(&mut self, ctx: &egui::Context) {
        const EVERY: Duration = Duration::from_secs(10);
        // std's Instant panics on wasm32, so the page clock comes from web_time.
        let now = web_time::Instant::now();
        if let Some(at) = self.page_autosave_at
            && now < at
        {
            ctx.request_repaint_after(at - now);
            return;
        }
        self.page_autosave_at = Some(now + EVERY);
        ctx.request_repaint_after(EVERY);
        let changed: Vec<u64> = self.session.documents().iter().filter(|d| d.is_dirty() && d.path.is_some()).map(|d| d.uid).collect();
        for uid in changed {
            if let super::files::SaveOutcome::Failed(reason) = self.save_document(uid) {
                self.set_status(format!("AutoSave failed: {reason}"));
            }
        }
    }

    /// Media clocks. Voices belong to the open presentation: closing the last one, or switching
    /// decks, stops them. The editor's media also stops when its slide is left. This runs from
    /// `logic` on every call so a minimized window keeps playing; texture upload stays in `ui`.
    pub(super) fn tick_media_clock(&mut self, ctx: &egui::Context) {
        let uid = self.session.active().map(|d| d.uid);
        self.media.set_document(uid);
        if !self.media.any_active() {
            self.session.media_status.clear();
            return;
        }
        if self.show.is_none()
            && let Some(d) = self.session.active()
        {
            let here: Vec<deckcraft_model::ShapeId> = if d.selection.target == deckcraft_engine::Target::Slides {
                media::slide_media(&d.doc, d.selection.slide).into_iter().map(|m| m.0).collect()
            } else {
                vec![]
            };
            let gone: Vec<_> =
                self.media.ids().into_iter().filter(|id| !here.contains(id) && self.media.owner(*id) == Some(media::Owner::Editor)).collect();
            for id in gone {
                self.media.stop(id);
            }
        }
        let playing = self.media.tick_clock(self.clock.now(), &mut self.session);
        if playing {
            ctx.request_repaint_after(std::time::Duration::from_millis(15));
        }
    }
}
