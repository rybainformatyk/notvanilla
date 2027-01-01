//! Sieć NotVanilla w oknie: zakładka udostępniania i ustawienia.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use egui::{Align, Context, Label, Layout, ScrollArea, Ui};
use modnet_net::{SharedStatus, check_relay, npub, popular_addons, short_npub};

use super::mine::{mod_row, section};
use super::{App, BOTTOM_SPACE, Notice};
use crate::browse::network_offer;
use crate::dialogs;
use crate::jobs::{self, Job, ModSource, Outcome};
use crate::lang::{self, Language, tr, tr_join};
use crate::protocol::{self, Handler};
use crate::settings::NetworkSettings;
use crate::task::Task;
use crate::theme::{self, icon, pal};
use crate::widgets::{self, Btn};

/// Co tyle odświeżamy liczbę połączeń i wysłanych danych.
const REFRESH: Duration = Duration::from_secs(2);

/// Strona, na której użytkownik Nexus Mods tworzy swój klucz.
const KEY_PAGE: &str = "https://www.nexusmods.com/users/myaccount?tab=api";

/// Udostępniane pliki, odczytywane w tle.
#[derive(Default)]
pub struct Sharing {
    list: Option<Vec<SharedStatus>>,
    task: Option<Task<Vec<SharedStatus>>>,
    asked_at: Option<Instant>,
    popular: Popular,
    /// Mod, którego udostępnianie użytkownik chce zakończyć.
    pub stopping: Option<SharedStatus>,
}

/// Wysyłanie innym popularnych loaderów.
#[derive(Default)]
struct Popular {
    /// Zwraca nazwy tych, których nie udało się udostępnić.
    task: Option<Task<Vec<String>>>,
    done: Arc<AtomicUsize>,
    failed: Vec<String>,
}

impl Sharing {
    pub fn is_busy(&self) -> bool {
        self.list.is_none() && self.task.is_some() || self.popular.task.is_some()
    }

    /// Lista zmieniła się, więc trzeba ją odczytać od razu.
    pub fn refresh(&mut self) {
        self.asked_at = None;
        self.list = None;
        self.task = None;
    }
}

struct LinkOption {
    scheme: &'static str,
    handler: Handler,
    on: bool,
}

/// Otwarte okno ustawień: kopia, którą można porzucić.
pub struct SettingsDialog {
    check_updates: bool,
    backup_saves: bool,
    adult: bool,
    light: bool,
    language: Language,
    /// Klucz API; `None`, gdy program działa bez serwisu Nexus Mods.
    nexus_key: Option<String>,
    /// Przycisk na stronie Nexus Mods nie zadziałał, bo brakuje klucza.
    key_needed: bool,
    /// Linki otwierane przez ten program: rodzaj, stan zapisany w systemie i wybrany.
    links: Vec<LinkOption>,
    has_network: bool,
    network: NetworkSettings,
    relay: String,
    relay_error: Option<String>,
    /// Klucz publiczny; `None`, dopóki sieć jest wyłączona.
    identity: Option<Result<String, String>>,
}

impl App {
    pub(super) fn network_on(&self) -> bool {
        self.network.is_some() && self.settings.network.enabled
    }

    /// Wprowadza w życie nowe ustawienia sieci i je zapisuje.
    pub(super) fn set_network(&mut self, ctx: &Context, settings: NetworkSettings) {
        let was_on = self.network_on();
        self.settings.network = settings;
        self.save_settings();
        self.apply_network(ctx, was_on);
        self.sharing.refresh();
        if let Some(browse) = &mut self.browse {
            browse.reload();
        }
    }

    pub(super) fn apply_network(&mut self, ctx: &Context, was_on: bool) {
        let Some(network) = self.network.clone() else {
            return;
        };
        network.set_config(self.settings.network.config());
        let on = self.network_on();
        if on == was_on {
            return;
        }
        // Start i zatrzymanie trwają chwilę; wynik widać w zakładce udostępniania.
        let _ = Task::spawn(ctx, move || {
            if on {
                network.torrents().resume();
            } else {
                network.torrents().stop();
            }
        });
        if on {
            self.share_popular(ctx);
        }
    }

