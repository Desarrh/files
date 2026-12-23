//! Barre latérale personnalisable : accès rapide (retirer, ajouter, réordonner, rétablir),
//! épingles rangées en **groupes nommés repliables**, et **couleurs** de fichiers et de dossiers.
//! Tout est enregistré dans les réglages (socle::settings) et suit les renommages et
//! déplacements faits par l'explorateur.
use crate::app::{Action, App, DragPaths};
use egui::{pos2, vec2, Color32, CornerRadius, FontId, Frame, Margin, Rect, RichText, Sense, Ui};
use serde::{Deserialize, Serialize};
use socle::icons::Icon;
use socle::tr;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct QuickItem {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PinGroup {
    pub name: String,
    pub paths: Vec<PathBuf>,
    pub collapsed: bool,
}

/// Ce qu'on glisse dans la barre latérale (réordonner l'accès rapide, déplacer une épingle).
#[derive(Clone, Copy, Debug)]
pub enum SideDrag {
    Quick(usize),
    Pin(usize, usize),
}

/// Fenêtre de saisie d'un nom de groupe.
pub struct NamePrompt {
    pub title: &'static str,
    pub text: String,
    pub purpose: NamePurpose,
    pub fresh: bool,
}

pub enum NamePurpose {
    /// Nouveau groupe, avec éventuellement le dossier à y épingler.
    NewGroup(Option<PathBuf>),
    RenameGroup(usize),
}

// ---------------------------------------------------------------------------------------------
// Couleurs
// ---------------------------------------------------------------------------------------------

pub const COLOR_NAMES: [&str; 8] = ["Rouge", "Orange", "Jaune", "Vert", "Turquoise", "Bleu", "Violet", "Rose"];

/// Teinte n° `i` (1..=8), lisible sur fond crème (tons soutenus) comme sur bleu nuit (tons clairs).
pub fn file_color(dark: bool, i: u8) -> Option<Color32> {
    const LIGHT: [u32; 8] = [0xC0392B, 0xC2620F, 0x9A7600, 0x2F7D3B, 0x0F7F78, 0x2E62B8, 0x7A4BB0, 0xB83D78];
    const DARK: [u32; 8] = [0xFF7B72, 0xFFA657, 0xE3C75C, 0x7EE787, 0x56D4C8, 0x79B8FF, 0xC3A1FF, 0xFF8BC4];
    let v = *(if dark { &DARK } else { &LIGHT }).get((i as usize).checked_sub(1)?)?;
    Some(Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

/// Nom affiché d'une entrée de l'accès rapide : les dossiers connus (et « Récents ») suivent la
/// langue ; le nom enregistré reste en français, un nom choisi par l'utilisateur reste tel quel.
pub fn quick_name(name: &str) -> &str {
    match name {
        "Récents" => tr!("Récents"),
        "Bureau" => tr!("Bureau"),
        "Téléchargements" => tr!("Téléchargements"),
        "Images" => tr!("Images"),
        "Musique" => tr!("Musique"),
        "Vidéos" => tr!("Vidéos"),
        "Dossier perso" => tr!("Dossier perso"),
        _ => name,
    }
}

/// Nom affiché d'un groupe d'épingles : le groupe par défaut (« Épinglés », enregistré tel quel)
/// suit la langue, les noms saisis par l'utilisateur restent tels quels.
pub fn group_name(name: &str) -> &str {
    if name == "Épinglés" { tr!("Épinglés") } else { name }
}

/// Clé des réglages pour un chemin (Windows ne distingue pas la casse).
pub fn color_key(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}

/// Remplace le préfixe `old` par `new` dans `p` (le chemin lui-même ou ce qu'il contient).
pub fn moved(p: &Path, old: &Path, new: &Path) -> Option<PathBuf> {
    // (morceau par morceau : « İ » ou « ẞ » n'ont pas la même longueur en minuscules)
    let bas = |c: std::path::Component| c.as_os_str().to_string_lossy().to_lowercase();
    let mut reste = p.components();
    for o in old.components() {
        if bas(reste.next()?) != bas(o) {
            return None;
        }
    }
    let reste = reste.as_path();
    Some(if reste.as_os_str().is_empty() { new.to_path_buf() } else { new.join(reste) })
}

impl App {
    /// Couleur d'un élément (rien si aucune n'est choisie).
    pub fn color_of(&self, p: &Path) -> Option<Color32> {
        if self.s.colors.is_empty() {
            return None;
        }
        self.s.colors.get(&color_key(p)).and_then(|&i| file_color(self.hab.sombre(), i))
    }

    /// Fichiers ou dossiers renommés / déplacés par l'explorateur : couleurs, épingles et accès
    /// rapide les suivent (y compris ce qu'ils contiennent).
    pub fn follow_moves(&mut self, pairs: &[(PathBuf, PathBuf)]) {
        for (old, new) in pairs {
            if !self.s.colors.is_empty() {
                let keys: Vec<String> = self.s.colors.keys().cloned().collect();
                for k in keys {
                    if let Some(n) = moved(Path::new(&k), old, new) {
                        if let Some(c) = self.s.colors.remove(&k) {
                            self.s.colors.insert(color_key(&n), c);
                        }
                    }
                }
            }
            for g in &mut self.s.pin_groups {
                for p in &mut g.paths {
                    if let Some(n) = moved(p, old, new) {
                        *p = n;
                    }
                }
            }
            if let Some(q) = &mut self.s.quick_custom {
                for it in q.iter_mut() {
                    if let Some(n) = moved(&it.path, old, new) {
                        it.path = n;
                    }
                }
            }
        }
    }

    /// Entrées de l'accès rapide : la liste personnalisée, sinon celles par défaut.
    pub fn quick_items(&self) -> Vec<QuickItem> {
        if let Some(q) = &self.s.quick_custom {
            // « Récents » n'existe qu'avec la recherche globale.
            return q.iter().filter(|it| self.s.global_index || !crate::recents::is_recents(&it.path)).cloned().collect();
        }
        let mut v = Vec::new();
        if self.s.global_index {
            v.push(QuickItem { name: "Récents".into(), path: crate::recents::path() });
        }
        v.extend(self.quick.iter().map(|(n, p)| QuickItem { name: n.clone(), path: p.clone() }));
        v
    }

    fn quick_edit(&mut self) -> &mut Vec<QuickItem> {
        if self.s.quick_custom.is_none() {
            self.s.quick_custom = Some(self.quick_items());
        }
        self.s.quick_custom.as_mut().unwrap()
    }

    pub fn is_pinned(&self, p: &Path) -> bool {
        self.s.pin_groups.iter().any(|g| g.paths.iter().any(|x| x == p))
    }

    /// Actions de la barre latérale, des couleurs et des groupes.
    pub fn apply_place(&mut self, a: PlaceAction) {
        match a {
            PlaceAction::SetColor(paths, c) => {
                for p in paths {
                    if c == 0 {
                        self.s.colors.remove(&color_key(&p));
                    } else {
                        self.s.colors.insert(color_key(&p), c);
                    }
                }
            }
            PlaceAction::QuickAdd(paths) => {
                let q = self.quick_edit();
                for p in paths {
                    if !q.iter().any(|it| it.path == p) {
                        let name = p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string());
                        q.push(QuickItem { name, path: p });
                    }
                }
            }
            PlaceAction::QuickRemove(i) => {
                let q = self.quick_edit();
                if i < q.len() {
                    q.remove(i);
                }
            }
            PlaceAction::QuickMove(from, to) => {
                let q = self.quick_edit();
                if from < q.len() && to <= q.len() && from != to {
                    let it = q.remove(from);
                    q.insert(if to > from { to - 1 } else { to }.min(q.len()), it);
                }
            }
            PlaceAction::QuickReset => self.s.quick_custom = None,
            PlaceAction::PinInto(p, g) => {
                if self.s.pin_groups.is_empty() {
                    self.s.pin_groups.push(PinGroup { name: "Épinglés".into(), paths: vec![], collapsed: false });
                }
                let g = g.min(self.s.pin_groups.len() - 1);
                for gr in &mut self.s.pin_groups {
                    gr.paths.retain(|x| x != &p);
                }
                let gr = &mut self.s.pin_groups[g];
                gr.paths.push(p);
                gr.collapsed = false;
            }
            PlaceAction::Unpin(p) => {
                for g in &mut self.s.pin_groups {
                    g.paths.retain(|x| x != &p);
                }
            }
            PlaceAction::MovePin { from: (g, i), to: (h, j) } => {
                let Some(p) = self.s.pin_groups.get(g).and_then(|gr| gr.paths.get(i)).cloned() else { return };
                if h >= self.s.pin_groups.len() {
                    return;
                }
                self.s.pin_groups[g].paths.remove(i);
                let j = if g == h && j > i { j - 1 } else { j };
                let dst = &mut self.s.pin_groups[h].paths;
                dst.insert(j.min(dst.len()), p);
            }
            PlaceAction::GroupToggle(g) => {
                if let Some(gr) = self.s.pin_groups.get_mut(g) {
                    gr.collapsed = !gr.collapsed;
                }
            }
            PlaceAction::GroupNew(pin) => {
                self.name_prompt = Some(NamePrompt { title: tr!("Nouveau groupe"), text: String::new(), purpose: NamePurpose::NewGroup(pin), fresh: true });
            }
            PlaceAction::GroupRename(g) => {
                let text = self.s.pin_groups.get(g).map(|gr| group_name(&gr.name).to_string()).unwrap_or_default();
                self.name_prompt = Some(NamePrompt { title: tr!("Renommer le groupe"), text, purpose: NamePurpose::RenameGroup(g), fresh: true });
            }
            PlaceAction::GroupDelete(g) => {
                if g < self.s.pin_groups.len() {
                    let gr = self.s.pin_groups.remove(g);
                    self.toast(tr!("Groupe « {nom} » supprimé ({n} épingle)|Groupe « {nom} » supprimé ({n} épingles)", nom = group_name(&gr.name), n = gr.paths.len()), false);
                }
            }
            PlaceAction::GroupMove(from, to) => {
                let v = &mut self.s.pin_groups;
                if from < v.len() && to <= v.len() && from != to {
                    let gr = v.remove(from);
                    v.insert(if to > from { to - 1 } else { to }.min(v.len()), gr);
                }
            }
        }
    }

    /// Valide la fenêtre de nom (nouveau groupe, renommage).
    fn finish_name_prompt(&mut self) {
        let Some(np) = self.name_prompt.take() else { return };
        let name = np.text.trim().to_string();
        if name.is_empty() {
            return;
        }
        match np.purpose {
            NamePurpose::NewGroup(pin) => {
                self.s.pin_groups.push(PinGroup { name, paths: pin.into_iter().collect(), collapsed: false });
            }
            NamePurpose::RenameGroup(g) => {
                // (nom affiché inchangé : on garde la clé enregistrée, « Épinglés » reste traduisible)
                if let Some(gr) = self.s.pin_groups.get_mut(g).filter(|gr| group_name(&gr.name) != name) {
                    gr.name = name;
                }
            }
        }
    }

    pub fn draw_name_prompt(&mut self, ui: &mut Ui) {
        let Some(np) = self.name_prompt.as_mut() else { return };
        let ctx = ui.ctx().clone();
        let (mut ok, mut cancel) = (false, false);
        egui::Window::new(np.title)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(&ctx, |ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut np.text).hint_text(tr!("Nom du groupe")).desired_width(260.0));
                if np.fresh {
                    np.fresh = false;
                    r.request_focus();
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    ok = true;
                }
                ui.horizontal(|ui| {
                    if ui.button("OK").clicked() {
                        ok = true;
                    }
                    if ui.button(tr!("Annuler")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        cancel = true;
                    }
                });
            });
        if ok {
            self.finish_name_prompt();
        } else if cancel {
            self.name_prompt = None;
        }
    }

    /// « Ouvrir dans un nouvel onglet » et « … une nouvelle fenêtre », selon les réglages.
    pub fn menu_ouvrir_ailleurs(&self, ui: &mut Ui, dossier: &Path, acts: &mut Vec<Action>) {
        if self.s.onglets && ui.button(tr!("Ouvrir en onglet")).clicked() {
            acts.push(Action::NewTab(dossier.to_path_buf()));
            ui.close();
        }
        if self.s.plusieurs_fenetres && ui.button(tr!("Ouvrir en fenêtre")).clicked() {
            acts.push(Action::NewWindow(dossier.to_path_buf()));
            ui.close();
        }
    }

    /// Sous-menu « Couleur » (menu clic droit d'un fichier ou d'un dossier).
    pub fn color_menu(&self, ui: &mut Ui, paths: &[PathBuf], acts: &mut Vec<Action>) {
        ui.menu_button(tr!("Couleur"), |ui| {
            for (i, name) in COLOR_NAMES.iter().enumerate() {
                let c = file_color(self.hab.sombre(), i as u8 + 1).unwrap_or(self.pal.text);
                if ui.button(RichText::new(format!("●  {}", tr!(name))).color(c)).clicked() {
                    acts.push(Action::Place(PlaceAction::SetColor(paths.to_vec(), i as u8 + 1)));
                    ui.close();
                }
            }
            ui.separator();
            if ui.button(tr!("Aucune")).clicked() {
                acts.push(Action::Place(PlaceAction::SetColor(paths.to_vec(), 0)));
                ui.close();
            }
        });
    }

    /// Sous-menu « Épingler dans » (groupes + nouveau groupe) ou « Retirer des épingles ».
    pub fn pin_menu(&self, ui: &mut Ui, path: &Path, acts: &mut Vec<Action>) {
        if self.is_pinned(path) {
            if ui.button(tr!("Désépingler")).clicked() {
                acts.push(Action::Place(PlaceAction::Unpin(path.to_path_buf())));
                ui.close();
            }
            return;
        }
        ui.menu_button(tr!("Épingler dans"), |ui| {
            for (g, gr) in self.s.pin_groups.iter().enumerate() {
                if ui.button(group_name(&gr.name)).clicked() {
                    acts.push(Action::Place(PlaceAction::PinInto(path.to_path_buf(), g)));
                    ui.close();
                }
            }
            if !self.s.pin_groups.is_empty() {
                ui.separator();
            }
            if ui.button(tr!("Nouveau groupe…")).clicked() {
                acts.push(Action::Place(PlaceAction::GroupNew(Some(path.to_path_buf()))));
                ui.close();
            }
        });
    }

    /// « Ajouter à l'accès rapide » si le dossier n'y est pas.
    pub fn quick_menu(&self, ui: &mut Ui, path: &Path, acts: &mut Vec<Action>) {
        if !self.quick_items().iter().any(|q| q.path == path) && ui.button(tr!("Ajouter à l’accès rapide")).clicked() {
            acts.push(Action::Place(PlaceAction::QuickAdd(vec![path.to_path_buf()])));
            ui.close();
        }
    }

    // -----------------------------------------------------------------------------------------
    // Barre latérale
    // -----------------------------------------------------------------------------------------

    pub fn draw_sidebar(&mut self, ui: &mut Ui) {
        let p = self.pal;
        egui::Panel::left("side")
            .resizable(true)
            .default_size(260.0)
            .min_size(200.0)
            .max_size((ui.available_width() * 0.35).max(200.0)) // (fenêtre étroite : il cède la place)
            .show_separator_line(false)
            .frame(Frame::NONE.inner_margin(Margin::same(self.marge() as i8)))
            .show(ui, |ui| {
                ui.expand_to_include_rect(ui.max_rect()); // (sinon le panneau rétrécit à son contenu)
                self.verre_r(ui, ui.max_rect(), 16.0);
                ui.spacing_mut().item_spacing.y = 1.0;
                // mesures de la maquette A : entrées à 8 du bord, titre de l'appli à 16 du haut
                let m = ui.max_rect();
                let inner = Rect::from_min_max(m.min + vec2(8.0, 16.0), m.max - vec2(8.0, 14.0));
                let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(inner));
                let ui = &mut ui;
                // nom de l'appli (icône + titre)
                let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
                let tile = Rect::from_min_size(pos2(head.left() + 8.0, head.top()), vec2(30.0, 30.0));
                let tex = logo_texture(ui.ctx(), (tile.width() * ui.ctx().pixels_per_point()).round() as u32);
                ui.painter().image(tex.id(), tile, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                ui.painter().text(pos2(tile.right() + 10.0, tile.center().y), egui::Align2::LEFT_CENTER, "Files", FontId::new(16.0, socle::theme::bold()), p.text);
                ui.add_space(11.0);
                // Bureau / Dev : la vue, tout en haut
                if let Some(dev) = self.bureau_dev(ui) {
                    self.s.dev = dev;
                }
                ui.add_space(3.0);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let mut acts = Vec::new();
                    if self.s.dev {
                        if let Some(r) = &self.repo {
                            self.section(ui, tr!("Dépôt"), &mut acts, None);
                            let name = r.root.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                            let root = r.root.clone();
                            self.side_item(ui, Icon::Git, &name, &root, None, &mut acts, |_, _, _| {});
                            // (un seul arbre : rien de plus à montrer)
                            if let Some(arbres) = r.arbres.as_ref().filter(|a| a.len() > 1) {
                                self.section(ui, tr!("Arbres de travail"), &mut acts, None);
                                for a in arbres {
                                    // (arbre ouvert : compté en direct par la vue)
                                    let n = if a.path == r.root && r.loaded { Some(r.changes.len()) } else { a.changements };
                                    let droite = n.filter(|n| *n > 0).map(|n| n.to_string()).unwrap_or_default();
                                    self.side_item_n(ui, Icon::Git, &a.branche, &droite, &a.path, None, &mut acts, |_, _, _| {});
                                }
                            }
                        }
                    }
                    // Accès rapide : glisser un dossier sur le titre l'ajoute ; glisser une entrée la déplace.
                    self.section(ui, tr!("Accès rapide"), &mut acts, Some(SectionKind::Quick));
                    let items = self.quick_items();
                    let n = items.len();
                    for (i, it) in items.into_iter().enumerate() {
                        let icon = if crate::recents::is_recents(&it.path) { Icon::Clock } else { quick_icon(&it.name) };
                        let path = it.path.clone();
                        let resp = self.side_item(ui, icon, quick_name(&it.name), &it.path, Some(SideDrag::Quick(i)), &mut acts, |app, ui, acts| {
                            if ui.button(tr!("Retirer")).clicked() {
                                acts.push(Action::Place(PlaceAction::QuickRemove(i)));
                                ui.close();
                            }
                            if !crate::recents::is_recents(&path) {
                                app.pin_menu(ui, &path, acts);
                            }
                        });
                        if let Some(SideDrag::Quick(from)) = resp.dnd_release_payload::<SideDrag>().map(|d| *d) {
                            let to = if drop_after(ui, &resp) { i + 1 } else { i };
                            acts.push(Action::Place(PlaceAction::QuickMove(from, to.min(n))));
                        }
                    }
                    self.coffre_entree(ui, &mut acts);
                    // Groupes d'épingles
                    let groups = self.s.pin_groups.clone();
                    for (g, gr) in groups.iter().enumerate() {
                        let head = self.group_header(ui, g, gr, &mut acts);
                        if gr.collapsed {
                            continue;
                        }
                        let _ = head;
                        for (i, path) in gr.paths.iter().enumerate() {
                            let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
                            let path_c = path.clone();
                            let resp = self.side_item(ui, Icon::Pin, &name, path, Some(SideDrag::Pin(g, i)), &mut acts, |app, ui, acts| {
                                if ui.button(tr!("Désépingler")).clicked() {
                                    acts.push(Action::Place(PlaceAction::Unpin(path_c.clone())));
                                    ui.close();
                                }
                                if app.s.pin_groups.len() > 1 {
                                    ui.menu_button(tr!("Déplacer vers"), |ui| {
                                        for (h, other) in app.s.pin_groups.iter().enumerate().filter(|(h, _)| *h != g) {
                                            if ui.button(group_name(&other.name)).clicked() {
                                                acts.push(Action::Place(PlaceAction::MovePin { from: (g, i), to: (h, other.paths.len()) }));
                                                ui.close();
                                            }
                                        }
                                    });
                                }
                                app.quick_menu(ui, &path_c, acts);
                            });
                            if let Some(SideDrag::Pin(fg, fi)) = resp.dnd_release_payload::<SideDrag>().map(|d| *d) {
                                let to = if drop_after(ui, &resp) { i + 1 } else { i };
                                acts.push(Action::Place(PlaceAction::MovePin { from: (fg, fi), to: (g, to) }));
                            }
                        }
                    }
                    self.draw_sync_section(ui, &mut acts);
                    self.section(ui, tr!("Disques"), &mut acts, None);
                    for d in self.drives.clone() {
                        // maquette A : nom, barre fine (rouge au-delà de 90 %) et espace libre
                        // alignés sur le texte, 54 par disque
                        let racine = d.root.clone();
                        let r = self.side_item(ui, Icon::Drive, &d.label, &d.root, None, &mut acts, |_, ui, acts| {
                            if crate::winx::ejectable(&racine) && ui.button(tr!("Éjecter")).clicked() {
                                acts.push(Action::Ejecter(racine.clone()));
                                ui.close();
                            }
                        });
                        let used = 1.0 - d.free as f32 / d.total.max(1) as f32;
                        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 21.0), Sense::hover());
                        let x = r.rect.left() + 40.0;
                        let bar = Rect::from_min_size(pos2(x, r.rect.center().y + 14.0), vec2(rect.right() - 14.0 - x, 5.0));
                        ui.painter().rect_filled(bar, CornerRadius::same(3), p.soft);
                        let mut fill = bar;
                        fill.set_width(bar.width() * used);
                        ui.painter().rect_filled(fill, CornerRadius::same(3), if used > 0.9 { p.del } else if used > 0.75 { p.live } else { p.accent });
                        let libre = tr!("{libre} libres", libre = crate::fsx::human_size(d.free), total = crate::fsx::human_size(d.total));
                        let t = Rect::from_center_size(pos2(rect.center().x, r.rect.center().y + 30.0), vec2(rect.width(), 16.0));
                        socle::ui::paint_text_left(ui, t, x, &libre, FontId::proportional(11.5), p.muted, rect.right() - x);
                    }
                    self.actions.extend(acts);
                });
            });
    }

    /// Bureau / Dev (maquette A) : 32 de haut, 6 du bord, moitié active claire en relief.
    fn bureau_dev(&self, ui: &mut Ui) -> Option<bool> {
        let p = self.pal;
        let (full, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
        let seg = full.shrink2(vec2(6.0, 0.0));
        ui.painter().rect_filled(seg, CornerRadius::same(10), p.soft);
        let half = vec2(seg.width() / 2.0 - 3.0, 26.0);
        let mut choix = None;
        let tip = socle::i18n::keys("Ctrl+Maj+D");
        for (i, nom) in [tr!("Bureau"), "Dev"].into_iter().enumerate() {
            let r = Rect::from_min_size(seg.min + vec2(3.0 + i as f32 * half.x, 3.0), half);
            let on = self.s.dev == (i == 1);
            let resp = ui.interact(r, ui.id().with(("bureau_dev", i)), Sense::click());
            if on {
                let fond = if self.hab.avec_image() { self.voile(0.9, 0.12) } else { p.surface };
                ui.painter().rect_filled(r, CornerRadius::same(8), fond);
            } else if resp.hovered() {
                ui.painter().rect_filled(r, CornerRadius::same(8), p.hover_bg);
            }
            let font = if on { FontId::new(13.0, socle::theme::bold()) } else { FontId::proportional(13.0) };
            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, nom, font, if on { p.text } else { p.muted });
            if resp.on_hover_text(&tip).clicked() && !on {
                choix = Some(i == 1);
            }
        }
        choix
    }

    /// Titre de section. Pour l'accès rapide : glisser des dossiers dessus les ajoute, et le clic
    /// droit propose de rétablir les entrées par défaut.
    fn section(&self, ui: &mut Ui, title: &str, acts: &mut Vec<Action>, kind: Option<SectionKind>) {
        let p = self.pal;
        ui.add_space(3.0);
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::click());
        let hover_drop = kind.is_some() && resp.dnd_hover_payload::<DragPaths>().is_some();
        if hover_drop {
            ui.painter().rect_filled(rect, CornerRadius::same(5), p.sel_bg);
        }
        ui.painter().text(pos2(rect.left() + 10.0, rect.center().y), egui::Align2::LEFT_CENTER, title.to_uppercase(), FontId::new(10.5, socle::theme::bold()), p.muted);
        if let Some(SectionKind::Quick) = kind {
            if let Some(d) = resp.dnd_release_payload::<DragPaths>() {
                let dirs: Vec<PathBuf> = d.0.iter().filter(|x| x.is_dir()).cloned().collect();
                if !dirs.is_empty() {
                    acts.push(Action::Place(PlaceAction::QuickAdd(dirs)));
                }
            }
            let custom = self.s.quick_custom.is_some();
            resp.on_hover_text(tr!("Glisser un dossier ici pour l’ajouter")).context_menu(|ui| {
                if ui.add_enabled(custom, egui::Button::new(tr!("Par défaut"))).clicked() {
                    acts.push(Action::Place(PlaceAction::QuickReset));
                    ui.close();
                }
            });
        }
        ui.add_space(4.0);
    }

    /// En-tête d'un groupe d'épingles : ▸/▾ + nom ; clic = replier ; clic droit = renommer,
    /// supprimer ; on peut y déposer des dossiers (épingler) ou une épingle (déplacer).
    fn group_header(&self, ui: &mut Ui, g: usize, gr: &PinGroup, acts: &mut Vec<Action>) -> egui::Response {
        let p = self.pal;
        ui.add_space(3.0);
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::click());
        let dropping = resp.dnd_hover_payload::<DragPaths>().is_some() || resp.dnd_hover_payload::<SideDrag>().is_some();
        let bg = if dropping { p.sel_bg } else if resp.hovered() { p.hover_bg } else { Color32::TRANSPARENT };
        ui.painter().rect_filled(rect, CornerRadius::same(5), bg);
        let chev = if gr.collapsed { Icon::ChevronRight } else { Icon::ChevronDown };
        crate::ui::paint_icon(ui, pos2(rect.left() + 9.0, rect.center().y), 12.0, chev, p.muted);
        let name = group_name(&gr.name).to_uppercase();
        let label = if gr.collapsed { format!("{}  ({})", name, gr.paths.len()) } else { name };
        ui.painter().text(pos2(rect.left() + 19.0, rect.center().y), egui::Align2::LEFT_CENTER, label, FontId::new(10.5, socle::theme::bold()), p.muted);
        // « + » : nouveau groupe (sous le dernier groupe)
        let plus = Rect::from_center_size(pos2(rect.right() - 12.0, rect.center().y), vec2(18.0, 18.0));
        let plus_r = (g + 1 == self.s.pin_groups.len()).then(|| ui.interact(plus, ui.id().with(("groupe_plus", g)), Sense::click()));
        if let Some(pr) = &plus_r {
            crate::ui::paint_icon(ui, plus.center(), 12.0, Icon::Plus, if pr.hovered() { p.text } else { p.muted });
        }
        if let Some(pr) = plus_r {
            if pr.on_hover_text(tr!("Nouveau groupe")).clicked() {
                acts.push(Action::Place(PlaceAction::GroupNew(None)));
            }
        }
        ui.add_space(4.0);
        if resp.clicked() {
            acts.push(Action::Place(PlaceAction::GroupToggle(g)));
        }
        if let Some(d) = resp.dnd_release_payload::<DragPaths>() {
            for dir in d.0.iter().filter(|x| x.is_dir()) {
                acts.push(Action::Place(PlaceAction::PinInto(dir.clone(), g)));
            }
        }
        if let Some(SideDrag::Pin(fg, fi)) = resp.dnd_release_payload::<SideDrag>().map(|d| *d) {
            acts.push(Action::Place(PlaceAction::MovePin { from: (fg, fi), to: (g, gr.paths.len()) }));
        }
        resp.clone().on_hover_text(tr!("Dépose un dossier pour l’épingler")).context_menu(|ui| {
            if ui.button(tr!("Renommer le groupe…")).clicked() {
                acts.push(Action::Place(PlaceAction::GroupRename(g)));
                ui.close();
            }
            if g > 0 && ui.button(tr!("Monter")).clicked() {
                acts.push(Action::Place(PlaceAction::GroupMove(g, g - 1)));
                ui.close();
            }
            if g + 1 < self.s.pin_groups.len() && ui.button(tr!("Descendre")).clicked() {
                acts.push(Action::Place(PlaceAction::GroupMove(g, g + 2)));
                ui.close();
            }
            if ui.button(tr!("Nouveau groupe…")).clicked() {
                acts.push(Action::Place(PlaceAction::GroupNew(None)));
                ui.close();
            }
            ui.separator();
            if ui.button(RichText::new(tr!("Supprimer le groupe")).color(p.del)).clicked() {
                acts.push(Action::Place(PlaceAction::GroupDelete(g)));
                ui.close();
            }
        });
        resp
    }

    /// Une entrée de la barre latérale : clic = ouvrir, clic molette = nouvel onglet, glisser =
    /// réordonner (si `drag`), déposer des fichiers = les déplacer dans ce dossier.
    #[allow(clippy::too_many_arguments)]
    fn side_item(
        &self,
        ui: &mut Ui,
        icon: Icon,
        name: &str,
        path: &PathBuf,
        drag: Option<SideDrag>,
        acts: &mut Vec<Action>,
        extra_menu: impl FnOnce(&App, &mut Ui, &mut Vec<Action>),
    ) -> egui::Response {
        self.side_item_n(ui, icon, name, "", path, drag, acts, extra_menu)
    }

    /// Comme `side_item`, avec un nombre à droite (changements d'un arbre de travail).
    #[allow(clippy::too_many_arguments)]
    fn side_item_n(
        &self,
        ui: &mut Ui,
        icon: Icon,
        name: &str,
        droite: &str,
        path: &PathBuf,
        drag: Option<SideDrag>,
        acts: &mut Vec<Action>,
        extra_menu: impl FnOnce(&App, &mut Ui, &mut Vec<Action>),
    ) -> egui::Response {
        let p = self.pal;
        let cur = &self.tab().path;
        let on = cur == path;
        let sense = if drag.is_some() { Sense::click_and_drag() } else { Sense::click() };
        let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), sense);
        let files_over = r.dnd_hover_payload::<DragPaths>().is_some();
        let side_over = r.dnd_hover_payload::<SideDrag>().is_some();
        // élément actif : aplat + barre d'accent à gauche ; survol en fondu bref
        if files_over {
            ui.painter().rect_filled(rect, CornerRadius::same(6), p.sel_bg);
        } else {
            socle::theme::anim::fond(ui, rect, &r, on, p.hover_bg, p.sel_bg, CornerRadius::same(9));
        }
        if on {
            ui.painter().rect_filled(Rect::from_min_size(pos2(rect.left(), rect.top() + 8.0), vec2(3.0, 16.0)), CornerRadius::same(2), p.accent);
        }
        if side_over {
            // trait d'insertion
            let y = if drop_after(ui, &r) { rect.bottom() } else { rect.top() };
            ui.painter().line_segment([pos2(rect.left() + 4.0, y), pos2(rect.right() - 4.0, y)], egui::Stroke::new(2.0, p.accent));
        }
        let color = self.color_of(path);
        crate::ui::paint_icon(ui, pos2(rect.left() + 22.0, rect.center().y), 17.0, icon, color.unwrap_or(if on { p.accent } else { p.muted }));
        let font = if on { FontId::new(13.5, socle::theme::bold()) } else { FontId::proportional(13.5) };
        socle::ui::paint_text_left(ui, rect, rect.left() + 40.0, name, font, color.unwrap_or(p.text), rect.width() - 46.0 - if droite.is_empty() { 0.0 } else { 14.0 + 8.0 * droite.len() as f32 });
        if !droite.is_empty() {
            socle::ui::paint_text_right(ui, rect, rect.right() - 12.0, droite, FontId::proportional(12.5), p.live);
        }
        if r.clicked() {
            acts.push(Action::Navigate(path.clone()));
        }
        if r.middle_clicked() {
            acts.push(Action::NewTab(path.clone()));
        }
        if let Some(d) = drag {
            if r.drag_started() {
                r.dnd_set_drag_payload(d);
            }
        }
        if let Some(d) = r.dnd_release_payload::<DragPaths>() {
            let copy = ui.input(|i| i.modifiers.ctrl);
            acts.push(Action::DropInto { paths: d.0.clone(), dst: path.clone(), copy });
        }
        let r = r.on_hover_text(if crate::recents::is_recents(path) { tr!("Fichiers modifiés récemment, tous disques").to_string() } else { path.display().to_string() });
        let is_dir = !crate::recents::is_recents(path);
        r.context_menu(|ui| {
            self.menu_ouvrir_ailleurs(ui, path, acts);
            if is_dir && ui.button(tr!("Terminal ici")).clicked() {
                acts.push(Action::Terminal(path.clone()));
                ui.close();
            }
            if is_dir && ui.button(tr!("Doublons…")).clicked() {
                acts.push(Action::Doublons(path.clone()));
                ui.close();
            }
            extra_menu(self, ui, acts);
            if is_dir {
                self.color_menu(ui, std::slice::from_ref(path), acts);
            }
        });
        r
    }
}

