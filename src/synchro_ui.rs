//! Interface de la synchro (`synchro.rs`) : réglage, section de la barre latérale, menus, fenêtres
//! (invitation, rejoindre, appareils, remonter le temps, conflits), pastilles et auteur des fichiers.

use crate::app::{Action, App};
use crate::synchro::{self, ConflictInfo, Hub, Invite, Msg, Net, OpenInvite, Resolve, Versions};
use egui::{Align2, Color32, RichText, Ui, vec2};
use socle::icons::Icon;
use socle::tr;
use std::path::{Path, PathBuf};

/// Actions de la synchro, appliquées après le dessin.
#[derive(Clone, Debug)]
pub enum SyncAct {
    AddFolder(PathBuf),
    Remove(String),
    Invite(String),
    Devices(String),
    Versions(String),
    Conflicts(String),
    Ignore { folder: String, rel: String, on: bool },
    Prio { folder: String, rel: String },
    /// Déplacer un dossier dans un dossier synchronisé, raccourci laissé sur place.
    MoveInto { src: PathBuf, dest: PathBuf },
    Join,
}

/// Fenêtre de synchro ouverte.
pub enum SyncWin {
    Invite { label: String, code: String },
    Join { code: String, path: String, err: String },
    Devices { folder: String, add: String },
    Versions { folder: String, data: Option<Result<Versions, String>>, hours: f32 },
    Conflicts { folder: String },
    ConfirmRemove { folder: String, label: String },
    ConfirmMove { src: PathBuf, dest: PathBuf },
    /// Mode dépôt : choisir les données hors Git à partager.
    Repo { path: PathBuf, items: Option<Result<Vec<synchro::RepoItem>, String>>, checked: std::collections::HashSet<String> },
}

/// État de la synchro dans l'app.
#[derive(Default)]
pub struct SyncState {
    pub hub: Option<Hub>,
    pub snap: Option<synchro::Snapshot>,
    /// « Démarrage… », « Arrêtée : … ».
    pub status: String,
    pub win: Option<SyncWin>,
    /// Auteur par fichier (cache, demandé une fois par fichier affiché).
    pub authors: std::collections::HashMap<PathBuf, String>,
    /// Conflits par dossier.
    pub conflicts: std::collections::HashMap<String, Vec<ConflictInfo>>,
    /// Demandes de connexion refusées ou ignorées pendant cette session.
    pub dismissed: std::collections::HashSet<String>,
    /// État précédent de chaque dossier (pour chercher les conflits à la fin d'une synchro).
    last_state: std::collections::HashMap<String, String>,
}

fn label_state(f: &synchro::Folder, online: usize) -> (String, bool) {
    let busy = f.need_files > 0 || matches!(f.state.as_str(), "syncing" | "sync-preparing" | "scanning" | "sync-waiting" | "scan-waiting");
    if !f.error.is_empty() || f.state == "error" {
        return (tr!("Erreur : {e}", e = if f.error.is_empty() { tr!("voir Syncthing") } else { f.error.as_str() }), false);
    }
    if f.state == "paused" {
        return (tr!("En pause").into(), false);
    }
    if busy {
        if f.need_bytes > 0 {
            return (tr!("Synchronisation… · {taille} restants", taille = crate::fsx::human_size(f.need_bytes)), true);
        }
        return (tr!("Synchronisation…").into(), true);
    }
    if f.devices.is_empty() {
        return (tr!("Prêt · invite quelqu’un").into(), false);
    }
    if online == 0 {
        return (tr!("À jour ici · aucun autre PC connecté").into(), false);
    }
    (tr!("À jour · {n} PC connecté|À jour · {n} PC connectés", n = online), false)
}

impl App {
    /// Au lancement : relance la synchro si elle est active (jamais en mode test).
    pub fn sync_boot(&mut self) {
        if self.s.sync && !socle::testmode::enabled() {
            self.sync.status = tr!("Démarrage…").into();
            self.sync.hub = Some(Hub::start(synchro::dir(), Net::Internet, crate::app::ctx_commun(&self.ctx)));
            // Chemin de l'exe réinscrit au besoin (déplacé, nouvelle version), hors du fil de l'UI.
            std::thread::spawn(|| synchro::set_autostart(true));
        }
    }

    /// Active ou coupe la synchro automatique.
    pub fn set_sync(&mut self, on: bool) {
        if !self.principale {
            self.sync_demandee = Some(on); // (un seul suivi : la première fenêtre s'en charge)
            return;
        }
        if on && crate::winx::virtualized() {
            self.toast(tr!("Files a été lancé depuis une autre app (conteneur) : relance-le depuis le menu Démarrer pour activer la synchro"), true);
            self.s.sync = false;
            return;
        }
        self.s.sync = on;
        if on {
            self.sync.status = tr!("Installation de Syncthing (14 Mo, une seule fois)…").into();
            self.sync.hub = Some(Hub::start(synchro::dir(), Net::Internet, crate::app::ctx_commun(&self.ctx)));
            if let Err(e) = synchro::set_autostart(true) {
                self.toast(tr!("Synchro active, mais pas au démarrage de Windows : {e}", e = e), true);
            }
        } else {
            if let Some(api) = self.sync.hub.as_ref().and_then(|h| h.api()) {
                std::thread::spawn(move || synchro::shutdown(&api));
            }
            let _ = synchro::set_autostart(false);
            self.sync = SyncState::default();
            self.toast(tr!("Synchro coupée. Les fichiers restent en place ; la réactiver reprend là où elle en était."), false);
        }
    }

    /// Fenêtre de plus : reprend l'état de la synchro suivi par la première.
    pub fn suivre_synchro(&mut self, premiere: &App) {
        let s = &premiere.sync;
        match (&s.hub, &self.sync.hub) {
            (Some(h), None) => self.sync.hub = Some(h.passif()),
            (None, Some(_)) => self.sync = SyncState::default(),
            _ => {}
        }
        self.sync.status = s.status.clone();
        self.sync.snap = s.snap.clone();
        self.sync.conflicts = s.conflicts.clone();
    }