    /// Pobiera od autorów nowe wydania popularnych loaderów i wysyła je innym.
    fn share_popular(&mut self, ctx: &Context) {
        let settings = &self.settings.network;
        let wanted = settings.popular && settings.sharing && self.network_on();
        let (Some(network), Some(source)) = (self.network.clone(), self.releases.clone()) else {
            return;
        };
        if !wanted || self.sharing.popular.task.is_some() {
            return;
        }
        let addons = popular_addons(&self.profiles);
        let done = Arc::new(AtomicUsize::new(0));
        self.sharing.popular = Popular {
            done: done.clone(),
            task: Some(Task::spawn(ctx, move || {
                let mut failed = Vec::new();
                for addon in addons {
                    if network.share_addon(&*source, &addon).is_err() {
                        failed.push(addon.name);
                    }
                    done.fetch_add(1, Ordering::Relaxed);
                }
                failed
            })),
            failed: Vec::new(),
        };
    }

    fn set_popular(&mut self, ctx: &Context, on: bool) {
        self.settings.network.popular = on;
        // Bez zgody na wysyłanie pobranych plików ten przełącznik nic by nie dał.
        self.settings.network.sharing |= on;
        self.save_settings();
        let Some(network) = self.network.clone() else {
            return;
        };
        network.set_config(self.settings.network.config());
        self.sharing.popular = Popular::default();
        if on {
            self.share_popular(ctx);
            return;
        }
        self.job = Some(Job::spawn(
            ctx,
            "Kończę udostępnianie",
            true,
            move || {
                network
                    .stop_sharing_addons()
                    .map(|()| Outcome::Done("Nie wysyłasz już popularnych loaderów.".into()))
            },
        ));
    }