/// Icône d'une entrée par défaut de l'accès rapide (clé française enregistrée), dossier sinon.
fn quick_icon(name: &str) -> Icon {
    match name {
        "Bureau" => Icon::Panel,
        "Documents" => Icon::TextFile,
        "Téléchargements" => Icon::Download,
        "Images" => Icon::Image,
        "Musique" => Icon::Audio,
        "Vidéos" => Icon::Video,
        "Dossier perso" => Icon::Home,
        _ => Icon::Folder,
    }
}

#[derive(Clone, Copy)]
enum SectionKind {
    Quick,
}

/// Le pointeur est-il dans la moitié basse de l'entrée (dépôt après elle) ?
fn drop_after(ui: &Ui, r: &egui::Response) -> bool {
    ui.input(|i| i.pointer.interact_pos()).map(|pos| pos.y > r.rect.center().y).unwrap_or(false)
}

/// Actions de la barre latérale, des groupes et des couleurs.
pub enum PlaceAction {
    /// Couleur n° 1..=8, ou 0 pour aucune.
    SetColor(Vec<PathBuf>, u8),
    QuickAdd(Vec<PathBuf>),
    QuickRemove(usize),
    QuickMove(usize, usize),
    QuickReset,
    PinInto(PathBuf, usize),
    Unpin(PathBuf),
    MovePin { from: (usize, usize), to: (usize, usize) },
    GroupToggle(usize),
    GroupNew(Option<PathBuf>),
    GroupRename(usize),
    GroupDelete(usize),
    GroupMove(usize, usize),
}

/// Logo du panneau : l'icône de l'appli (carte en verre), réduite une fois à la taille exacte en pixels.
fn logo_texture(ctx: &egui::Context, px: u32) -> egui::TextureHandle {
    let id = egui::Id::unique("explorateur-logo");
    let px = px.clamp(16, 128);
    if let Some((n, t)) = ctx.data(|d| d.get_temp::<(u32, egui::TextureHandle)>(id))
        && n == px
    {
        return t;
    }
    let img = image::load_from_memory(include_bytes!("../assets/icon128.png")).map(|i| i.to_rgba8()).unwrap_or_else(|_| image::RgbaImage::new(1, 1));
    let img = image::imageops::resize(&img, px, px, image::imageops::FilterType::Lanczos3);
    let tex = ctx.load_texture("explorateur-logo", egui::ColorImage::from_rgba_unmultiplied([px as usize, px as usize], img.as_raw()), egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, (px, tex.clone())));
    tex
}