    /// Vide les messages du fil de suivi (à chaque image, coût nul sans message).
    pub fn tick_sync(&mut self) {
        let Some(hub) = &self.sync.hub else { return };
        let msgs: Vec<Msg> = hub.rx.try_iter().collect();
        for m in msgs {
            match m {
                Msg::Ready => self.sync.status.clear(),
                Msg::Down(e) => self.sync.status = tr!("Arrêtée : {e}", e = e),
                Msg::Done(m, err) => {
                    self.toast(m, err);
                    self.sync_refresh_conflicts(None);
                }
                Msg::Author(p, a) => {
                    self.sync.authors.insert(p, a);
                }
                Msg::Versions(f, r) => {
                    if let Some(SyncWin::Versions { folder, data, .. }) = &mut self.sync.win {
                        if *folder == f {
                            *data = Some(r);
                        }
                    }
                }
                Msg::Conflicts(f, list) => {
                    self.sync.conflicts.insert(f, list);
                }
                Msg::RepoItems(p, r) => {
                    if let Some(SyncWin::Repo { path, items, checked }) = &mut self.sync.win {
                        if *path == p {
                            if let Ok(list) = &r {
                                *checked = list.iter().filter(|i| i.suggested).map(|i| i.rel.clone()).collect();
                            }
                            *items = Some(r);
                        }
                    }
                }
                Msg::Arrived(n, bytes, by, name) => {
                    let from = self.sync.snap.as_ref().map(|s| s.device_name(&by)).unwrap_or(by);
                    let size = crate::fsx::human_size(bytes);
                    self.toast(
                        if n == 1 {
                            tr!("Reçu de {appareil} : {nom} ({taille})", appareil = from, nom = name, taille = size)
                        } else {
                            tr!("{n} fichiers reçus de {appareil} ({taille}), dont {nom}", n = n, appareil = from, taille = size, nom = name)
                        },
                        false,
                    );
                }
                Msg::Snap(s) => {
                    self.sync.status.clear();
                    // Fin d'une synchro : on cherche les copies de conflit de ce dossier.
                    let mut done = Vec::new();
                    for f in &s.folders {
                        let prev = self.sync.last_state.insert(f.id.clone(), f.state.clone());
                        if prev.as_deref() != Some(f.state.as_str()) && f.state == "idle" {
                            done.push(f.id.clone());
                        }
                    }
                    // Les fichiers qui viennent d'arriver changent d'auteur.
                    self.sync.authors.clear();
                    self.sync.snap = Some(*s);
                    for id in done {
                        self.sync_refresh_conflicts(Some(&id));
                    }
                }
            }
        }
        let now = synchro::now();
        self.s.sync_invites.retain(|i| i.expires > now);
    }

