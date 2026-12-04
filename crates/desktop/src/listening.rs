use crate::{playback, App, AudioCommand};
use eframe::egui;
use m4b_editor_core::Project;
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub struct Session {
    key: Option<[u8; 32]>,
    pub(super) position: u64,
    seek: u64,
    saved_or_queued: Option<u64>,
    needs_restore: bool,
    desired_pause: Option<bool>,
    last_saved: Instant,
}

pub(super) fn book_key(path: Option<&Path>, project: &Project) -> Option<[u8; 32]> {
    if path.is_none()
        && !matches!(project.tracks.as_slice(), [track] if track.path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("m4b")))
    {
        return None;
    }
    let mut hash = Sha256::new();
    let mut add = |value: &[u8]| {
        hash.update((value.len() as u64).to_le_bytes());
        hash.update(value);
    };
    if let Some(path) = path {
        add(dunce::canonicalize(path)
            .ok()?
            .as_os_str()
            .as_encoded_bytes());
    } else {
        add(b"M4B");
    }
    for track in &project.tracks {
        let path = dunce::canonicalize(&track.path).ok()?;
        let meta = path.metadata().ok()?;
        add(path.as_os_str().as_encoded_bytes());
        add(&meta.len().to_le_bytes());
        if let Ok(modified) = meta.modified() {
            add(format!("{modified:?}").as_bytes());
        }
        add(&track.duration_ms.to_le_bytes());
        add(&track.stream_index.unwrap_or(u32::MAX).to_le_bytes());
    }
    Some(hash.finalize().into())
}

impl App {
    pub fn open_listening(&mut self) {
        self.stop_preview();
        let key = book_key(self.path.as_deref(), &self.project);
        self.listening = self
            .parked_listening
            .take()
            .filter(|session| session.key == key);
        if self.listening.is_none() {
            self.listening = Some(Session {
                key,
                position: 0,
                seek: 0,
                saved_or_queued: Some(0),
                needs_restore: key.is_some(),
                desired_pause: None,
                last_saved: Instant::now(),
            });
        }
        if let Some(session) = &mut self.listening {
            if self.state.is_some() {
                session.needs_restore = session.key.is_some();
            }
        }
        self.restore_listening_position();
    }

    pub fn park_listening(&mut self) {
        self.save_listening_position();
        if let Some(mut session) = self.listening.take() {
            session.desired_pause = None;
            self.parked_listening = Some(session);
        }
    }

    pub fn rekey_listening(&mut self) {
        if let Some(session) = self.listening.as_mut().or(self.parked_listening.as_mut()) {
            let key = book_key(self.path.as_deref(), &self.project);
            if session.key != key {
                // An unobserved source cursor may still be in SQLite.
                // Transfer only a cursor that has actually been loaded or changed.
                session.key = key;
                if !session.needs_restore {
                    session.saved_or_queued = None;
                    self.save_listening_position();
                }
            }
        }
    }

    pub fn restore_listening_position(&mut self) {
        let Some(session) = self.listening.as_mut().or(self.parked_listening.as_mut()) else {
            return;
        };
        let Some(key) = session.key.filter(|_| session.needs_restore) else {
            return;
        };
        let Some(db) = &self.state else { return };
        let result = self
            .pending_positions
            .get(&key)
            .copied()
            .map_or_else(|| db.position(&key), Ok);
        match result {
            Ok(position) => {
                let position = position.min(self.project.duration_ms());
                session.position = position;
                session.seek = position;
                session.saved_or_queued = Some(position);
                session.needs_restore = false;
            }
            Err(error) if crate::app_state::is_contention(&error) => {}
            Err(error) => {
                session.needs_restore = false;
                self.log_error(error.to_string());
            }
        }
    }

    pub fn save_listening_position(&mut self) {
        let Some(session) = self.listening.as_mut().or(self.parked_listening.as_mut()) else {
            return;
        };
        session.last_saved = Instant::now();
        if session.needs_restore || session.saved_or_queued == Some(session.position) {
            return;
        }
        if let Some(key) = session.key {
            self.pending_positions.insert(key, session.position);
            session.saved_or_queued = Some(session.position);
            if self.state.is_some() {
                self.sync_state(None);
            }
        }
    }

