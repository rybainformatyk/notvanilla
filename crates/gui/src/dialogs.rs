//! Okna kolejnych kroków dodawania i usuwania moda.

use egui::{Align, CollapsingHeader, Id, Label, Layout, Modal, RichText, ScrollArea, Ui};
use modnet_catalog::RemoteFile;
use modnet_core::RelPath;
use modnet_core::creator::{self, Details};

use crate::jobs::{Confirm, Describe, Files, Pending, Publish, Step, Variants};
use crate::lang::{tr, tr_join};
use crate::theme::{self, icon, pal};
use crate::toolbox::Plan;
use crate::wait::{Goal, Wait};
use crate::widgets::{self, Btn};

/// Tyle pozycji listy wystarczy do oceny, a okno pozostaje płynne.
const LIST_LIMIT: usize = 100;

pub enum Action {
    Cancel,
    Exclude(RelPath),
    Download(RemoteFile),
    Next(Details),
    Install,
    Publish,
    /// Instaluj mod bez brakującego dodatku.
    Skip,
}

pub fn modal(ctx: &egui::Context, name: &str) -> Modal {
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(24);
    Modal::new(Id::unique(name))
        .frame(frame)
        .backdrop_color(egui::Color32::from_black_alpha(170))
}

pub fn show_step(ctx: &egui::Context, step: &mut Step) -> Option<Action> {
    let response = modal(ctx, "krok").show(ctx, |ui| {
        ui.set_width(560.0);
        match step {
            Step::Files(step) => files(ui, step),
            Step::Variants(step) => variants(ui, step),
            Step::Describe(step) => describe(ui, step),
            Step::Confirm(step) => confirm(ui, step),
            Step::Publish(step) => publish(ui, step),
            Step::Wait(step) => wait(ui, step),
        }
    });
    // Kliknięcie obok nie zamyka okna, żeby nie zgubić wpisanych danych.
    let dismissed = response.should_close() && !response.backdrop_response.clicked();
    response.inner.or(dismissed.then_some(Action::Cancel))
}

pub fn show_removal(ctx: &egui::Context, name: &str) -> Option<bool> {
    let text = format!("{name} zniknie z gry, a oryginalne pliki wrócą na miejsce.");
    ask(ctx, "Usunąć mod?", &text, "Usuń mod")
}

/// Pytanie przed działaniem, którego nie da się łatwo cofnąć.
pub fn ask(ctx: &egui::Context, title: &str, text: &str, confirm: &str) -> Option<bool> {
    let response = modal(ctx, "pytanie").show(ctx, |ui| {
        ui.set_width(420.0);
        ui.heading(tr(title));
        ui.label(tr(text));
        ui.add_space(8.0);
        footer(ui, |ui| {
            if ui.add(Btn::danger(confirm)).clicked() {
                return Some(true);
            }
            ui.add(Btn::ghost("Anuluj")).clicked().then_some(false)
        })
    });
    response.inner.or(response.should_close().then_some(false))
}

/// Co się stanie po otwarciu zestawu innej osoby; `Some(true)` oznacza zgodę.
pub fn show_plan(ctx: &egui::Context, plan: &Plan) -> Option<bool> {
    let response = modal(ctx, "zestaw").show(ctx, |ui| {
        ui.set_width(520.0);
        ui.heading(tr(&format!("Zestaw: {}", plan.name)));
        let wanted = plan.wanted.len();
        if wanted == 0 {
            widgets::note(ui, "Nie ma tu niczego do pobrania.");
        } else {
            widgets::note(
                ui,
                "Mody pobiorą się po kolei. Jeśli któryś wymaga decyzji, program zapyta.",
            );
        }
        ui.add_space(4.0);
        ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            let names = plan.wanted.iter().map(|entry| entry.name.clone());
            let title = format!("Do zainstalowania: {wanted}");
            list(ui, &title, pal().text, true, names);
            let title = format!("Już masz: {}", plan.installed.len());
            list(
                ui,
                &title,
                pal().text,
                false,
                plan.installed.iter().cloned(),
            );
            let title = format!("Nie ma ich w internecie: {}", plan.missing.len());
            list(ui, &title, pal().warn, true, plan.missing.iter().cloned());
        });
        ui.add_space(8.0);
        footer(ui, |ui| {
            let button = Btn::primary("Zainstaluj wszystkie").icon(icon::DOWNLOAD);
            if wanted > 0 && ui.add(button).clicked() {
                return Some(true);
            }
            let close = if wanted > 0 { "Anuluj" } else { "Zamknij" };
            ui.add(Btn::ghost(close)).clicked().then_some(false)
        })
    });
    response.inner.or(response.should_close().then_some(false))
}

