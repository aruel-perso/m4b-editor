use crate::App;
use eframe::egui;
use m4b_editor_core::Metadata;

type Field = (&'static str, u32, fn(&Metadata) -> &str);

const FIELDS: [Field; 8] = [
    ("Title", 0xf6c776, |m| &m.title),
    ("Author", 0xa2dbfa, |m| &m.author),
    ("Series", 0xcbb8ff, |m| &m.series),
    ("Volume", 0x9fe5ba, |m| &m.volume),
    ("Narrator", 0xffb7d1, |m| &m.narrator),
    ("Publisher", 0xe9df9e, |m| &m.publisher),
    ("Genre", 0xa3e2dc, |m| &m.genre),
    ("Date", 0xffb398, |m| &m.date),
];

fn separator(c: char) -> bool {
    c.is_whitespace() || matches!(c, '-' | '_' | '–' | '—' | '.')
}

fn append_expansion(output: &mut String, text: &str) {
    // Limit expansion before concatenating repeated metadata tokens. The final
    // stem has a lower limit to leave room for the extension and reserved-name prefix.
    let mut end = text.len().min(240_usize.saturating_sub(output.len()));
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    output.push_str(&text[..end]);
}

pub fn resolve(template: &str, metadata: &Metadata, fallback: &str, extension: &str) -> String {
    let mut remaining = template;
    let mut expanded = String::new();
    let mut after_empty = false;
    let mut token_end = 0;
    while let Some(open) = remaining.find('[') {
        let literal = &remaining[..open];
        let leading_gap = after_empty && expanded.is_empty();
        append_expansion(
            &mut expanded,
            if leading_gap {
                literal.trim_start_matches(separator)
            } else {
                literal
            },
        );
        remaining = &remaining[open..];
        let field = FIELDS.iter().find(|(label, _, _)| {
            remaining[1..]
                .strip_prefix(label)
                .is_some_and(|tail| tail.starts_with(']'))
        });
        if let Some((label, _, get)) = field {
            remaining = &remaining[label.len() + 2..];
            let value = get(metadata).trim();
            after_empty = value.is_empty();
            if after_empty {
                let end = token_end + expanded[token_end..].trim_end_matches(separator).len();
                expanded.truncate(end);
            } else {
                append_expansion(&mut expanded, value);
                token_end = expanded.len();
            }
        } else {
            expanded.push('[');
            remaining = &remaining[1..];
            after_empty = false;
        }
    }
    let trailing_gap = after_empty && (expanded.is_empty() || remaining.chars().all(separator));
    append_expansion(
        &mut expanded,
        if trailing_gap {
            remaining.trim_start_matches(separator)
        } else {
            remaining
        },
    );
    let from_template = !expanded.trim().is_empty();
    let expanded = if !from_template {
        if fallback.trim().is_empty() {
            "audiobook"
        } else {
            fallback
        }
    } else {
        &expanded
    };
    let mut stem = String::new();
    let mut sanitized_token_end = 0;
    for (offset, original) in expanded.char_indices() {
        let c = if original.is_control() || "<>:\"/\\|?*".contains(original) {
            '_'
        } else {
            original
        };
        if stem.len() + c.len_utf8() > 200 {
            break;
        }
        stem.push(c);
        if from_template && offset < token_end {
            sanitized_token_end = stem.len();
        }
    }
    let end = sanitized_token_end
        + stem[sanitized_token_end..]
            .trim_end_matches(['.', ' '])
            .len();
    stem.truncate(end);
    let mut stem = stem.trim().to_owned();
    if stem.is_empty() {
        stem = "audiobook".into();
    }
    let base = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        base.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    });
    if reserved {
        stem.insert(0, '_');
    }
    format!("{stem}.{extension}")
}