    fn popular_card(&mut self, ui: &mut Ui) {
        if self.releases.is_none() {
            return;
        }
        let popular = &mut self.sharing.popular;
        if let Some(result) = popular.task.as_ref().and_then(Task::poll) {
            popular.task = None;
            popular.failed = result.unwrap_or_default();
            self.sharing.refresh();
        }
        let popular = &self.sharing.popular;
        let addons = popular_addons(&self.profiles);
        let working = popular.task.is_some();
        let idle = !self.is_working() && !working;
        let on = self.settings.network.popular && self.settings.network.sharing;
        let (mut clicked, mut retry) = (false, false);
        theme::card().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.add_enabled_ui(idle, |ui| {
                let mut value = on;
                option(
                    ui,
                    &mut value,
                    "Wysyłaj innym popularne loadery",
                    "Program pobierze je od autorów (około 120 MB), będzie je aktualizował \
                     i wysyłał innym, gdy NotVanilla jest włączony.",
                );
                clicked = value != on;
            });
            ui.add_space(4.0);
            if working {
                let done = popular.done.load(Ordering::Relaxed);
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(14.0).color(pal().weak));
                    ui.label(theme::weak(format!("Gotowe: {done} z {}", addons.len())).small());
                });
                ui.ctx().request_repaint_after(Duration::from_millis(300));
            } else if !popular.failed.is_empty() {
                let text = format!("Nie udało się: {}", popular.failed.join(", "));
                ui.add(Label::new(egui::RichText::new(tr(&text)).color(pal().warn)).wrap());
                let button = Btn::secondary("Spróbuj ponownie").icon(icon::RETRY).small();
                retry = ui.add_enabled(idle, button).clicked();
            } else {
                let mut names: Vec<&str> = addons.iter().map(|a| a.name.as_str()).collect();
                // Wersje tego samego loadera dla gier 32- i 64-bitowych to osobne pliki.
                names.sort_by_key(|name| name.to_lowercase());
                names.dedup();
                ui.add(Label::new(theme::weak(names.join(", ")).small()).wrap());
            }
        });
        if clicked {
            self.set_popular(ui.ctx(), !on);
        } else if retry {
            self.share_popular(ui.ctx());
        }
    }

    pub(super) fn enable_network(&mut self, ctx: &Context) {
        let settings = NetworkSettings {
            enabled: true,
            // Zgodę na to obejmuje opis pod przyciskiem.
            sharing: true,
            ..self.settings.network.clone()
        };
        self.set_network(ctx, settings);
    }

    /// Przygotowuje mod do publikacji.
    pub(super) fn share_file(&mut self, ctx: &Context, path: PathBuf) {
        if !self.network_on() {
            self.notice = Some(Notice::error("Najpierw włącz sieć NotVanilla."));
            return;
        }
        self.open_mod(ctx, ModSource::to_publish(path), Vec::new());
    }

    // ---- zakładka ----

    pub(super) fn sharing_tab(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if !self.network_on() {
            if network_offer(ui) {
                self.enable_network(&ctx);
            }
            return;
        }
        self.poll_sharing(&ctx);
        let idle = !self.is_working();
        ui.add_space(6.0);
        ui.label(egui::RichText::new(tr("Udostępnianie")).font(theme::title(40.0)));
        ui.horizontal(|ui| {
            let button = Btn::primary("Udostępnij mod").icon(icon::SHARE);
            if ui.add_enabled(idle, button).clicked() {
                let title = tr("Mod do udostępnienia").into_owned();
                self.job = Some(Job::spawn(
                    &ctx,
                    "Czekam na wybór pliku",
                    false,
                    move || {
                        let dialog = rfd::FileDialog::new()
                            .set_title(title)
                            .add_filter("Archiwa", &["zip", "ZIP", "7z", "7Z", "rar", "RAR"]);
                        Ok::<_, String>(Outcome::PickedShare(dialog.pick_file()))
                    },
                ));
            }
            ui.label(theme::weak("albo upuść tutaj plik lub folder"));
        });
        ui.add_space(4.0);
        self.popular_card(ui);
        let mut stopping = None;
        ScrollArea::vertical()
            .id_salt("udostepniane")
            .auto_shrink(false)
            .show(ui, |ui| {
                let Some(list) = &self.sharing.list else {
                    return;
                };
                if list.is_empty() {
                    widgets::empty_state(
                        ui,
                        icon::SHARE,
                        "Niczego nie udostępniasz",
                        "Wybierz swój mod, a program zrobi z niego paczkę i ogłosi ją w sieci. \
                         Inni pobiorą ją, gdy NotVanilla jest u Ciebie włączony.",
                    );
                    return;
                }
                let (own, others): (Vec<_>, Vec<_>) =
                    list.iter().partition(|s| s.shared.event_id.is_some());
                for (title, group) in [
                    ("Twoje publikacje", own),
                    ("Pobrane, wysyłane dalej", others),
                ] {
                    if group.is_empty() {
                        continue;
                    }
                    section(ui, title);
                    for status in group {
                        if shared_row(ui, status, idle) {
                            stopping = Some(status.clone());
                        }
                    }
                }
                ui.add_space(BOTTOM_SPACE);
            });
        if stopping.is_some() {
            self.sharing.stopping = stopping;
        }
    }

    fn poll_sharing(&mut self, ctx: &Context) {
        let Some(network) = self.network.clone() else {
            return;
        };
        let sharing = &mut self.sharing;
        if let Some(result) = sharing.task.as_ref().and_then(Task::poll) {
            sharing.task = None;
            sharing.list = Some(result.unwrap_or_default());
        }
        let due = sharing.asked_at.is_none_or(|at| at.elapsed() >= REFRESH);
        if due && sharing.task.is_none() {
            sharing.asked_at = Some(Instant::now());
            sharing.task = Some(Task::spawn(ctx, move || network.torrents().status()));
        }
        ctx.request_repaint_after(REFRESH);
    }

    /// Pytanie o zakończenie udostępniania. Zwraca `true`, gdy jest otwarte.
    pub(super) fn stop_sharing_dialog(&mut self, ctx: &Context) -> bool {
        let Some(status) = &self.sharing.stopping else {
            return false;
        };
        let name = &status.shared.name;
        let (title, text, confirm) = if status.shared.event_id.is_some() {
            (
                "Wycofać publikację?",
                format!(
                    "{name} zniknie z katalogu i przestaniesz go wysyłać. Osoby, które mają ten \
                     plik, mogą go nadal udostępniać."
                ),
                "Wycofaj",
            )
        } else {
            (
                "Przestać udostępniać?",
                format!(
                    "Przestaniesz wysyłać {name} innym, a kopia pliku zniknie z dysku. \
                     Zainstalowany mod zostaje."
                ),
                "Przestań udostępniać",
            )
        };
        match dialogs::ask(ctx, title, &text, confirm) {
            Some(true) => {
                let shared = status.shared.clone();
                self.sharing.stopping = None;
                if let Some(network) = self.network.clone() {
                    self.job = Some(Job::spawn(
                        ctx,
                        "Kończę udostępnianie",
                        true,
                        move || {
                            network.unpublish(&shared).map(|()| {
                                Outcome::Done(format!("Nie udostępniasz już: {}", shared.name))
                            })
                        },
                    ));
                }
            }
            Some(false) => self.sharing.stopping = None,
            None => {}
        }
        true
    }

    pub(super) fn publish(&mut self, ctx: &Context, step: jobs::Publish) {
        let Some(network) = self.network.clone() else {
            return;
        };
        self.notice = None;
        self.job = Some(Job::spawn(ctx, "Publikuję mod", true, move || {
            // Całość, a nie sama ścieżka: inaczej folder z paczką zniknąłby przed publikacją.
            let step = step;
            network
                .publish(&step.source.path, step.description.trim())
                .map(Outcome::Published)
        }));
    }

    // ---- ustawienia ----

    pub(super) fn open_settings(&mut self) {
        // Klucz powstaje dopiero, gdy użytkownik zgodził się na sieć.
        let identity = self.network.as_ref().filter(|_| self.network_on());
        let identity = identity.map(|network| {
            let identity = network.identity().map_err(|e| e.to_string())?;
            Ok(npub(&identity.public_key()))
        });
        let key = self.settings.nexus_key.clone().unwrap_or_default();
        self.settings_dialog = Some(SettingsDialog {
            check_updates: self.settings.check_updates,
            backup_saves: self.settings.backup_saves,
            adult: self.settings.adult,
            light: self.settings.light,
            language: self.settings.language,
            nexus_key: self.nexus.is_some().then_some(key),
            key_needed: false,
            links: self.link_options(),
            has_network: self.network.is_some(),
            network: self.settings.network.clone(),
            relay: String::new(),
            relay_error: None,
            identity,
        });
    }

    /// Prosi o klucz w samych ustawieniach, bo komunikat zostałby zasłonięty ich oknem.
    pub(super) fn ask_for_key(&mut self) {
        if self.settings_dialog.is_none() {
            self.open_settings();
        }
        if let Some(dialog) = &mut self.settings_dialog {
            dialog.key_needed = true;
        }
    }

    /// W Linuksie o linkach decyduje pulpit, a bez dostępu do systemu nie ma czego zmieniać.
    fn link_options(&self) -> Vec<LinkOption> {
        if !cfg!(windows) || !self.tools.system {
            return Vec::new();
        }
        let options = protocol::SCHEMES.into_iter().map(|scheme| {
            let handler = protocol::handler(scheme);
            LinkOption {
                scheme,
                on: handler == Handler::Us,
                handler,
            }
        });
        options.collect()
    }

    /// Zwraca `true`, gdy okno ustawień jest otwarte.
    pub(super) fn settings_window(&mut self, ctx: &Context) -> bool {
        let Some(dialog) = &mut self.settings_dialog else {
            return false;
        };
        let response = dialogs::modal(ctx, "ustawienia").show(ctx, |ui| {
            ui.set_width(600.0);
            ui.heading(tr("Ustawienia"));
            let limit = (ctx.content_rect().height() - 220.0).max(180.0);
            ScrollArea::vertical()
                .max_height(limit)
                .show(ui, |ui| dialog.show(ui));
            ui.add_space(10.0);
            dialogs::footer(ui, |ui| {
                if ui.add(Btn::primary("Zapisz")).clicked() {
                    return Some(true);
                }
                ui.add(Btn::ghost("Anuluj")).clicked().then_some(false)
            })
        });
        let dismissed = response.should_close() && !response.backdrop_response.clicked();
        match response.inner.or(dismissed.then_some(false)) {
            Some(true) => {
                let settings = dialog.network.clone();
                let key = dialog.nexus_key.take();
                let options = (dialog.check_updates, dialog.backup_saves, dialog.adult);
                let look = (dialog.light, dialog.language);
                let links = std::mem::take(&mut dialog.links);
                self.settings_dialog = None;
                for link in links {
                    if link.on != (link.handler == Handler::Us)
                        && let Err(error) = protocol::set(link.scheme, link.on)
                    {
                        self.notice = Some(Notice::error(error));
                    }
                }
                if let Some(key) = key {
                    self.set_nexus_key(ctx, key.trim());
                }
                let known = &mut self.settings;
                if options != (known.check_updates, known.backup_saves, known.adult)
                    || look != (known.light, known.language)
                {
                    (known.check_updates, known.backup_saves, known.adult) = options;
                    (known.light, known.language) = look;
                    self.tools.backup_saves = options.1;
                    lang::set(look.1);
                    theme::set_look(ctx, look.0);
                    self.save_settings();
                }
                if settings != self.settings.network {
                    self.set_network(ctx, settings);
                }
            }
            Some(false) => self.settings_dialog = None,
            None => {}
        }
        true
    }
}