    pub fn update_listening(&mut self) {
        let (Some(session), Some(index)) = (&mut self.listening, self.preview_track) else {
            return;
        };
        let Some(track) = self.project.tracks.get(index) else {
            return;
        };
        if !self.preview.active {
            session.desired_pause = None;
        }
        let base: u64 = self.project.tracks[..index]
            .iter()
            .map(|t| t.duration_ms)
            .sum();
        session.position = base
            + if self.preview.ended {
                track.duration_ms
            } else {
                self.preview.position_ms.min(track.duration_ms)
            };
        if self.preview.ended {
            let next = session.position;
            self.preview_track = None;
            self.save_listening_position();
            if next < self.project.duration_ms() {
                self.seek_listening(next, true, false);
            }
        } else if session.last_saved.elapsed() >= Duration::from_secs(5) {
            self.save_listening_position();
        }
    }

    pub(super) fn seek_listening(&mut self, position: u64, play: bool, paused: bool) {
        let Some(session) = &mut self.listening else {
            return;
        };
        let position = position.min(self.project.duration_ms());
        if session.needs_restore {
            session.needs_restore = false;
            session.saved_or_queued = None;
        }
        session.position = position;
        session.seek = position;
        session.desired_pause = (play && position < self.project.duration_ms()).then_some(paused);
        if play && position < self.project.duration_ms() {
            if let Some((index, offset)) =
                playback::locate(self.project.tracks.iter().map(|t| t.duration_ms), position)
            {
                self.play_track(index, offset, paused);
            }
        } else {
            self.playback_generation = self.playback_generation.wrapping_add(1);
            self.playback.send(AudioCommand::Stop);
            self.preview_track = None;
            self.preview = playback::State::default();
        }
        self.save_listening_position();
    }

    fn listening_transport(&self) -> (bool, bool) {
        let desired_pause = self
            .listening
            .as_ref()
            .and_then(|session| session.desired_pause);
        (desired_pause.is_some(), desired_pause.unwrap_or(false))
    }

    fn pause_listening(&mut self, paused: bool) {
        self.listening.as_mut().unwrap().desired_pause = Some(paused);
        self.playback.send(AudioCommand::Pause(paused));
        self.save_listening_position();
    }