/// Pyta o nazwę zestawu; `Some(true)` oznacza zgodę.
pub fn ask_name(ctx: &egui::Context, new: bool, name: &mut String) -> Option<bool> {
    let response = modal(ctx, "nazwa zestawu").show(ctx, |ui| {
        ui.set_width(420.0);
        ui.heading(tr(if new { "Nowy zestaw" } else { "Zmiana nazwy" }));
        if new {
            ui.add(Label::new(theme::weak("Zapamięta mody, które są teraz włączone.")).wrap());
        }
        let label = ui.label(tr("Nazwa zestawu"));
        let field = egui::TextEdit::singleline(name)
            .hint_text(tr("np. Do grania online"))
            .char_limit(40)
            .margin(egui::Margin::symmetric(10, 8))
            .desired_width(f32::INFINITY);
        let field = ui.add(field).labelled_by(label.id);
        let ready = !name.trim().is_empty();
        let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.add_space(8.0);
        footer(ui, |ui| {
            let save = ui.add_enabled(ready, Btn::primary("Zapisz")).clicked();
            if save || entered && ready {
                return Some(true);
            }
            ui.add(Btn::ghost("Anuluj")).clicked().then_some(false)
        })
    });
    let dismissed = response.should_close() && !response.backdrop_response.clicked();
    response.inner.or(dismissed.then_some(false))
}

/// Czekanie na plik pobierany w przeglądarce.
fn wait(ui: &mut Ui, step: &Wait) -> Option<Action> {
    ui.heading(tr(&step.title));
    ui.add(Label::new(tr(&step.text)).wrap());
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add(egui::Spinner::new().size(18.0).color(pal().weak));
        let text = match &step.folder {
            Some(folder) => format!(
                "Czekam na plik w folderze {}. Możesz też upuścić go na to okno.",
                folder.display()
            ),
            None => "Upuść pobrany plik na to okno.".into(),
        };
        ui.add(Label::new(theme::weak(text)).wrap());
    });
    ui.add_space(8.0);
    footer(ui, |ui| {
        let button = Btn::primary("Otwórz stronę ponownie").icon(icon::OPEN);
        if ui.add(button).clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(&step.url));
        }
        let skip = match &step.goal {
            Goal::Addon {
                step: Pending::Mod(_),
                ..
            } => Some("Zainstaluj bez dodatku"),
            Goal::Addon { .. } => Some("Pomiń ten dodatek"),
            Goal::Mod { .. } => None,
        };
        if skip.is_some_and(|text| ui.add(Btn::ghost(text)).clicked()) {
            return Some(Action::Skip);
        }
        ui.add(Btn::ghost("Anuluj"))
            .clicked()
            .then_some(Action::Cancel)
    })
}

fn files(ui: &mut Ui, step: &Files) -> Option<Action> {
    ui.heading(&step.entry.name);
    ui.label(tr("Ten mod ma kilka plików. Wybierz, który zainstalować."));
    let mut chosen = None;
    ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
        for file in &step.files {
            if file_row(ui, file, true) {
                chosen = Some(Action::Download(file.clone()));
            }
        }
    });
    ui.add_space(8.0);
    footer(ui, |ui| {
        ui.add(Btn::ghost("Anuluj"))
            .clicked()
            .then_some(Action::Cancel)
    })
    .or(chosen)
}