impl App {
    pub fn show_filename(&mut self, ui: &mut egui::Ui) {
        ui.label(self.text("Output filename"));
        let fr = self.prefs.language == "fr";
        let template = &mut self.project.filename_template;
        let output = egui::TextEdit::singleline(template)
            .id_salt("output-filename")
            .desired_width(460.)
            .char_limit(4096)
            .show(ui);
        let dropped = output
            .response
            .dnd_release_payload::<&'static str>()
            .and_then(|label| {
                let pointer = ui.input(|input| input.pointer.interact_pos())?;
                let cursor = output
                    .galley
                    .cursor_from_pos(pointer - output.galley_pos)
                    .ccursor;
                Some((*label, cursor.index))
            });
        let mut inserted = dropped;
        ui.horizontal_wrapped(|ui| {
            for (label, rgb, _) in FIELDS {
                let color = egui::Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
                let mut chip = ui.add(
                    egui::Button::new(
                        egui::RichText::new(crate::catalog::text(fr, label))
                            .color(egui::Color32::BLACK),
                    )
                    .fill(color)
                    .sense(egui::Sense::click_and_drag()),
                );
                chip = chip.on_hover_text(crate::catalog::text(
                    fr,
                    "Drag to insert, or click to insert at the cursor",
                ));
                chip.dnd_set_drag_payload(label);
                if chip.clicked() {
                    inserted = Some((
                        label,
                        output
                            .cursor_range
                            .map_or(template.chars().count(), |range| {
                                range.primary.ccursor.index
                            }),
                    ));
                }
            }
        });
        if let Some((label, position)) = inserted {
            let byte = template
                .char_indices()
                .nth(position)
                .map_or(template.len(), |(byte, _)| byte);
            if template.chars().count() + label.len() + 2 <= 4096 {
                template.insert_str(byte, &format!("[{label}]"));
            }
        }
        let preview = resolve(
            template,
            &self.project.metadata,
            &self.project.name,
            self.project.settings.format.extension(),
        );
        ui.label(format!("{} {preview}", self.text("Filename preview")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_tokens_trim_literal_separators_and_keep_value_punctuation() {
        let tags = Metadata {
            title: "Dr.".into(),
            author: "Ito—".into(),
            ..Metadata::default()
        };
        assert_eq!(
            resolve("[Title] [Volume] - [Author]", &tags, "", "m4b"),
            "Dr. - Ito—.m4b"
        );
        assert_eq!(
            resolve("[Title] . [Volume] - [Series]...", &tags, "", "m4b"),
            "Dr..m4b"
        );
        assert_eq!(resolve("[Author] — [Volume]", &tags, "", "m4b"), "Ito—.m4b");
    }

    #[test]
    fn resolves_live_metadata_and_safe_unicode_names() {
        let mut tags = Metadata {
            title: "L'été / Nord".into(),
            author: "A. Ito".into(),
            ..Metadata::default()
        };
        assert_eq!(
            resolve("[Author] – [Series] [Volume] – [Title]", &tags, "", "m4b"),
            "A. Ito – L'été _ Nord.m4b"
        );
        tags.series = "Atlas".into();
        assert_eq!(resolve("[Series] [Volume]", &tags, "", "mp3"), "Atlas.mp3");
        assert_eq!(resolve("..", &tags, "", "mp3"), "audiobook.mp3");
        assert_eq!(resolve("LPT¹.notes", &tags, "", "m4b"), "_LPT¹.notes.m4b");
        assert_eq!(tags.title, "L'été / Nord");
    }
    #[test]
    fn resolved_names_work_for_reencoding_and_metadata_only_output() {
        use m4b_editor_core::{DesktopFfmpeg, MediaBackend, Project};
        let root = tempfile::tempdir().unwrap();
        let backend = DesktopFfmpeg::default();
        let input = root.path().join("tone.mp3");
        std::fs::write(
            &input,
            include_bytes!("../../core/tests/fixtures/one-second-tone.mp3"),
        )
        .unwrap();
        let mut book = Project::named("Tidal park").unwrap();
        book.metadata.narrator = "Avery Ito".into();
        book.filename_template = "[Title] ([Narrator])".into();
        book.import(&backend, vec![input]).unwrap();
        let resolved = |project: &Project| {
            root.path().join(resolve(
                &project.filename_template,
                &project.metadata,
                &project.name,
                project.settings.format.extension(),
            ))
        };
        let first = resolved(&book);
        backend
            .export(&book, &first, Default::default(), &mut |_| {})
            .unwrap();
        assert_eq!(first.file_name().unwrap(), "Tidal park (Avery Ito).m4b");
        let mut edit = backend.open(&first).unwrap();
        edit.filename_template = book.filename_template;
        edit.metadata.title = "Tidal park revised".into();
        let second = resolved(&edit);
        assert_eq!(
            second.file_name().unwrap(),
            "Tidal park revised (Avery Ito).m4b"
        );
        backend
            .export_metadata_only(&edit, &second, &mut |_| {})
            .unwrap();
        assert_eq!(
            backend.probe(&second).unwrap().metadata.title,
            "Tidal park revised"
        );
        assert_eq!(backend.probe(&first).unwrap().metadata.title, "Tidal park");
    }

    #[test]
    fn dropping_a_chip_inserts_at_the_pointer_inside_unicode_text() {
        let ctx = egui::Context::default();
        let mut app = App::default();
        app.prefs.language = "en".into();
        app.project.filename_template = "préfixe suite".into();
        let run = |app: &mut App, events| {
            ctx.run(
                egui::RawInput {
                    events,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800., 400.),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| app.show_filename(ui));
                },
            )
        };
        let _ = run(&mut app, vec![]);
        let initial = run(&mut app, vec![]);
        let text = |value: &str| {
            initial
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == value => Some(text),
                    _ => None,
                })
                .unwrap()
        };
        let chip = text("Title");
        let chip = chip.pos + chip.galley.rect.center().to_vec2();
        let edit = text("préfixe suite");
        let target = edit.pos
            + edit
                .galley
                .pos_from_ccursor(egui::text::CCursor::new(8))
                .center()
                .to_vec2();
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = run(
            &mut app,
            vec![egui::Event::PointerMoved(chip), button(chip, true)],
        );
        let _ = run(&mut app, vec![egui::Event::PointerMoved(target)]);
        let _ = run(&mut app, vec![button(target, false)]);
        assert_eq!(app.project.filename_template, "préfixe [Title]suite");
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("project.m4bproj");
        app.project.save(&path).unwrap();
        assert_eq!(
            m4b_editor_core::Project::load(&path)
                .unwrap()
                .filename_template,
            app.project.filename_template
        );
    }
}