    pub fn show_listening(&mut self, ui: &mut egui::Ui) {
        let duration = self.project.duration_ms();
        ui.vertical_centered(|ui| {
            ui.heading(if self.project.metadata.title.trim().is_empty() {
                &self.project.name
            } else {
                &self.project.metadata.title
            });
            if !self.project.metadata.author.trim().is_empty() {
                ui.label(&self.project.metadata.author);
            }
            if let Some(cover) = &self.cover_texture {
                ui.add(egui::Image::new(cover).max_size(egui::vec2(300., 300.)));
            } else {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(150., 100.),
                        egui::Layout::centered_and_justified(egui::Direction::TopDown),
                        |ui| {
                            ui.label(self.text("Cover unavailable"));
                        },
                    );
                });
            }
        });
        if duration == 0 {
            ui.label(self.text("No audio tracks"));
            return;
        }
        let Some(session) = self.listening.as_ref() else {
            if let Some(parked) = &self.parked_listening {
                ui.label(format!(
                    "{} / {}",
                    playback::clock(parked.position),
                    playback::clock(duration)
                ));
            }
            if ui.button(self.text("Return to book playback")).clicked() {
                self.open_listening();
            }
            return;
        };
        let position = session.position;
        let mut seek = session.seek;
        let (mut active, paused) = self.listening_transport();
        ui.label(format!(
            "{} / {}",
            playback::clock(position),
            playback::clock(duration)
        ));
        let response = ui.add(
            egui::Slider::new(&mut seek, 0..=duration)
                .show_value(false)
                .text(self.text("Position")),
        );
        if response.drag_stopped() || (response.changed() && !response.dragged()) {
            self.seek_listening(seek, active, paused);
            active &= seek < duration;
        } else if let Some(session) = &mut self.listening {
            session.seek = if response.dragged() { seek } else { position };
        }
        let next = self
            .project
            .chapters
            .iter()
            .find(|chapter| chapter.start_ms > position)
            .map(|c| c.start_ms);
        let previous = self
            .project
            .chapters
            .iter()
            .rev()
            .find(|chapter| chapter.start_ms < position.saturating_sub(1000))
            .map_or(0, |chapter| chapter.start_ms);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !self.project.chapters.is_empty() && position > 0,
                    egui::Button::new(self.text("Previous chapter")),
                )
                .clicked()
            {
                self.seek_listening(previous, active, paused);
            }
            let label = if active && !paused {
                "Pause"
            } else if position > 0 && position < duration {
                "Resume"
            } else {
                "Play"
            };
            if ui.button(self.text(label)).clicked() {
                if active {
                    self.pause_listening(!paused);
                } else {
                    self.seek_listening(
                        if position >= duration { 0 } else { position },
                        true,
                        false,
                    );
                }
            }
            if let Some(next) = next {
                if ui.button(self.text("Next chapter")).clicked() {
                    self.seek_listening(next, active, paused);
                }
            }
        });
        if !self.project.chapters.is_empty() {
            let mut target = None;
            let selected = self
                .project
                .chapters
                .iter()
                .rev()
                .find(|c| c.start_ms <= position);
            egui::ComboBox::from_label(self.text("Chapters"))
                .selected_text(selected.map_or(self.text("Chapters"), |c| c.title.as_str()))
                .show_ui(ui, |ui| {
                    for c in &self.project.chapters {
                        if ui
                            .selectable_label(
                                selected.is_some_and(|current| current.start_ms == c.start_ms),
                                &c.title,
                            )
                            .clicked()
                        {
                            target = Some(c.start_ms);
                        }
                    }
                });
            if let Some(target) = target {
                self.seek_listening(target, active, paused);
            }
        }
        if !self.preview.message.is_empty() {
            ui.label(self.text("Playback details"))
                .on_hover_text(&self.preview.message);
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn missing_cover_keeps_transport_in_viewport() {
        fn bottom(shape: &egui::Shape, label: &str) -> Option<f32> {
            match shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.visual_bounding_rect().bottom())
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| bottom(s, label)),
                _ => None,
            }
        }
        for size in [egui::vec2(800., 600.), egui::vec2(1000., 800.)] {
            let mut app = App::default();
            app.project.tracks.push(m4b_editor_core::Track {
                path: "synthetic.m4b".into(),
                duration_ms: 240_000,
                codec: "aac".into(),
                sample_rate: 48_000,
                channels: 2,
                audio_bitrate_bps: None,
                audio_duration_ms: None,
                stream_index: None,
            });
            app.open_listening();
            let ctx = egui::Context::default();
            for _ in 0..3 {
                let output = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            egui::ScrollArea::vertical().show(ui, |ui| app.show_listening(ui));
                        });
                    },
                );
                let play = output.shapes.iter().find_map(|s| bottom(&s.shape, "Play"));
                assert!(
                    play.is_some_and(|y| y < size.y - 20.),
                    "Play must be visible without scrolling at {size:?}; bottom={play:?}"
                );
            }
        }
    }

    pub(crate) fn fixture(dir: &Path) -> Project {
        let media = dir.join("book.m4b");
        std::fs::write(&media, b"test").unwrap();
        let mut project = Project::default();
        project.tracks.push(m4b_editor_core::Track {
            path: media,
            duration_ms: 4500,
            codec: "aac".into(),
            sample_rate: 48000,
            channels: 2,
            audio_bitrate_bps: None,
            audio_duration_ms: None,
            stream_index: None,
        });
        project
    }

    #[test]
    fn review_zero_cursor_rekeys_over_existing_destination() {
        if !crate::app_state::sqlite_available_for_test() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let project = fixture(dir.path());
        let a = dir.path().join("a.m4bproj");
        let b = dir.path().join("b.m4bproj");
        project.save(&a).unwrap();
        project.save(&b).unwrap();
        let db = crate::app_state::State::open(&dir.path().join("state.sqlite3"), None).unwrap();
        let key = book_key(Some(&b), &project).unwrap();
        db.save_position(&key, 4000).unwrap();
        let mut app = App {
            state: Some(db),
            project,
            path: Some(a),
            ..App::default()
        };
        app.open_listening();
        app.path = Some(b);
        app.rekey_listening();
        assert_eq!(app.state.as_ref().unwrap().position(&key).unwrap(), 0);
    }

    #[test]
    fn review_unsaved_multitrack_cursor_survives_navigation() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = fixture(dir.path());
        project.tracks.push(project.tracks[0].clone());
        let mut app = App {
            project,
            ..App::default()
        };
        app.open_listening();
        app.seek_listening(5500, false, false);
        app.stop_preview();
        app.open_listening();
        assert_eq!(app.listening.as_ref().unwrap().position, 5500);
        assert!(app.listening.as_ref().unwrap().key.is_none());
        let project = app.project.clone();
        app.selected = true;
        app.close_project();
        app.project = project;
        app.open_listening();
        assert_eq!(app.listening.as_ref().unwrap().position, 0);
    }

    #[test]
    fn review_rapid_seeks_keep_playing_before_acknowledgement() {
        let dir = tempfile::tempdir().unwrap();
        let (playback, commands, events) = playback::Playback::test_channel();
        let mut app = App {
            project: fixture(dir.path()),
            playback,
            startup_checked: true,
            ..App::default()
        };
        app.open_listening();
        assert!(matches!(commands.try_recv(), Ok(AudioCommand::Stop)));
        app.seek_listening(0, true, false);
        for position in [1000, 2200] {
            let (active, paused) = app.listening_transport();
            app.seek_listening(position, active, paused);
        }
        assert!(matches!(
            commands.try_iter().last(),
            Some(AudioCommand::Play(_, 2200, _, 4, false))
        ));
        events
            .send(playback::State {
                generation: 2,
                ..Default::default()
            })
            .unwrap();
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| app.render(ctx));
        assert_eq!(app.listening_transport(), (true, false));
        app.pause_listening(true);
        events
            .send(playback::State {
                generation: 4,
                active: true,
                position_ms: 2200,
                paused: false,
                ..Default::default()
            })
            .unwrap();
        let _ = ctx.run(Default::default(), |ctx| app.render(ctx));
        let (active, paused) = app.listening_transport();
        app.seek_listening(3000, active, paused);
        assert!(matches!(commands.try_recv(), Ok(AudioCommand::Pause(true))));
        assert!(matches!(
            commands.try_recv(),
            Ok(AudioCommand::Play(_, 3000, _, 5, true))
        ));
        events
            .send(playback::State {
                generation: 5,
                position_ms: 3000,
                ..Default::default()
            })
            .unwrap();
        let _ = ctx.run(Default::default(), |ctx| app.render(ctx));
        assert_eq!(app.listening_transport(), (false, false));
    }

    #[test]
    fn listening_screen_restores_seek_and_end_after_database_reopen() {
        if !crate::app_state::sqlite_available_for_test() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("state.sqlite3");
        let media = dir.path().join("resume.m4b");
        std::fs::write(&media, b"synthetic identity fixture").unwrap();
        let mut project = Project::default();
        project.tracks.push(m4b_editor_core::Track {
            path: media,
            duration_ms: 4500,
            codec: "aac".into(),
            sample_rate: 48000,
            channels: 2,
            audio_bitrate_bps: None,
            audio_duration_ms: None,
            stream_index: None,
        });
        let open = || App {
            state: Some(crate::app_state::State::open(&database, None).unwrap()),
            project: project.clone(),
            ..App::default()
        };
        {
            let mut app = open();
            app.open_listening();
            app.seek_listening(1600, false, false);
        }
        {
            let mut app = open();
            app.open_listening();
            assert_eq!(app.listening.as_ref().unwrap().position, 1600);
            app.preview_track = Some(0);
            app.preview = playback::State {
                ended: true,
                position_ms: 4480,
                ..Default::default()
            };
            app.update_listening();
            assert_eq!(app.preview_track, None);
        }
        let mut app = open();
        app.open_listening();
        assert_eq!(app.listening.as_ref().unwrap().position, 4500);
    }

    #[test]
    fn resume_uses_the_source_and_project_identity() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.m4bproj");
        let b = dir.path().join("b.m4bproj");
        let media = dir.path().join("book.m4b");
        std::fs::write(&a, b"project a").unwrap();
        std::fs::write(&b, b"project b").unwrap();
        std::fs::write(&media, b"audio").unwrap();
        let mut project = Project::default();
        project.tracks.push(m4b_editor_core::Track {
            path: media,
            duration_ms: 2200,
            codec: "aac".into(),
            sample_rate: 48000,
            channels: 2,
            audio_bitrate_bps: None,
            audio_duration_ms: None,
            stream_index: None,
        });
        let key = book_key(Some(&a), &project).unwrap();
        project.metadata.title = "New title".into();
        assert_eq!(book_key(Some(&a), &project), Some(key));
        assert_ne!(book_key(Some(&b), &project), Some(key));
        assert_ne!(book_key(None, &project), Some(key));
        project.tracks[0].stream_index = Some(1);
        assert_ne!(book_key(Some(&a), &project), Some(key));
    }
}