/// Plik moda do wyboru; zwraca `true` po kliknięciu pobierania.
pub fn file_row(ui: &mut Ui, file: &RemoteFile, enabled: bool) -> bool {
    let mut clicked = false;
    theme::card().show(ui, |ui| {
        ui.horizontal(|ui| {
            widgets::icon(ui, icon::ARCHIVE, 22.0, pal().weak);
            ui.add_space(4.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let button = Btn::primary("Pobierz")
                    .label(format!("Pobierz: {}", file.name))
                    .small();
                clicked = ui.add_enabled(enabled, button).clicked();
                ui.label(theme::weak(size(file.size)));
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add(Label::new(theme::bold(&file.name, 15.0)).truncate());
                    if !file.description.is_empty() {
                        let text = theme::weak(&file.description).small();
                        ui.add(Label::new(text).wrap());
                    }
                });
            });
        });
    });
    clicked
}

pub fn size(bytes: u64) -> String {
    let megabytes = bytes as f64 / (1024.0 * 1024.0);
    if megabytes < 0.1 {
        format!("{} KB", bytes.div_ceil(1024))
    } else {
        format!("{megabytes:.1} MB")
    }
}

fn variants(ui: &mut Ui, step: &Variants) -> Option<Action> {
    ui.heading(tr("Mod ma kilka wariantów"));
    ui.label(tr(&format!(
        "W archiwum jest kilka wersji pliku {}. Wybierz folder, którego nie chcesz instalować.",
        step.file
    )));
    for dir in &step.excluded {
        ui.colored_label(pal().weak, tr(&format!("Już pominięty: {dir}")));
    }
    ui.add_space(4.0);
    for dir in &step.options {
        let text = format!("Pomiń: {dir}");
        if ui.add(Btn::secondary(&text).icon(icon::CLOSE)).clicked() {
            return Some(Action::Exclude(dir.clone()));
        }
    }
    ui.add_space(8.0);
    footer(ui, |ui| {
        ui.add(Btn::ghost("Anuluj"))
            .clicked()
            .then_some(Action::Cancel)
    })
}

fn describe(ui: &mut Ui, step: &mut Describe) -> Option<Action> {
    ui.heading(tr("Rozpoznano mod"));
    ui.colored_label(pal().weak, tr("Sprawdź nazwę i listę plików."));
    ui.add_space(4.0);
    egui::Grid::new("dane moda")
        .num_columns(2)
        .spacing([12.0, 8.0])
        .show(ui, |ui| {
            for (label, value) in [
                ("Nazwa", &mut step.name),
                ("Autor (opcjonalnie)", &mut step.author),
                ("Wersja", &mut step.version),
            ] {
                let label = ui.label(tr(label));
                let field = egui::TextEdit::singleline(value)
                    .margin(egui::Margin::symmetric(10, 8))
                    .desired_width(380.0);
                ui.add(field).labelled_by(label.id);
                ui.end_row();
            }
        });
    ui.add_space(4.0);
    if let Some(warning) = step.draft.warning() {
        widgets::strip(ui, icon::WARNING, pal().warn, warning);
    }
    ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
        let files = &step.draft.files;
        list(
            ui,
            &format!("Pliki do zainstalowania: {}", files.len()),
            pal().text,
            true,
            files.iter().map(|(_, to)| to.to_string()),
        );
        let skipped = &step.draft.skipped;
        list(
            ui,
            &format!("Pominięte pliki: {}", skipped.len()),
            pal().warn,
            true,
            skipped
                .iter()
                .map(|(path, reason)| format!("{path} ({})", tr(&reason.to_string()))),
        );
    });
    let version = creator::lenient_version(&step.version);
    if version.is_none() {
        ui.colored_label(pal().danger, tr("Wersja powinna wyglądać jak 1.2.3"));
    }
    let name = step.name.trim().to_owned();
    if name.is_empty() {
        ui.colored_label(pal().danger, tr("Podaj nazwę moda"));
    }
    ui.add_space(8.0);
    footer(ui, |ui| {
        let ready = version.is_some() && !name.is_empty();
        if ui.add_enabled(ready, Btn::primary("Dalej")).clicked()
            && let Some(version) = version
        {
            let author = step.author.trim();
            return Some(Action::Next(Details {
                id: creator::suggest_id(author, &name),
                name,
                version,
                authors: (!author.is_empty())
                    .then(|| author.to_owned())
                    .into_iter()
                    .collect(),
            }));
        }
        ui.add(Btn::ghost("Anuluj"))
            .clicked()
            .then_some(Action::Cancel)
    })
}