    fn sync_refresh_conflicts(&self, only: Option<&str>) {
        let (Some(hub), Some(snap)) = (&self.sync.hub, &self.sync.snap) else { return };
        for f in snap.folders.iter().filter(|f| only.is_none_or(|o| o == f.id)) {
            let (id, path, tx, ctx) = (f.id.clone(), f.path.clone(), hub.tx.clone(), self.ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(Msg::Conflicts(id, synchro::conflict_infos(&path)));
                ctx.request_repaint();
            });
        }
    }

    /// Pastille d'état d'un fichier d'un dossier synchronisé.
    pub fn sync_badge(&self, path: &Path) -> Option<(Icon, Color32)> {
        let snap = self.sync.snap.as_ref()?;
        let (f, rel) = snap.folder_of(path)?;
        let p = self.pal;
        let name = path.file_name()?.to_string_lossy();
        if name == ".stfolder" || name == ".stversions" || name == ".stignore" {
            return None;
        }
        if name.contains(".sync-conflict-") {
            return Some((Icon::Warning, p.del));
        }
        if f.ignores.iter().any(|i| i.eq_ignore_ascii_case(&synchro::ignore_pattern(&rel))) {
            return Some((Icon::Block, p.muted));
        }
        if !synchro::shared_in_repo(&f.ignores, &rel) {
            return None;
        }
        let prefix = format!("{rel}/");
        if f.busy.contains(&rel) || f.busy.iter().any(|b| b.starts_with(&prefix)) {
            return Some((Icon::Refresh, p.live));
        }
        Some((Icon::Check, p.add))
    }

    /// « Bob-PC · 2026-12-03 14:15 » pour l'aperçu (demandé une fois par fichier).
    pub fn sync_author(&mut self, path: &Path) -> Option<String> {
        if let Some(a) = self.sync.authors.get(path) {
            return (!a.is_empty()).then(|| a.clone());
        }
        let snap = self.sync.snap.as_ref()?;
        let (f, rel) = snap.folder_of(path)?;
        if rel.is_empty() {
            return None;
        }
        let (folder, file, path_c, snap_c) = (f.id.clone(), real_rel(&f.path, path), path.to_path_buf(), snap.clone());
        self.sync.authors.insert(path.to_path_buf(), String::new());
        self.sync.hub.as_ref()?.ask(&self.ctx, move |api| {
            let (by, when) = synchro::file_author(api, &folder, &file).ok()?;
            if by.is_empty() {
                return None;
            }
            // (date en chiffres : jour/mois en français, « Dec 3, 2:15 PM » en anglais)
            let fmt = if socle::i18n::current() == "fr" { " · %d/%m %H:%M" } else { " · %b %-d, %-I:%M %p" };
            let when = synchro::ts(&when).and_then(|t| chrono::DateTime::from_timestamp(t, 0)).map(|d| d.with_timezone(&chrono::Local).format(fmt).to_string()).unwrap_or_default();
            Some(Msg::Author(path_c, format!("{}{when}", snap_c.device_name(&by))))
        });
        None
    }

    /// Entrées du menu clic droit d'un élément.
    pub fn sync_menu(&self, ui: &mut Ui, path: &Path, is_dir: bool, acts: &mut Vec<Action>) {
        if !self.s.sync {
            return;
        }
        let Some(snap) = &self.sync.snap else { return };
        match snap.folder_of(path) {
            Some((f, rel)) if rel.is_empty() => {
                ui.menu_button(tr!("Synchro"), |ui| self.sync_folder_menu(ui, f, acts));
            }
            Some((f, rel)) if !synchro::shared_in_repo(&f.ignores, &rel) => {
                let _ = rel;
                ui.label(RichText::new(tr!("Pas synchronisé (suivi par Git)")).size(12.0).color(self.pal.muted));
            }
            Some((f, rel)) => {
                if !is_dir && f.busy.contains(&rel) && ui.button(tr!("Télécharger en priorité")).on_hover_text(tr!("Ce fichier passe devant les autres.")).clicked() {
                    acts.push(Action::Sync(SyncAct::Prio { folder: f.id.clone(), rel: real_rel(&f.path, path) }));
                    ui.close();
                }
                let ignored = f.ignores.iter().any(|i| i.eq_ignore_ascii_case(&synchro::ignore_pattern(&rel)));
                let label = if ignored { tr!("Synchroniser de nouveau") } else { tr!("Ne pas synchroniser") };
                if ui.button(label).on_hover_text(tr!("Ce fichier ou dossier reste sur ce PC, mais n’est plus envoyé aux autres.")).clicked() {
                    acts.push(Action::Sync(SyncAct::Ignore { folder: f.id.clone(), rel: real_rel(&f.path, path), on: !ignored }));
                    ui.close();
                }
            }
            None if is_dir && !synchro::is_link(path) => {
                let targets: Vec<&synchro::Folder> = snap.folders.iter().filter(|f| f.ignores.last().map(|l| l.as_str()) != Some("*")).collect();
                if !targets.is_empty() {
                    ui.menu_button(tr!("Déplacer dans la synchro"), |ui| {
                        ui.label(RichText::new(tr!("Un raccourci reste ici : rien ne change pour les programmes qui y écrivent.")).size(12.0).color(self.pal.muted));
                        for f in targets {
                            if ui.button(tr!("Dans « {nom} »", nom = f.label)).clicked() {
                                let name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
                                acts.push(Action::Sync(SyncAct::MoveInto { src: path.to_path_buf(), dest: f.path.join(name) }));
                                ui.close();
                            }
                        }
                    });
                }
                if ui.button(tr!("Synchroniser ce dossier…")).on_hover_text(tr!("Le garder à jour entre tes PC, avec les versions précédentes.")).clicked() {
                    acts.push(Action::Sync(SyncAct::AddFolder(path.to_path_buf())));
                    ui.close();
                }
            }
            None => {}
        }
    }

    fn sync_folder_menu(&self, ui: &mut Ui, f: &synchro::Folder, acts: &mut Vec<Action>) {
        let id = f.id.clone();
        let mut item = |ui: &mut Ui, label: &str, a: SyncAct| {
            if ui.button(label).clicked() {
                acts.push(Action::Sync(a));
                ui.close();
            }
        };
        item(ui, tr!("Inviter quelqu’un…"), SyncAct::Invite(id.clone()));
        item(ui, tr!("Appareils et accès…"), SyncAct::Devices(id.clone()));
        item(ui, tr!("Remonter le temps…"), SyncAct::Versions(id.clone()));
        let n = self.sync.conflicts.get(&id).map(|c| c.len()).unwrap_or(0);
        item(ui, &if n > 0 { tr!("Conflits ({n})…", n = n) } else { tr!("Conflits…").into() }, SyncAct::Conflicts(id.clone()));
        ui.separator();
        let p = self.pal;
        if ui.button(RichText::new(tr!("Arrêter de synchroniser")).color(p.del)).clicked() {
            acts.push(Action::Sync(SyncAct::Remove(id)));
            ui.close();
        }
    }

    /// Section « Synchro » de la barre latérale.
    pub fn draw_sync_section(&self, ui: &mut Ui, acts: &mut Vec<Action>) {
        if !self.s.sync {
            return;
        }
        let p = self.pal;
        ui.add_space(6.0);
        ui.label(RichText::new(tr!("SYNCHRO")).size(11.0).color(p.muted));
        if !self.sync.status.is_empty() {
            ui.label(RichText::new(&self.sync.status).size(11.5).color(if self.sync.status.starts_with(&tr!("Arrêtée : {e}", e = "")) { p.del } else { p.muted }));
        }
        let Some(snap) = &self.sync.snap else { return };
        for f in &snap.folders {
            let online = f.devices.iter().filter(|d| snap.devices.iter().any(|x| &x.id == *d && x.connected)).count();
            let (state, busy) = label_state(f, online);
            let conflicts = self.sync.conflicts.get(&f.id).map(|c| c.len()).unwrap_or(0);
            let on = self.tab().path == f.path;
            let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), egui::Sense::click());
            let bg = if on { p.soft } else if r.hovered() { p.hover_bg } else { Color32::TRANSPARENT };
            ui.painter().rect_filled(rect, egui::CornerRadius::same(7), bg);
            let failed = !f.error.is_empty() || f.state == "error";
            let (icon, col) = if conflicts > 0 || failed {
                (Icon::Warning, p.del)
            } else if busy {
                (Icon::Refresh, p.live)
            } else {
                (Icon::Check, p.add)
            };
            socle::icons::paint(ui.painter(), egui::Rect::from_center_size(egui::pos2(rect.left() + 16.0, rect.top() + 13.0), vec2(16.0, 16.0)), icon, col);
            ui.painter().text(egui::pos2(rect.left() + 32.0, rect.top() + 13.0), Align2::LEFT_CENTER, &f.label, egui::FontId::proportional(13.5), p.text);
            let sub = if conflicts > 0 { tr!("{n} conflit à régler|{n} conflits à régler", n = conflicts) } else { state };
            socle::ui::paint_text_left(ui, egui::Rect::from_min_size(egui::pos2(rect.left(), rect.top() + 20.0), vec2(rect.width(), 18.0)), rect.left() + 32.0, &sub, egui::FontId::proportional(11.5), if conflicts > 0 { p.del } else { p.muted }, rect.width() - 36.0);
            if r.clicked() {
                acts.push(Action::Navigate(f.path.clone()));
            }
            r.context_menu(|ui| self.sync_folder_menu(ui, f, acts));
        }
    }

    /// Entrées du menu ⋯.
    pub fn sync_more_menu(&mut self, ui: &mut Ui) {
        let mut on = self.s.sync;
        if ui
            .checkbox(&mut on, tr!("Synchro de dossiers entre PC"))
            .on_hover_text(tr!("Garde des dossiers à jour entre tes PC (et un NAS), chiffré, avec les versions précédentes. Tourne en arrière-plan et démarre avec Windows. Windows demandera une fois d’autoriser le réseau."))
            .changed()
        {
            self.set_sync(on);
        }
        if self.s.sync && ui.button(tr!("Rejoindre un dossier avec une invitation…")).clicked() {
            self.sync_apply(SyncAct::Join);
            ui.close();
        }
    }

    pub fn sync_apply(&mut self, a: SyncAct) {
        let ctx = self.ctx.clone();
        let Some(hub) = &self.sync.hub else {
            self.toast(tr!("Active d’abord la synchro (menu ⋯)"), true);
            return;
        };
        match a {
            SyncAct::AddFolder(path) => {
                let snap = self.sync.snap.as_ref();
                let lp = path.to_string_lossy().to_lowercase();
                let clash = snap.into_iter().flat_map(|s| &s.folders).any(|f| {
                    let r = f.path.to_string_lossy().to_lowercase();
                    lp.starts_with(&r) || r.starts_with(&lp)
                });
                if path.parent().is_none() || path.file_name().is_none_or(|n| crate::fsx::is_system_dir(&n.to_string_lossy().to_lowercase())) {
                    self.toast(tr!("Ce dossier ne peut pas être synchronisé (disque entier ou dossier système)"), true);
                } else if clash {
                    self.toast(tr!("Ce dossier contient ou est dans un dossier déjà synchronisé"), true);
                } else if path.join(".git").exists() {
                    // Dépôt Git : le code passe par GitHub, on ne choisit que des données hors Git.
                    let (p2, tx, c2) = (path.clone(), hub.tx.clone(), ctx.clone());
                    std::thread::spawn(move || {
                        let r = synchro::git_ignored(&p2);
                        let _ = tx.send(Msg::RepoItems(p2, r));
                        c2.request_repaint();
                    });
                    self.sync.win = Some(SyncWin::Repo { path, items: None, checked: Default::default() });
                } else {
                    hub.run(&ctx, move |api| {
                        synchro::add_folder(api, &path, &[])?;
                        Ok(tr!("« {nom} » est synchronisé. Clic droit dessus → Synchro → Inviter quelqu’un.", nom = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()))
                    });
                }
            }
            SyncAct::Remove(folder) => {
                let label = self.sync_label(&folder);
                self.sync.win = Some(SyncWin::ConfirmRemove { folder, label });
            }
            SyncAct::Invite(folder) => {
                let Some(snap) = &self.sync.snap else { return };
                let label = self.sync_label(&folder);
                let e = synchro::now() + synchro::INVITE_SECS;
                let code = Invite { d: snap.my_id.clone(), n: snap.my_name.clone(), f: folder.clone(), l: label.clone(), e, i: snap.folders.iter().find(|f| f.id == folder).map(|f| f.ignores.clone()).unwrap_or_default() }.encode();
                self.s.sync_invites.push(OpenInvite { folder, label: label.clone(), expires: e });
                self.ctx.copy_text(code.clone());
                self.sync.win = Some(SyncWin::Invite { label, code });
            }
            SyncAct::Devices(folder) => self.sync.win = Some(SyncWin::Devices { folder, add: String::new() }),
            SyncAct::Versions(folder) => {
                let f2 = folder.clone();
                hub.ask(&ctx, move |api| Some(Msg::Versions(f2.clone(), synchro::versions(api, &f2))));
                self.sync.win = Some(SyncWin::Versions { folder, data: None, hours: 1.0 });
            }
            SyncAct::Conflicts(folder) => {
                self.sync_refresh_conflicts(Some(&folder));
                self.sync.win = Some(SyncWin::Conflicts { folder });
            }
            SyncAct::Ignore { folder, rel, on } => hub.run(&ctx, move |api| {
                synchro::set_ignored(api, &folder, &rel, on)?;
                Ok(if on { tr!("« {nom} » n’est plus synchronisé", nom = rel) } else { tr!("« {nom} » est de nouveau synchronisé", nom = rel) })
            }),
            SyncAct::Prio { folder, rel } => hub.run(&ctx, move |api| synchro::prioritize(api, &folder, &rel).map(|_| tr!("« {nom} » passe en premier", nom = rel))),
            SyncAct::MoveInto { src, dest } => self.sync.win = Some(SyncWin::ConfirmMove { src, dest }),
            SyncAct::Join => self.sync.win = Some(SyncWin::Join { code: String::new(), path: String::new(), err: String::new() }),
        }
    }

    fn sync_label(&self, folder: &str) -> String {
        self.sync.snap.as_ref().and_then(|s| s.folders.iter().find(|f| f.id == folder)).map(|f| f.label.clone()).unwrap_or_else(|| folder.to_string())
    }

    /// Fenêtres de la synchro, et la demande d'accès d'un invité.
    pub fn draw_sync_windows(&mut self, ui: &mut Ui) {
        if !self.s.sync {
            return;
        }
        let ctx = ui.ctx().clone();
        let p = self.pal;
        let mut close = false;
        let hub_ctx = self.ctx.clone();
        let snap = self.sync.snap.clone().unwrap_or_default();
        let win = |title: &str| egui::Window::new(title.to_string()).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0));
        match &mut self.sync.win {
            None => {}
            Some(SyncWin::Invite { label, code }) => {
                win(tr!("Inviter quelqu’un")).show(&ctx, |ui| {
                    ui.set_max_width(440.0);
                    ui.label(tr!("Envoie ce code à la personne à inviter dans « {nom} ». Il est déjà copié. Il marche 24 h.", nom = label));
                    ui.add_space(6.0);
                    ui.add(egui::TextEdit::multiline(&mut code.as_str()).font(egui::TextStyle::Monospace).desired_rows(3).desired_width(420.0));
                    ui.label(RichText::new(tr!("De son côté : menu ⋯ → Synchro → « Rejoindre un dossier avec une invitation ». Tu devras ensuite accepter sa demande ici.")).size(12.0).color(p.muted));
                    ui.horizontal(|ui| {
                        if ui.button(tr!("Copier")).clicked() {
                            ui.ctx().copy_text(code.clone());
                        }
                        if ui.button(tr!("Fermer")).clicked() {
                            close = true;
                        }
                    });
                });
            }
            Some(SyncWin::Join { code, path, err }) => {
                win(tr!("Rejoindre un dossier")).show(&ctx, |ui| {
                    ui.set_max_width(460.0);
                    ui.label(tr!("Colle le code d’invitation reçu :"));
                    let r = ui.add(egui::TextEdit::multiline(code).font(egui::TextStyle::Monospace).desired_rows(3).desired_width(440.0));
                    let inv = Invite::decode(code);
                    if r.changed() {
                        if let Ok(i) = &inv {
                            let base = self.tabs.get(self.active).map(|t| t.path.clone()).unwrap_or_default();
                            *path = base.join(&i.l).to_string_lossy().into_owned();
                        }
                    }
                    match &inv {
                        Ok(i) => {
                            ui.label(RichText::new(tr!("Dossier « {nom} » partagé par {appareil}.", nom = i.l, appareil = i.n)).color(p.add));
                            ui.label(tr!("Où le mettre sur ce PC ?"));
                            ui.add(egui::TextEdit::singleline(path).desired_width(440.0));
                        }
                        Err(e) if !code.trim().is_empty() => {
                            ui.label(RichText::new(e).color(p.del));
                        }
                        Err(_) => {}
                    }
                    if !err.is_empty() {
                        ui.label(RichText::new(err.as_str()).color(p.del));
                    }
                    ui.horizontal(|ui| {
                        let ok = inv.is_ok() && !path.trim().is_empty();
                        if ui.add_enabled(ok, egui::Button::new(RichText::new(tr!("Rejoindre")).color(p.on_accent).strong()).fill(p.accent)).clicked() {
                            if let (Ok(i), Some(hub)) = (inv.clone(), &self.sync.hub) {
                                let dest = PathBuf::from(path.trim());
                                hub.run(&hub_ctx, move |api| {
                                    synchro::join(api, &i, &dest, &[])?;
                                    Ok(tr!("Demande envoyée à {appareil}. Dès qu’il l’accepte, « {nom} » se remplit tout seul.", appareil = i.n, nom = i.l))
                                });
                                close = true;
                            }
                        }
                        if ui.button(tr!("Annuler")).clicked() {
                            close = true;
                        }
                    });
                });
            }
            Some(SyncWin::Devices { folder, add }) => {
                let f = snap.folders.iter().find(|f| f.id == *folder).cloned().unwrap_or_default();
                win(&tr!("Appareils — {nom}", nom = f.label)).show(&ctx, |ui| {
                    ui.set_max_width(460.0);
                    if f.devices.is_empty() {
                        ui.label(RichText::new(tr!("Aucun autre appareil pour l’instant.")).color(p.muted));
                    }
                    for d in &f.devices {
                        let dev = snap.devices.iter().find(|x| &x.id == d);
                        let (name, on) = dev.map(|x| (x.name.clone(), x.connected)).unwrap_or((d.chars().take(7).collect(), false));
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), egui::Sense::hover());
                            ui.painter().circle_filled(r.center(), 4.0, if on { p.add } else { p.muted });
                            ui.label(&name).on_hover_text(d);
                            ui.label(RichText::new(if on { tr!("connecté") } else { tr!("hors ligne") }).size(12.0).color(p.muted));
                            if ui.button(RichText::new(tr!("Retirer l’accès")).color(p.del)).clicked() {
                                if let Some(hub) = &self.sync.hub {
                                    let (fid, did) = (folder.clone(), d.clone());
                                    hub.run(&hub_ctx, move |api| synchro::revoke(api, &fid, &did).map(|_| tr!("{appareil} n’a plus accès à ce dossier", appareil = name)));
                                }
                            }
                        });
                    }
                    let invites: Vec<OpenInvite> = self.s.sync_invites.iter().filter(|i| i.folder == *folder).cloned().collect();
                    if !invites.is_empty() {
                        ui.separator();
                        for inv in invites {
                            ui.horizontal(|ui| {
                                let left = (inv.expires - synchro::now()).max(0) / 3600;
                                ui.label(tr!("Invitation en attente (encore {heures} h)", heures = left));
                                if ui.button(tr!("Annuler l’invitation")).clicked() {
                                    self.s.sync_invites.retain(|i| *i != inv);
                                }
                            });
                        }
                    }
                    ui.separator();
                    ui.label(tr!("Ajouter un appareil par son code (NAS, PC sans l’explorateur) :"));
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(add).hint_text("XXXXXXX-XXXXXXX-…").desired_width(330.0));
                        if ui.add_enabled(!add.trim().is_empty(), egui::Button::new(tr!("Ajouter"))).clicked() {
                            if let Some(hub) = &self.sync.hub {
                                let (fid, id) = (folder.clone(), add.trim().to_string());
                                hub.run(&hub_ctx, move |api| {
                                    let id = synchro::check_device_id(api, &id)?;
                                    synchro::share(api, &fid, &id, "")?;
                                    Ok(tr!("Appareil ajouté. Sur lui, accepte le dossier une fois (ou règle-le pour accepter tout seul).").into())
                                });
                                add.clear();
                            }
                        }
                    });
                    ui.add_space(4.0);
                    // Demandes en attente (téléphone qui vient de scanner le code, PC sans invitation).
                    for r in snap.pending.iter() {
                        ui.horizontal(|ui| {
                            let n = if r.name.is_empty() { r.id.chars().take(7).collect() } else { r.name.clone() };
                            ui.label(RichText::new(tr!("« {appareil} » demande l’accès", appareil = n)).color(p.live)).on_hover_text(&r.id);
                            if ui.button(tr!("Accepter pour ce dossier")).clicked() {
                                if let Some(hub) = &self.sync.hub {
                                    let (fid, id, n2) = (folder.clone(), r.id.clone(), n.clone());
                                    hub.run(&hub_ctx, move |api| synchro::share(api, &fid, &id, &n2).map(|_| tr!("{appareil} a maintenant accès à ce dossier", appareil = n2)));
                                }
                            }
                        });
                    }
                    ui.collapsing(tr!("Ajouter un téléphone Android"), |ui| {
                        ui.label(tr!("1. Installe l’appli gratuite « Syncthing-Fork » (F-Droid ou GitHub)."));
                        ui.label(tr!("2. Dans l’appli : Appareils → + → icône QR, et scanne ce code."));
                        ui.label(tr!("3. Ici, accepte sa demande, puis partage-lui ce dossier. Dans l’appli, autorise l’arrière-plan (batterie) une fois : ensuite tout est automatique."));
                        crate::partage_ui::draw_qr(ui, &snap.my_id, 170.0);
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr!("Code de ce PC :")).color(p.muted));
                        ui.label(RichText::new(snap.my_id.chars().take(15).collect::<String>() + "…").monospace().size(12.0));
                        if ui.button(tr!("Copier")).clicked() {
                            ui.ctx().copy_text(snap.my_id.clone());
                        }
                    });
                    if ui.button(tr!("Fermer")).clicked() {
                        close = true;
                    }
                });
            }
            Some(SyncWin::Versions { folder, data, hours }) => {
                let f = snap.folders.iter().find(|f| f.id == *folder).cloned().unwrap_or_default();
                win(&tr!("Remonter le temps — {nom}", nom = f.label)).show(&ctx, |ui| {
                    ui.set_max_width(520.0);
                    match data {
                        None => {
                            ui.label(RichText::new(tr!("Lecture des versions…")).color(p.muted));
                        }
                        Some(Err(e)) => {
                            ui.label(RichText::new(e.as_str()).color(p.del));
                        }
                        Some(Ok(vs)) if vs.is_empty() => {
                            ui.label(tr!("Aucune version précédente pour l’instant : elles apparaissent quand un autre PC modifie ou supprime un fichier."));
                        }
                        Some(Ok(vs)) => {
                            let now = synchro::now();
                            let oldest = vs.values().flatten().filter_map(|v| synchro::ts(&v.mod_time)).min().unwrap_or(now);
                            let max_h = (((now - oldest) as f32) / 3600.0).max(1.0);
                            ui.label(tr!("Fais glisser pour revoir le dossier tel qu’il était :"));
                            ui.add(egui::Slider::new(hours, 0.02..=max_h).logarithmic(true).show_value(false));
                            let t = now - (*hours * 3600.0) as i64;
                            let when = rewind_date(t);
                            ui.label(RichText::new(tr!("État du {quand}", quand = when)).strong());
                            let plan = synchro::plan_restore(vs, t);
                            if plan.is_empty() {
                                ui.label(RichText::new(tr!("Rien n’a changé depuis ce moment (ou pas de version gardée).")).color(p.muted));
                            } else {
                                ui.label(RichText::new(tr!("{n} fichier reviendrait à cet état :|{n} fichiers reviendraient à cet état :", n = plan.len())).color(p.muted));
                                egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                                    for (file, v) in plan.iter().take(300) {
                                        ui.horizontal(|ui| {
                                            ui.label(file);
                                            ui.label(RichText::new(crate::fsx::human_size(v.size)).size(12.0).color(p.muted));
                                        });
                                    }
                                });
                                ui.label(RichText::new(tr!("La version actuelle de chaque fichier est gardée dans les versions. Les fichiers créés depuis restent en place.")).size(12.0).color(p.muted));
                                if ui.add(egui::Button::new(RichText::new(tr!("Restaurer ce fichier|Restaurer ces {n} fichiers", n = plan.len())).color(p.on_accent).strong()).fill(p.accent)).clicked() {
                                    if let Some(hub) = &self.sync.hub {
                                        let fid = folder.clone();
                                        hub.run(&hub_ctx, move |api| {
                                            let errs = synchro::restore(api, &fid, &plan)?;
                                            if errs.is_empty() {
                                                Ok(tr!("{n} fichier restauré|{n} fichiers restaurés", n = plan.len()))
                                            } else {
                                                let sep = if socle::i18n::current() == "fr" { " ; " } else { "; " };
                                                Err(tr!("Restauration incomplète : {e}", e = errs.join(sep)))
                                            }
                                        });
                                        close = true;
                                    }
                                }
                            }
                        }
                    }
                    if ui.button(tr!("Fermer")).clicked() {
                        close = true;
                    }
                });
            }
            Some(SyncWin::Conflicts { folder }) => {
                let list = self.sync.conflicts.get(folder.as_str()).cloned().unwrap_or_default();
                let label = snap.folders.iter().find(|f| f.id == *folder).map(|f| f.label.clone()).unwrap_or_default();
                egui::Window::new(tr!("Conflits — {nom}", nom = label)).collapsible(false).default_width(720.0).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(&ctx, |ui| {
                    if list.is_empty() {
                        ui.label(tr!("Aucun conflit. Quand deux PC modifient le même fichier en même temps, les deux versions sont gardées et apparaissent ici."));
                    }
                    egui::ScrollArea::vertical().max_height(480.0).show(ui, |ui| {
                        for ci in &list {
                            let name = ci.c.original.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            let other = snap.device_name(&ci.c.device);
                            ui.label(RichText::new(&name).size(14.5).strong());
                            let theirs = tr!("Version de {appareil} ({quand})", appareil = other, quand = ci.c.when);
                            ui.columns(2, |cols| {
                                for (i, (title, s)) in [(tr!("Version de ce PC"), &ci.mine), (theirs.as_str(), &ci.theirs)].into_iter().enumerate() {
                                    let ui = &mut cols[i];
                                    ui.label(RichText::new(title).color(p.muted));
                                    let date = if s.modified.is_some() { crate::fsx::human_time(s.modified) } else { tr!("absente").into() };
                                    ui.label(RichText::new(format!("{} · {}", crate::fsx::human_size(s.size), date)).size(12.0));
                                    if let Some(t) = &s.text {
                                        egui::ScrollArea::vertical().id_salt((name.as_str(), i)).max_height(120.0).show(ui, |ui| {
                                            ui.label(RichText::new(t).monospace().size(11.0));
                                        });
                                    }
                                }
                            });
                            ui.horizontal(|ui| {
                                let keep_theirs = tr!("Garder celle de {appareil}", appareil = other);
                                for (label, choice) in [(tr!("Garder celle de ce PC"), Resolve::KeepMine), (keep_theirs.as_str(), Resolve::KeepTheirs), (tr!("Garder les deux"), Resolve::KeepBoth)] {
                                    if ui.button(label).clicked() {
                                        if let Some(hub) = &self.sync.hub {
                                            let (c, o) = (ci.c.clone(), other.clone());
                                            hub.run(&hub_ctx, move |_| {
                                                synchro::resolve(&c, choice, &o).map(|_| {
                                                    // (« Garder les deux » ne met rien à la corbeille : la copie est renommée)
                                                    if matches!(choice, Resolve::KeepBoth) {
                                                        tr!("Conflit réglé : les deux versions sont gardées").into()
                                                    } else {
                                                        tr!("Conflit réglé (l’autre version est dans la corbeille)").into()
                                                    }
                                                })
                                            });
                                        }
                                    }
                                }
                            });
                            ui.separator();
                        }
                    });
                    if ui.button(tr!("Fermer")).clicked() {
                        close = true;
                    }
                });
            }
            Some(SyncWin::Repo { path, items, checked }) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                win(&tr!("Synchroniser le dépôt « {nom} »", nom = name)).show(&ctx, |ui| {
                    ui.set_max_width(560.0);
                    ui.label(tr!("C’est un dépôt Git : le code passe déjà par GitHub. Choisis les données hors Git à avoir sur les deux PC (logs, résultats, bases)."));
                    ui.label(RichText::new(tr!("Jamais partagés : le code, .git, node_modules, les dossiers de build et les secrets (.env, clés).")).size(12.0).color(p.muted));
                    ui.add_space(4.0);
                    match items {
                        None => {
                            ui.label(RichText::new(tr!("Recherche de ce que Git ignore…")).color(p.muted));
                        }
                        Some(Err(e)) => {
                            ui.label(RichText::new(e.as_str()).color(p.del));
                        }
                        Some(Ok(list)) => {
                            if list.is_empty() {
                                ui.label(tr!("Git n’ignore aucun fichier de données ici : rien à synchroniser."));
                            }
                            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                                for it in list.iter() {
                                    ui.horizontal(|ui| {
                                        let mut on = checked.contains(&it.rel);
                                        let label = format!("{}{}", it.rel, if it.is_dir { "/" } else { "" });
                                        let r = ui.add_enabled(!it.secret, egui::Checkbox::new(&mut on, label));
                                        if r.changed() {
                                            if on { checked.insert(it.rel.clone()); } else { checked.remove(&it.rel); }
                                        }
                                        let info = if it.secret { tr!("secret : jamais partagé").to_string() } else { crate::fsx::human_size(it.size) };
                                        ui.label(RichText::new(info).size(12.0).color(if it.secret { p.del } else { p.muted }));
                                    });
                                }
                            });
                            let total: u64 = list.iter().filter(|i| checked.contains(&i.rel)).map(|i| i.size).sum();
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                let ok = !checked.is_empty();
                                let txt = tr!("Synchroniser ({n} élément, {taille})|Synchroniser ({n} éléments, {taille})", n = checked.len(), taille = crate::fsx::human_size(total));
                                if ui.add_enabled(ok, egui::Button::new(RichText::new(txt).color(p.on_accent).strong()).fill(p.accent)).clicked() {
                                    if let Some(hub) = &self.sync.hub {
                                        let mut inc: Vec<String> = checked.iter().cloned().collect();
                                        inc.sort();
                                        let (dir, rules) = (path.clone(), synchro::repo_ignores(&inc));
                                        hub.run(&hub_ctx, move |api| {
                                            synchro::add_folder(api, &dir, &rules)?;
                                            Ok(tr!("Dépôt synchronisé (données hors Git seulement). Clic droit dessus → Synchro → Inviter quelqu’un.").into())
                                        });
                                    }
                                    close = true;
                                }
                                if ui.button(tr!("Annuler")).clicked() {
                                    close = true;
                                }
                            });
                        }
                    }
                    if !matches!(items, Some(Ok(_))) && ui.button(tr!("Fermer")).clicked() {
                        close = true;
                    }
                });
            }
            Some(SyncWin::ConfirmMove { src, dest }) => {
                win(tr!("Déplacer dans la synchro ?")).show(&ctx, |ui| {
                    ui.set_max_width(460.0);
                    ui.label(format!("{}\n{}\n{}\n{}", tr!("Le contenu de"), src.display(), tr!("va dans"), dest.display()));
                    ui.label(if dest.exists() {
                        tr!("Ce dossier existe déjà (reçu de l’autre PC) : les deux contenus sont réunis, rien n’est écrasé (un nom déjà pris devient « nom (de ce PC) »).")
                    } else {
                        tr!("Même disque : c’est instantané.")
                    });
                    ui.label(RichText::new(tr!("Un raccourci (jonction) reste à l’ancien emplacement : les programmes qui y écrivent continuent sans rien changer. Ferme d’abord ce qui écrit dedans.")).size(12.0).color(p.muted));
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new(RichText::new(tr!("Déplacer")).color(p.on_accent).strong()).fill(p.accent)).clicked() {
                            if let Some(hub) = &self.sync.hub {
                                let (s2, d2) = (src.clone(), dest.clone());
                                hub.run(&hub_ctx, move |_| {
                                    let n = synchro::move_into_sync(&s2, &d2)?;
                                    Ok(if n == 0 { tr!("Déplacé ; un raccourci reste à l’ancien emplacement").to_string() } else { tr!("Réunis ; {n} élément en double gardé sous « (de ce PC) »|Réunis ; {n} éléments en double gardés sous « (de ce PC) »", n = n) })
                                });
                            }
                            close = true;
                        }
                        if ui.button(tr!("Annuler")).clicked() {
                            close = true;
                        }
                    });
                });
            }
            Some(SyncWin::ConfirmRemove { folder, label }) => {
                win(tr!("Arrêter de synchroniser ?")).show(&ctx, |ui| {
                    ui.set_max_width(380.0);
                    ui.label(tr!("« {nom} » ne sera plus mis à jour avec les autres PC. Rien n’est supprimé : les fichiers restent sur ce PC et sur les autres.", nom = label));
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new(RichText::new(tr!("Arrêter")).color(Color32::WHITE).strong()).fill(p.del)).clicked() {
                            if let Some(hub) = &self.sync.hub {
                                let (fid, l) = (folder.clone(), label.clone());
                                hub.run(&hub_ctx, move |api| synchro::remove_folder(api, &fid).map(|_| tr!("« {nom} » n’est plus synchronisé", nom = l)));
                            }
                            close = true;
                        }
                        if ui.button(tr!("Annuler")).clicked() {
                            close = true;
                        }
                    });
                });
            }
        }
        if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) && self.sync.win.is_some() {
            self.sync.win = None;
        }
        self.draw_sync_request(&ctx, &snap);
    }

    /// Quelqu'un a utilisé une invitation encore valable : on demande d'accepter.
    fn draw_sync_request(&mut self, ctx: &egui::Context, snap: &synchro::Snapshot) {
        if self.sync.win.is_some() || self.s.sync_invites.is_empty() {
            return;
        }
        let Some(req) = snap.pending.iter().find(|r| !self.sync.dismissed.contains(&r.id)).cloned() else { return };
        let p = self.pal;
        let invites = self.s.sync_invites.clone();
        let name = if req.name.is_empty() { req.id.chars().take(7).collect() } else { req.name.clone() };
        let mut done = false;
        egui::Window::new(tr!("Demande d’accès")).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.label(tr!("« {appareil} » veut rejoindre ta synchro.", appareil = name));
            ui.label(RichText::new(tr!("Code de l’appareil : {id}", id = req.id)).monospace().size(11.0).color(p.muted));
            ui.label(RichText::new(tr!("N’accepte que si tu lui as envoyé une invitation.")).size(12.0).color(p.muted));
            ui.add_space(6.0);
            for inv in &invites {
                if ui.add(egui::Button::new(RichText::new(tr!("Accepter et partager « {nom} »", nom = inv.label)).color(p.on_accent).strong()).fill(p.accent)).clicked() {
                    if let Some(hub) = &self.sync.hub {
                        let (fid, id, n, l) = (inv.folder.clone(), req.id.clone(), name.clone(), inv.label.clone());
                        hub.run(&self.ctx, move |api| synchro::share(api, &fid, &id, &n).map(|_| tr!("{appareil} a maintenant accès à « {nom} »", appareil = n, nom = l)));
                    }
                    // Invitation utilisée : elle ne sert plus.
                    self.s.sync_invites.retain(|i| i != inv);
                    done = true;
                }
            }
            ui.horizontal(|ui| {
                if ui.button(RichText::new(tr!("Refuser")).color(p.del)).clicked() {
                    if let Some(hub) = &self.sync.hub {
                        let id = req.id.clone();
                        hub.run(&self.ctx, move |api| synchro::refuse(api, &id).map(|_| tr!("Demande refusée").into()));
                    }
                    done = true;
                }
                if ui.button(tr!("Plus tard")).clicked() {
                    done = true;
                }
            });
        });
        if done {
            self.sync.dismissed.insert(req.id);
        }
    }
}

/// Chemin relatif réel (casse conservée, « / ») de `path` dans `root`.
fn real_rel(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .map(|r| r.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| {
            let n = root.to_string_lossy().trim_end_matches('\\').len();
            path.to_string_lossy().get(n + 1..).unwrap_or("").replace('\\', "/")
        })
}

/// Date de « Remonter le temps », dans la langue de l'interface : « lundi 03/12 à 14:15 », en
/// anglais « Monday, December 3 at 2:15 PM » (chrono ne connaît que les noms anglais des jours).
pub fn rewind_date(t: i64) -> String {
    use chrono::Datelike;
    let Some(d) = chrono::DateTime::from_timestamp(t, 0).map(|d| d.with_timezone(&chrono::Local)) else { return String::new() };
    if socle::i18n::current() == "fr" {
        const JOURS: [&str; 7] = ["lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"];
        format!("{} {}", JOURS[d.weekday().num_days_from_monday() as usize], d.format("%d/%m à %H:%M"))
    } else {
        d.format("%A, %B %-d at %-I:%M %p").to_string()
    }
}