impl App {
    fn set_nexus_key(&mut self, ctx: &Context, key: &str) {
        let key = (!key.is_empty()).then(|| key.to_owned());
        let Some(nexus) = self
            .nexus
            .clone()
            .filter(|_| key != self.settings.nexus_key)
        else {
            return;
        };
        nexus.set_key(key.clone());
        self.settings.nexus_key.clone_from(&key);
        self.notice = None;
        self.save_settings();
        let Some(key) = key else {
            return;
        };
        self.job = Some(Job::spawn(ctx, "Sprawdzam klucz", false, move || {
            nexus.account(&key).map(|account| {
                let effect = if account.premium {
                    "mody z Nexus Mods pobiorą się same"
                } else {
                    "to konto nie ma Premium, więc pliki nadal pobierasz przyciskiem na stronie"
                };
                Outcome::Done(format!("Nexus Mods, konto {}: {effect}.", account.name))
            })
        }));
    }
}

impl SettingsDialog {
    fn show(&mut self, ui: &mut Ui) {
        if self.key_needed {
            let text = "Żeby pobierać przyciskiem ze strony, wpisz niżej klucz API z Nexus Mods. \
                        Darmowe konto wystarczy. Potem kliknij przycisk na stronie jeszcze raz.";
            ui.colored_label(pal().danger, tr(text));
        }
        section(ui, "Wygląd");
        ui.horizontal(|ui| {
            let options = [(false, "Ciemny"), (true, "Jasny")];
            if let Some(light) = widgets::segmented(ui, self.light, &options) {
                self.light = light;
            }
            ui.add_space(8.0);
            // Nazwy języków nie są tłumaczone, żeby każdy znalazł swój.
            let options = [(Language::Polish, "Polski"), (Language::English, "English")];
            if let Some(language) = widgets::segmented(ui, self.language, &options) {
                self.language = language;
            }
        });
        section(ui, "Mody");
        option(
            ui,
            &mut self.check_updates,
            "Sam sprawdzaj aktualizacje",
            "Dotyczy modów i samego programu. Nic nie instaluje się, dopóki nie klikniesz.",
        );
        option(
            ui,
            &mut self.backup_saves,
            "Rób kopię zapisów gry przed instalacją moda",
            "Wrócisz do niej w Narzędziach, gdy mod zepsuje zapis.",
        );
        option(
            ui,
            &mut self.adult,
            "Pokazuj mody dla dorosłych (18+)",
            "Dotyczy GameBanana i Nexus Mods. Włączając, potwierdzasz, że masz ukończone 18 lat.",
        );
        self.nexus(ui);
        self.links(ui);
        if self.has_network {
            self.network(ui);
        }
        ui.add_space(14.0);
        let about = concat!(
            "NotVanilla ",
            env!("CARGO_PKG_VERSION"),
            ", program od Pineapple"
        );
        ui.label(theme::weak(about).small());
    }