fn confirm(ui: &mut Ui, step: &mut Confirm) -> Option<Action> {
    let manifest = step.package.manifest();
    let preview = &step.preview;
    ui.heading(&manifest.name);
    let mut facts = vec![format!("Wersja {}", manifest.version)];
    if let Some(old) = &preview.updates_from {
        facts.push(format!("teraz masz {old}"));
    }
    if !manifest.authors.is_empty() {
        facts.push(format!("autor: {}", manifest.authors.join(", ")));
    }
    ui.colored_label(pal().weak, tr_join(facts));
    if let Some(publisher) = &step.publisher {
        let text = format!(
            "Opublikował {}. Tego pliku nikt nie sprawdzał.",
            modnet_net::short_npub(publisher)
        );
        widgets::strip(ui, icon::USERS, pal().warn, &text);
    }
    if !manifest.description.is_empty() {
        ui.label(&manifest.description);
    }
    ui.add_space(4.0);

    ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
        let paths = |paths: &[RelPath]| paths.iter().map(|p| p.to_string()).collect::<Vec<_>>();
        list(
            ui,
            &format!("Wszystkie pliki: {}", preview.files.len()),
            pal().text,
            false,
            paths(&preview.files).into_iter(),
        );
        let replaced = &preview.replaces_original;
        list(
            ui,
            &format!(
                "Podmieni oryginalne pliki gry (z kopią): {}",
                replaced.len()
            ),
            pal().text,
            false,
            paths(replaced).into_iter(),
        );
        let conflicts = &preview.conflicts;
        list(
            ui,
            &format!("Przykryje pliki innych modów: {}", conflicts.len()),
            pal().warn,
            true,
            conflicts
                .iter()
                .map(|c| format!("{} (mod {})", c.path, rival_name(&step.rivals, &c.mod_id))),
        );
        let addons = &step.addons;
        list(
            ui,
            &format!("Doinstaluje brakujące dodatki: {}", addons.len()),
            pal().text,
            true,
            addons.iter().cloned(),
        );
        let code = &preview.code;
        list(
            ui,
            &format!("Mod dodaje do gry własny kod: {}", code.len()),
            pal().warn,
            true,
            paths(code).into_iter(),
        );
        for note in &step.notes {
            ui.colored_label(pal().info, tr(note));
        }
    });

    ui.add_space(4.0);
    if !preview.code.is_empty() {
        widgets::strip(
            ui,
            icon::WARNING,
            pal().warn,
            "To nie błąd, tylko ostrzeżenie: kod moda ma w grze pełny dostęp do komputera. \
             Zaznacz poniżej, jeśli ufasz autorowi.",
        );
        ui.checkbox(&mut step.trust, tr("Ufam autorowi tego moda"));
    }
    if !preview.conflicts.is_empty() {
        ui.label(theme::bold(
            "Te mody zmieniają te same pliki. Co zrobić?",
            15.0,
        ));
        let cover = "Przykryj pliki innych modów";
        if ui.checkbox(&mut step.overwrite, tr(cover)).changed() && step.overwrite {
            step.disable_rivals = false;
        }
        let names: Vec<&str> = step.rivals.iter().map(|(_, name)| name.as_str()).collect();
        let disable = format!("Wyłącz na razie: {}", names.join(", "));
        if ui
            .checkbox(&mut step.disable_rivals, tr(&disable))
            .changed()
            && step.disable_rivals
        {
            step.overwrite = false;
        }
    }
    let solved = preview.conflicts.is_empty() || step.overwrite || step.disable_rivals;
    let ready = (preview.code.is_empty() || step.trust) && solved;
    ui.add_space(8.0);
    footer(ui, |ui| {
        if ui
            .add_enabled(ready, Btn::primary("Zainstaluj").icon(icon::DOWNLOAD))
            .clicked()
        {
            return Some(Action::Install);
        }
        ui.add(Btn::ghost("Anuluj"))
            .clicked()
            .then_some(Action::Cancel)
    })
}

fn rival_name<'a>(rivals: &'a [(String, String)], id: &'a str) -> &'a str {
    let found = rivals.iter().find(|(known, _)| known == id);
    found.map_or(id, |(_, name)| name)
}

/// Najdłuższy opis, który mieści się w limitach przekaźników.
const DESCRIPTION_LIMIT: usize = 8000;

fn publish(ui: &mut Ui, step: &mut Publish) -> Option<Action> {
    ui.heading(tr(&format!("Udostępnij: {}", step.name)));
    let mut facts = vec![format!("Wersja {}", step.version)];
    if !step.author.is_empty() {
        facts.push(format!("autor: {}", step.author));
    }
    facts.push(format!("pliki: {}", step.files));
    facts.push(size(step.size));
    facts.push(format!("gry: {}", step.games.join(", ")));
    let facts = RichText::new(tr_join(facts)).color(pal().weak);
    ui.add(Label::new(facts).wrap());
    ui.add_space(4.0);
    let label = ui.label(tr("Opis"));
    ScrollArea::vertical()
        .id_salt("opis")
        .max_height(170.0)
        .show(ui, |ui| {
            let field = egui::TextEdit::multiline(&mut step.description)
                .hint_text(tr("Co mod zmienia i jak go używać"))
                .char_limit(DESCRIPTION_LIMIT)
                .margin(egui::Margin::symmetric(10, 8))
                .desired_rows(6)
                .desired_width(f32::INFINITY);
            ui.add(field).labelled_by(label.id);
        });
    ui.add_space(4.0);
    widgets::strip(
        ui,
        icon::WARNING,
        pal().warn,
        "Publikacja jest publiczna i trwała. Wpis można wycofać, ale kto pobrał mod, może go \
         dalej udostępniać. Inni zobaczą Twój adres IP.",
    );
    ui.checkbox(
        &mut step.rights,
        tr("To mój mod albo mam zgodę autora na udostępnianie"),
    );
    ui.add_space(8.0);
    footer(ui, |ui| {
        let button = Btn::primary("Opublikuj").icon(icon::SHARE);
        if ui.add_enabled(step.rights, button).clicked() {
            return Some(Action::Publish);
        }
        ui.add(Btn::ghost("Anuluj"))
            .clicked()
            .then_some(Action::Cancel)
    })
}

/// Rozwijana lista; pusta nie zajmuje miejsca.
pub fn list(
    ui: &mut Ui,
    title: &str,
    color: egui::Color32,
    open: bool,
    lines: impl ExactSizeIterator<Item = String>,
) {
    let total = lines.len();
    if total == 0 {
        return;
    }
    let id = title.split(':').next().unwrap_or("").to_owned();
    CollapsingHeader::new(RichText::new(tr(title)).color(color))
        .id_salt(id)
        .default_open(open)
        .show(ui, |ui| {
            for line in lines.take(LIST_LIMIT) {
                ui.label(RichText::new(line).color(pal().weak));
            }
            if total > LIST_LIMIT {
                ui.label(tr(&format!("... i jeszcze {}", total - LIST_LIMIT)));
            }
        });
}

pub fn footer<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), 38.0),
        Layout::right_to_left(Align::Center),
        content,
    )
    .inner
}