    fn network(&mut self, ui: &mut Ui) {
        section(ui, "Sieć NotVanilla");
        for (value, title, text) in [
            (
                &mut self.network.enabled,
                "Korzystaj z sieci NotVanilla",
                "Mody i loadery pobierasz najpierw od innych graczy, a dopiero potem ze stron. \
                 Inni uczestnicy zobaczą Twój adres IP, a w trakcie pobierania wysyłasz im \
                 fragmenty pliku.",
            ),
            (
                &mut self.network.sharing,
                "Udostępniaj dalej pobrane mody i loadery",
                "Dzięki temu inni nie muszą pobierać ich ze stron. Zajmuje miejsce i łącze. \
                 Dotyczy kolejnych pobrań.",
            ),
            (
                &mut self.network.upnp,
                "Otwórz port w routerze (UPnP)",
                "Ułatwia innym połączenie z Tobą. Działa po ponownym uruchomieniu programu.",
            ),
        ] {
            option(ui, value, title, text);
        }
        self.relays(ui);
        self.identity(ui);
        self.blocked(ui);
    }

    fn nexus(&mut self, ui: &mut Ui) {
        let Some(key) = &mut self.nexus_key else {
            return;
        };
        section(ui, "Nexus Mods");
        let label = ui.label(tr("Osobisty klucz API (opcjonalnie)"));
        ui.horizontal(|ui| {
            let field = egui::TextEdit::singleline(key)
                .password(true)
                .margin(egui::Margin::symmetric(10, 8))
                .desired_width(ui.available_width() - 190.0);
            ui.add(field).labelled_by(label.id);
            let button = Btn::secondary("Skąd go wziąć").icon(icon::OPEN);
            if ui.add(button).clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(KEY_PAGE));
            }
        });
        let text = "Z kontem Premium program pobiera mody sam. Bez klucza otwiera stronę moda, \
                    a Ty klikasz na niej pobieranie. Klucz zostaje tylko na tym komputerze. Nikomu \
                    go nie dawaj.";
        ui.add(Label::new(theme::weak(text).small()).wrap());
    }

    fn links(&mut self, ui: &mut Ui) {
        if self.links.is_empty() {
            return;
        }
        section(ui, "Linki w przeglądarce");
        for link in &mut self.links {
            let (title, text) = if link.scheme == "nxm" {
                (
                    "Pobieraj przyciskiem „Mod Manager Download”",
                    "Klikasz go na stronie Nexus Mods, a mod trafia prosto do programu. Wymaga \
                     klucza API, ale darmowe konto wystarczy.",
                )
            } else {
                (
                    "Otwieraj linki do zestawów modów",
                    "Kliknięcie linku od znajomego od razu pokazuje zestaw w tym programie.",
                )
            };
            option(ui, &mut link.on, title, text);
            if let Handler::Other(name) = &link.handler {
                let text = format!("Teraz te linki otwiera inny program: {name}");
                ui.label(theme::weak(&text).small());
            }
        }
    }

    fn relays(&mut self, ui: &mut Ui) {
        section(ui, "Przekaźniki Nostr");
        ui.label(theme::weak("Serwery, na których leży katalog modów.").small());
        let mut removed = None;
        for (index, relay) in self.network.relays.iter().enumerate() {
            row(ui, relay, |ui| {
                let button = Btn::remove("Usuń")
                    .label(format!("Usuń przekaźnik {relay}"))
                    .icon(icon::TRASH)
                    .small()
                    .icon_only();
                if ui.add(button).clicked() {
                    removed = Some(index);
                }
            });
        }
        if let Some(index) = removed {
            self.network.relays.remove(index);
        }
        ui.horizontal(|ui| {
            let field = egui::TextEdit::singleline(&mut self.relay)
                .hint_text(tr("wss://adres"))
                .margin(egui::Margin::symmetric(10, 8))
                .desired_width(ui.available_width() - 120.0);
            let response = ui.add(field);
            let entered = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let button = Btn::secondary("Dodaj").icon(icon::PLUS);
            if ui.add(button).clicked() || entered {
                self.add_relay();
            }
        });
        if let Some(error) = &self.relay_error {
            ui.colored_label(pal().danger, tr(error));
        }
    }

    fn add_relay(&mut self) {
        let relay = self.relay.trim().trim_end_matches('/').to_owned();
        self.relay_error = check_relay(&relay).err();
        if self.relay_error.is_none() {
            if !self.network.relays.contains(&relay) {
                self.network.relays.push(relay);
            }
            self.relay.clear();
        }
    }

    fn identity(&self, ui: &mut Ui) {
        let Some(identity) = &self.identity else {
            return;
        };
        section(ui, "Twój klucz wydawcy");
        match identity {
            Ok(key) => {
                row(ui, key, |ui| {
                    let button = Btn::ghost("Kopiuj klucz")
                        .icon(icon::COPY)
                        .small()
                        .icon_only();
                    if ui.add(button).clicked() {
                        ui.ctx().copy_text(key.clone());
                    }
                });
                let text = "Po nim inni poznają Twoje mody. Klucz prywatny leży w pliku nostr.key \
                            w folderze ustawień. Zrób jego kopię i nikomu go nie dawaj: bez niego \
                            nie wydasz aktualizacji.";
                ui.add(Label::new(theme::weak(text).small()).wrap());
            }
            Err(error) => {
                ui.colored_label(pal().danger, tr(error));
            }
        }
    }

    fn blocked(&mut self, ui: &mut Ui) {
        if self.network.blocked.is_empty() {
            return;
        }
        section(ui, "Ukryci wydawcy");
        let mut shown = None;
        for (index, key) in self.network.blocked.iter().enumerate() {
            let name = short_npub(key);
            row(ui, &name, |ui| {
                let button = Btn::ghost("Pokaż znowu")
                    .label(format!("Pokaż znowu {name}"))
                    .small();
                if ui.add(button).clicked() {
                    shown = Some(index);
                }
            });
        }
        if let Some(index) = shown {
            self.network.blocked.remove(index);
        }
    }
}

/// Opcja z przełącznikiem i wyjaśnieniem.
fn option(ui: &mut Ui, value: &mut bool, title: &str, text: &str) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::switch(ui, *value, title).clicked() {
                *value = !*value;
            }
            ui.add_space(12.0);
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(theme::bold(title, 15.0));
                ui.add(Label::new(theme::weak(text).small()).wrap());
            });
        });
    });
}

/// Tekst z przyciskiem po prawej.
fn row(ui: &mut Ui, text: &str, button: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            button(ui);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(Label::new(text).truncate());
            });
        });
    });
}

/// Wiersz udostępnianego moda; zwraca `true`, gdy użytkownik chce skończyć.
fn shared_row(ui: &mut Ui, status: &SharedStatus, idle: bool) -> bool {
    let shared = &status.shared;
    let mut facts = Vec::new();
    if !shared.version.is_empty() {
        facts.push(format!("Wersja {}", shared.version));
    }
    if status.active {
        let uploaded = dialogs::size(status.uploaded);
        facts.push(dialogs::size(shared.size));
        facts.push(format!("wysłano od uruchomienia: {uploaded}"));
        facts.push(format!("połączenia: {}", status.peers));
    } else {
        facts.push("teraz niedostępny dla innych".into());
    }
    let info = tr_join(facts);
    let mut stop = false;
    let cover = crate::art::placeholder(ui.ctx(), &shared.mod_id);
    mod_row(
        ui,
        &cover,
        Some(&shared.name),
        &shared.name,
        Some(&info),
        |ui| {
            let text = if shared.event_id.is_some() {
                "Wycofaj publikację"
            } else {
                "Zakończ"
            };
            let button = Btn::remove(text).icon(icon::CLOSE).small();
            stop = ui.add_enabled(idle, button).clicked();
        },
    );
    stop
}
