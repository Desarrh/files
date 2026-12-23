//! Dessin de l'interface.
use crate::app::{Act, Action, App, Confirm, Conflit, DragPaths, Sort, MARK_SECS};
use crate::fsx::{self, Entry};
use crate::git::{self, LineKind};
use egui::{
    pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, Rect, RichText, Sense, Stroke,
    StrokeKind, Ui,
};
use socle::icons::{self, Icon, Look};
use socle::ui::Command;
use socle::theme::blend;
use socle::tr;
use socle::ui::{ago, paint_text_left, paint_text_right};
use std::path::PathBuf;

const ROW_H: f32 = socle::theme::dim::LIGNE;
/// Marge entre le bord de la fenêtre et les blocs de verre ; écart entre deux blocs.
const MARGE: i8 = 14;
const ECART: f32 = 10.0;

/// Icône vectorielle d'une entrée (dossier, ou d'après l'extension).
pub fn entry_icon(e: &Entry) -> Icon {
    if e.is_dir { Icon::Folder } else { Icon::for_extension(&e.ext) }
}

/// Peint une icône carrée de côté `size` centrée en `c`.
pub fn paint_icon(ui: &Ui, c: egui::Pos2, size: f32, icon: Icon, color: Color32) {
    icons::paint(ui.painter(), Rect::from_center_size(c, vec2(size, size)), icon, color);
}

/// Nom d'un élément, la partie trouvée par la recherche en accent. Dans un chemin, seul le nom
/// (après la dernière barre) peut l'être : c'est lui qui a été cherché.
#[allow(clippy::too_many_arguments)]
pub fn paint_nom(ui: &Ui, rect: Rect, x: f32, texte: &str, cherche: &str, font: FontId, color: Color32, accent: Color32, max_w: f32) {
    if cherche.is_empty() {
        paint_text_left(ui, rect, x, texte, font, color, max_w);
        return;
    }
    let debut = texte.rfind('\\').map_or(0, |i| i + 1);
    let marques = socle::fuzzy::highlight(&texte[debut..], cherche);
    let mut job = egui::text::LayoutJob::default();
    let format = |c: Color32| egui::TextFormat { font_id: font.clone(), color: c, ..Default::default() };
    // morceaux de même couleur
    let mut morceau = texte[..debut].to_string();
    let mut trouve = false;
    for (i, c) in texte[debut..].chars().enumerate() {
        let m = marques.binary_search(&i).is_ok();
        if m != trouve {
            job.append(&std::mem::take(&mut morceau), 0.0, format(if trouve { accent } else { color }));
            trouve = m;
        }
        morceau.push(c);
    }
    job.append(&morceau, 0.0, format(if trouve { accent } else { color }));
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_w.max(8.0));
    let g = ui.painter().layout_job(job);
    ui.painter().galley(pos2(x, rect.center().y - g.size().y / 2.0), g, color);
}

/// Décalage vertical qui centre les lettres (et non la ligne, dont les marges dépendent de la police).
fn centrage_lettres(ui: &Ui, police: FontId) -> f32 {
    let g = ui.painter().layout_no_wrap("H".into(), police, Color32::WHITE);
    g.size().y / 2.0 - g.mesh_bounds.center().y
}

/// Boutons de la barre rangés dans le menu « … » (fenêtre étroite).
#[derive(Clone, Copy)]
struct Repli {
    secondaires: bool,
    vues: bool,
}

/// Long menu : toujours en entier, jamais de défilement (demande de l'utilisateur). egui le remonte
/// pour qu'il tienne dans la fenêtre ; dans une fenêtre trop basse, le bas dépasse. Interligne un
/// peu serré, le même quelle que soit la fenêtre : sa taille ne change jamais.
fn menu_fixe(ui: &mut Ui, contenu: impl FnOnce(&mut Ui)) {
    ui.spacing_mut().item_spacing.y = ui.spacing().item_spacing.y.min(2.0);
    contenu(ui);
    #[cfg(test)]
    crate::tests::noter(ui, "menu", ui.min_rect());
}

impl App {
    pub fn draw(&mut self, ui: &mut Ui) {
        // Habillage : fond propre à la vue, fond prêt reçu du thread, palette adaptée au fond.
        self.hab.vue(if self.s.dev { "dev" } else { "bureau" });
        self.hab.debut(ui.ctx());
        self.pal = *self.hab.palette();
        // Blocs de verre séparés, posés sur le fond visible entre eux : barre latérale, onglets
        // (pastilles), barre d'adresse, contenu, aperçu. Dedans, des aplats nets et des traits fins.
        self.draw_sidebar(ui);
        let (marge, ecart) = (self.marge(), self.ecart());
        egui::CentralPanel::default()
            .frame(Frame::NONE.inner_margin(Margin { left: 0, right: marge as i8, top: marge as i8, bottom: marge as i8 }))
            .show(ui, |ui| {
                self.draw_tabs(ui);
                // (choisir une vue dans la barre quitte les doublons)
                let vue = (self.grille(), self.s.space_map, self.s.dev);
                self.draw_toolbar(ui);
                if vue != (self.grille(), self.s.space_map, self.s.dev) {
                    self.doublons_cacher();
                }
                // L'aperçu se retire tant que la fenêtre ne laisse pas assez de place aux fichiers.
                let pour_fichiers = if self.split_other.is_some() { 560.0 } else { 360.0 };
                let libre = ui.available_width() - pour_fichiers;
                let doublons = self.doublons_visibles();
                if (self.s.preview && !self.s.dev || doublons) && libre >= 220.0 {
                    egui::Panel::right("preview")
                        .resizable(true)
                        .default_size(300.0 + ecart)
                        .min_size(220.0)
                        .max_size(libre)
                        .show_separator_line(false)
                        .frame(Frame::NONE.inner_margin(Margin { left: ecart as i8, ..Margin::ZERO }))
                        .show(ui, |ui| {
                            let r = ui.max_rect();
                            ui.expand_to_include_rect(r); // (sinon le panneau rétrécit à son contenu)
                            self.verre_r(ui, r, 16.0);
                            let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink(14.0)));
                            self.draw_preview(&mut c);
                        });
                }
                egui::CentralPanel::default().frame(Frame::NONE).show(ui, |ui| {
                    self.verre_r(ui, ui.max_rect(), 16.0);
                    self.draw_status(ui);
                    self.draw_maj(ui);
                    if doublons {
                        self.draw_doublons(ui);
                        return;
                    }
                    if self.s.dev {
                        self.draw_dev(ui);
                        return;
                    }
                    match self.split_other {
                        Some(other) if other < self.tabs.len() => self.draw_split(ui, other),
                        _ => {
                            self.draw_head(ui);
                            self.draw_files(ui);
                        }
                    }
                });
            });
        self.draw_drag_ghost(ui);
        self.draw_confirm(ui);
        self.draw_blocage(ui);
        self.draw_conflit(ui);
        self.draw_fermeture(ui);
        self.draw_sync_windows(ui);
        self.draw_share_windows(ui);
        self.draw_coffre(ui);
        self.draw_telephone(ui);
        self.draw_name_prompt(ui);
        self.draw_palette_and_help(ui);
        self.draw_batch(ui);
        self.draw_goto(ui);
        self.draw_fullview(ui);
        self.draw_apparence(ui);
    }

    /// Surface de verre (sur un fond d'image) ou surface opaque du thème (fond uni), avec son liseré.
    pub fn verre_r(&self, ui: &Ui, r: Rect, rayon: f32) {
        let rayon = self.coin(rayon);
        let c = self.hab.cadre();
        self.hab.marquer(ui.ctx(), r, rayon);
        ui.painter().rect(r, CornerRadius::same(rayon as u8), c.fill, c.stroke, StrokeKind::Inside);
    }

    /// Accent pour du texte : rapproché de la couleur du texte, l'accent tiré d'un fond d'écran étant
    /// souvent trop pâle pour se lire sur du verre clair.
    pub fn accent_texte(&self) -> Color32 {
        blend(self.pal.accent, self.pal.text, if self.hab.sombre() { 0.15 } else { 0.5 })
    }

    /// Texte posé sur le rouge du thème (clair en thème sombre, foncé en thème clair).
    pub fn sur_rouge(&self) -> Color32 {
        if self.hab.sombre() { Color32::from_rgb(0x2A, 0x10, 0x10) } else { Color32::WHITE }
    }

    /// Rayon d'un bloc de la maquette, à l'échelle des coins choisis (Apparence ; 12 = défaut).
    pub fn coin(&self, r: f32) -> f32 {
        self.hab.apparence.arrondi.map_or(r, |a| (r * f32::from(a) / 12.0).round())
    }

    /// Marge autour des blocs et écart entre eux, à la densité choisie.
    pub fn marge(&self) -> f32 {
        (MARGE as f32 * self.hab.densite()).round()
    }
    pub fn ecart(&self) -> f32 {
        (ECART * self.hab.densite()).round()
    }

    /// Hauteur d'une ligne de la liste : densité, et assez pour un texte agrandi.
    fn ligne(&self, ui: &Ui) -> f32 {
        (ROW_H * self.hab.densite()).round().max((ui.text_style_height(&egui::TextStyle::Body) + 8.0).round())
    }

    /// Part de l'opacité choisie par l'utilisateur (1 = verre normal, 0 = opacité 0 %) : les
    /// aplats que l'appli peint elle-même sur le verre la suivent, pour laisser voir le fond.
    pub fn opacite(&self) -> f32 {
        if !self.hab.avec_image() {
            return 1.0;
        }
        (self.pal.surface.a() as f32 / 255.0 / 0.55).min(1.0)
    }

    /// Aplat clair peint sur le verre (onglet actif, carte choisie, boutons), à l'opacité choisie.
    pub fn voile(&self, clair: f32, sombre: f32) -> Color32 {
        Color32::WHITE.gamma_multiply(if self.hab.sombre() { sombre } else { clair } * self.opacite())
    }

    /// Fenêtre « Apparence » (fond, flou, accent, animations) : l'onglet commun du socle. Tant
    /// qu'elle est ouverte, une image déposée sur la fenêtre devient le fond (ailleurs, déposer copie).
    fn draw_apparence(&mut self, ui: &mut Ui) {
        if !self.apparence_ouverte {
            return;
        }
        let mut open = true;
        // une colonne qui défile : fond, puis texte, densité, coins, nuit, thèmes, raccourcis
        let haut = (ui.ctx().content_rect().height() - 160.0).max(200.0);
        egui::Window::new(tr!("Apparence"))
            .id(egui::Id::new("apparence"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(540.0)
            .show(ui.ctx(), |ui| {
                // captures (`CAPTURE_DEFILER`) : seulement le bas (texte, nuit, thèmes, raccourcis)
                let bas = socle::testmode::enabled() && std::env::var("CAPTURE_DEFILER").is_ok_and(|v| !v.is_empty());
                egui::ScrollArea::vertical().max_height(haut).min_scrolled_height(haut.min(600.0)).show(ui, |ui| {
                    if !bas {
                        self.maj.bloc(ui, &self.pal);
                        ui.add_space(14.0);
                    }
                    if bas {
                        self.hab.reglages_perso(ui);
                    } else {
                        self.hab.reglages(ui);
                    }
                    ui.add_space(14.0);
                    ui.label(egui::RichText::new(tr!("Raccourcis")).size(socle::theme::taille::TITRE).strong());
                    ui.add_space(4.0);
                    self.editeur_raccourcis(ui);
                });
            });
        if !open {
            ui.ctx().data_mut(|d| d.remove::<usize>(crate::coffre_ui::id_raccourcis()));
        }
        self.apparence_ouverte = open;
    }

    /// En-tête de la zone principale : nom du dossier, nombre d'éléments et taille des fichiers.
    fn draw_head(&mut self, ui: &mut Ui) {
        let p = self.pal;
        let t = self.tab();
        let (title, n) = match &t.search {
            Some(s) => (tr!("Résultats dans {dossier}", dossier = t.title()), s.results.len()),
            None => (t.title(), t.entete(&self.sizes).0),
        };
        let taille = if t.search.is_none() { t.entete(&self.sizes).1.texte(self.s.folder_sizes) } else { None };
        // titre centré à 26 du haut, cartes à 54 (maquette A)
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 49.0), Sense::hover());
        let rect = Rect::from_min_size(rect.min, vec2(rect.width(), 52.0));
        let font = FontId::new(18.0, socle::theme::bold());
        let tw = ui.painter().layout_no_wrap(title.clone(), font.clone(), p.text).size().x;
        let w = tw.min(rect.width() * 0.6);
        let x = rect.left() + 20.0;
        paint_text_left(ui, rect, x, &title, font, p.text, w);
        let mut meta = tr!("{n} élément|{n} éléments", n = n);
        if let Some(taille) = taille {
            meta += " · ";
            meta += &taille;
        }
        paint_text_left(ui, rect.translate(vec2(0.0, 1.0)), x + w + 18.0, &meta, FontId::proportional(12.5), p.muted, (rect.width() - w - 54.0).max(0.0));
    }

    /// Double volet : deux dossiers côte à côte. Le volet actif a un liseré bleu ;
    /// cliquer dans l'autre le rend actif (barre d'adresse, raccourcis, sélection).
    fn draw_split(&mut self, ui: &mut Ui, other: usize) {
        let p = self.pal;
        let (left, right) = if self.focus_right { (other, self.active) } else { (self.active, other) };
        let mut want_focus: Option<usize> = None;
        let full = ui.available_rect_before_wrap();
        let gap = 6.0;
        let half = (full.width() - gap) / 2.0;
        let rects = [
            Rect::from_min_size(full.min, vec2(half, full.height())),
            Rect::from_min_size(pos2(full.min.x + half + gap, full.min.y), vec2(half, full.height())),
        ];
        let saved = self.active;
        for (k, ti) in [left, right].into_iter().enumerate() {
            let rect = rects[k];
            let focused = ti == saved;
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt(("pane", k)));
            // en-tête du volet
            let head = Rect::from_min_size(rect.min, vec2(rect.width(), 30.0));
            child.painter().rect_filled(head, CornerRadius::ZERO, if focused { p.soft } else { p.side });
            child.painter().rect_filled(
                Rect::from_min_size(head.min, vec2(head.width(), 3.0)),
                CornerRadius::ZERO,
                if focused { p.accent } else { Color32::TRANSPARENT },
            );
            let title = self.tabs[ti].path.display().to_string();
            paint_text_left(&child, head, head.left() + 12.0, &title, FontId::proportional(12.5), if focused { p.text } else { p.muted }, head.width() - 24.0);
            child.advance_cursor_after_rect(head);
            if !focused && child.input(|i| i.pointer.any_pressed()) && child.rect_contains_pointer(rect) {
                want_focus = Some(ti);
            }
            self.active = ti;
            self.draw_files(&mut child);
            self.active = saved;
        }
        ui.painter().rect_filled(
            Rect::from_min_size(pos2(full.min.x + half, full.min.y), vec2(gap, full.height())),
            CornerRadius::ZERO,
            p.border,
        );
        ui.advance_cursor_after_rect(full);
        if let Some(ti) = want_focus {
            self.split_other = Some(self.active);
            self.active = ti;
            self.focus_right = !self.focus_right;
        }
    }

    // ---------- Onglets ----------
    fn draw_tabs(&mut self, ui: &mut Ui) {
        // Onglets désactivés : pas de barre, sauf s'il en reste d'ouverts (rien ne se perd).
        let caches = usize::from(self.split_other.is_some());
        if !self.s.onglets && self.tabs.len() <= 1 + caches {
            return;
        }
        let p = self.pal;
        let detacher = self.s.plusieurs_fenetres && self.tabs.len() > 1;
        egui::Panel::top("tabs")
            .show_separator_line(false)
            .frame(Frame::NONE.inner_margin(Margin { left: 0, right: 0, top: 0, bottom: self.ecart() as i8 }))
            .show(ui, |ui| {
                egui::ScrollArea::horizontal().id_salt("tabs_scroll").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    // maquette A : onglet actif en verre, les autres posés sur le fond
                    let font = FontId::proportional(13.0);
                    let font_on = FontId::new(13.0, socle::theme::bold());
                    let can_close = self.tabs.len() > 1;
                    let voile = self.voile(0.45, 0.10);
                    for (i, t) in self.tabs.iter().enumerate() {
                        let active = i == self.active;
                        let title = t.title();
                        let text_w = ui.painter().layout_no_wrap(title.clone(), font.clone(), p.text).size().x + if t.has_live() { 14.0 } else { 0.0 };
                        let w = (text_w + 68.0).clamp(100.0, 260.0);
                        let (rect, r) = ui.allocate_exact_size(vec2(w, 36.0), if detacher { Sense::click_and_drag() } else { Sense::click() });
                        #[cfg(test)]
                        crate::tests::noter(ui, "onglet", rect);
                        let hovered = r.hovered();
                        // (tous sur du verre : le fond « Windows » est net, un nom posé dessus serait illisible)
                        self.verre_r(ui, rect, 12.0);
                        let fill = if active { voile } else if hovered { p.hover_bg } else { Color32::TRANSPARENT };
                        ui.painter().rect_filled(rect, CornerRadius::same(12), fill);
                        let ic = if crate::recents::is_recents(&t.path) { Icon::Clock } else { Icon::Folder };
                        // (disque débranché, dossier disparu : grisé, il revient avec lui)
                        let texte = if t.error.is_some() { p.muted } else { p.text };
                        paint_icon(ui, pos2(rect.left() + 18.0, rect.center().y), 15.0, ic, if active && t.error.is_none() { p.accent } else { texte });
                        let mut text_max = rect.width() - 58.0;
                        if t.has_live() {
                            ui.painter().circle_filled(pos2(rect.right() - 36.0, rect.center().y), 3.5, p.live);
                            text_max -= 14.0;
                        }
                        paint_text_left(ui, rect, rect.left() + 32.0, &title, if active { font_on.clone() } else { font.clone() }, texte, text_max);
                        // Bouton fermer : enregistré APRÈS l'onglet pour être au-dessus et recevoir le clic.
                        if can_close {
                            let xr = Rect::from_center_size(pos2(rect.right() - 16.0, rect.center().y), vec2(22.0, 22.0));
                            let xresp = ui.interact(xr, ui.id().with(("tab_close", t.id)), Sense::click());
                            if xresp.hovered() {
                                ui.painter().rect_filled(xr, CornerRadius::same(6), p.soft);
                            }
                            let xc = if xresp.hovered() || active || hovered { p.text } else { p.muted };
                            paint_icon(ui, xr.center(), 12.0, Icon::Close, xc);
                            if xresp.on_hover_text(tr!("Fermer (Ctrl+W)")).clicked() {
                                self.actions.push(Action::CloseTab(i));
                            }
                        }
                        if r.clicked() {
                            self.actions.push(Action::ActivateTab(i));
                        }
                        if r.middle_clicked() {
                            self.actions.push(Action::CloseTab(i));
                        }
                        if let Some(d) = r.dnd_release_payload::<DragPaths>() {
                            let copy = ui.input(|i| i.modifiers.ctrl);
                            self.actions.push(Action::DropInto { paths: d.0.clone(), dst: t.path.clone(), copy });
                        }
                        // tiré hors de la fenêtre : il devient une fenêtre
                        if r.drag_stopped() && ui.input(|i| i.pointer.latest_pos().is_some_and(|p| !i.viewport_rect().contains(p))) {
                            self.actions.push(Action::DetacherOnglet(i));
                        }
                        let r = r.on_hover_text(t.path.display().to_string());
                        if detacher {
                            r.context_menu(|ui| {
                                if ui.button(tr!("Détacher")).clicked() {
                                    self.actions.push(Action::DetacherOnglet(i));
                                    ui.close();
                                }
                            });
                        }
                    }
                    let (r, resp) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::click());
                    self.verre_r(ui, r, 12.0);
                    if resp.hovered() {
                        ui.painter().rect_filled(r, CornerRadius::same(12), p.hover_bg);
                    }
                    paint_icon(ui, r.center(), 16.0, Icon::Plus, p.text);
                    if resp.on_hover_text(if self.s.onglets { tr!("Nouvel onglet (Ctrl+T)") } else { tr!("Nouvelle fenêtre") }).clicked() {
                        self.actions.push(Action::NewTab(PathBuf::new()));
                    }
                });
                });
            });
    }

    // ---------- Barre d'outils ----------
    fn draw_toolbar(&mut self, ui: &mut Ui) {
        let p = self.pal;
        egui::Panel::top("toolbar")
            .exact_size(46.0 + self.ecart())
            .show_separator_line(false)
            .frame(Frame::NONE.inner_margin(Margin { left: 6, right: 8, top: 6, bottom: 6 }).outer_margin(Margin { bottom: self.ecart() as i8, ..Margin::ZERO }))
            .show(ui, |ui| {
                let r = ui.max_rect();
                self.verre_r(ui, Rect::from_min_max(r.min - vec2(6.0, 6.0), r.max + vec2(8.0, 6.0)), 14.0);
                ui.horizontal(|ui| {
                    // Place pour l'adresse une fois tout le reste posé ; s'il en manque, dans l'ordre :
                    // filtre réduit à sa loupe, boutons secondaires dans « … », puis les vues aussi.
                    let k = self.hab.apparence.taille_texte;
                    let (total, pas) = (ui.available_width() - 16.0, 32.0 + ui.spacing().item_spacing.x);
                    let vues = if self.s.dev { 0.0 } else { 3.0 };
                    let filtre_large = total - pas * (7.0 + vues) - 262.0 >= 220.0 * k;
                    let repli = Repli { secondaires: !filtre_large && total - pas * (8.0 + vues) < 210.0 * k, vues: total - pas * (5.0 + vues) < 170.0 * k };
                    let nav = |ui: &mut Ui, icon: Icon, tip: &str, enabled: bool| {
                        let b = ui.add_enabled_ui(enabled, |ui| icons::button(ui, icon, 32.0, Look::tool(&p), tip)).inner;
                        #[cfg(test)]
                        crate::tests::noter(ui, "nav", b.rect);
                        b.clicked()
                    };
                    let (can_back, can_fwd, can_up) =
                        (!self.tab().back.is_empty(), !self.tab().fwd.is_empty(), self.tab().path.parent().is_some());
                    if nav(ui, Icon::ArrowLeft, tr!("Précédent (Alt+←)"), can_back) {
                        self.actions.push(Action::Back);
                    }
                    if nav(ui, Icon::ArrowRight, tr!("Suivant (Alt+→)"), can_fwd) {
                        self.actions.push(Action::Forward);
                    }
                    if nav(ui, Icon::ArrowUp, tr!("Dossier parent (Retour arrière)"), can_up) {
                        self.actions.push(Action::Up);
                    }
                    if !repli.secondaires && nav(ui, Icon::Refresh, tr!("Actualiser (F5)"), true) {
                        self.actions.push(Action::Refresh);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // De droite à gauche
                        let theme_icon = if self.hab.sombre() { Icon::Sun } else { Icon::Moon };
                        let tip = if self.hab.sombre() { tr!("Thème clair") } else { tr!("Thème sombre") };
                        if !repli.secondaires && icons::button(ui, theme_icon, 32.0, Look::tool(&p), tip).clicked() {
                            self.toggle_theme();
                        }
                        self.draw_more_menu(ui, repli);
                        if !repli.secondaires && icons::button(ui, Icon::Settings, 32.0, Look::tool(&p), tr!("Apparence")).clicked() {
                            self.apparence_ouverte = true;
                        }
                        // (Bureau / Dev : en haut de la barre latérale)
                        if !self.s.dev && !repli.vues {
                            ui.add_space(4.0);
                            let (grid, map) = (self.grille() && !self.s.space_map, self.s.space_map);
                            let look = |on: bool| if on { Look::active(&p) } else { Look::tool(&p) };
                            // (de droite à gauche : Liste | Grille | Carte)
                            if icons::button(ui, Icon::Chart, 32.0, look(map), tr!("Carte de l’espace disque (Ctrl+3)")).clicked() {
                                self.s.space_map = true;
                            }
                            if icons::button(ui, Icon::Grid, 32.0, look(grid), tr!("Grille / miniatures (Ctrl+2)")).clicked() {
                                self.choisir_vue(true);
                            }
                            if icons::button(ui, Icon::ListView, 32.0, look(!grid && !map), tr!("Liste détaillée (Ctrl+1)")).clicked() {
                                self.choisir_vue(false);
                            }
                        }
                        ui.add_space(4.0);
                        let ltr = Layout::left_to_right(Align::Center);
                        // Loupe seule : le champ s'ouvre au clic ou avec Ctrl+F, et reste tant qu'on filtre.
                        let id = egui::Id::new("search");
                        let t = self.tab();
                        if filtre_large || !t.filter.is_empty() || t.recursive || ui.memory(|m| m.has_focus(id)) {
                            let champ = (ui.available_width() - pas - 8.0).clamp(90.0, 220.0);
                            ui.allocate_ui_with_layout(vec2(champ + 42.0, 34.0), ltr, |ui| self.draw_search(ui, champ));
                        } else {
                            let b = icons::button(ui, Icon::Search, 32.0, Look::tool(&p), tr!("Filtrer (Ctrl+F)"));
                            #[cfg(test)]
                            crate::tests::noter(ui, "filtre", b.rect);
                            if b.clicked() {
                                ui.memory_mut(|m| m.request_focus(id));
                            }
                        }
                        ui.add_space(4.0);
                        let w = ui.available_width();
                        #[cfg(test)]
                        crate::tests::noter(ui, "adresse", Rect::from_min_size(ui.max_rect().min, vec2(w, 34.0)));
                        if w >= 90.0 {
                            ui.allocate_ui_with_layout(vec2(w, 34.0), ltr, |ui| self.draw_address(ui));
                        }
                    });
                });
            });
    }

    fn draw_more_menu(&mut self, ui: &mut Ui, repli: Repli) {
        let cur = self.tab().path.clone();
        let p = self.pal;
        let more = icons::button(ui, Icon::More, 32.0, Look::tool(&p), tr!("Plus d’options"));
        #[cfg(test)]
        crate::tests::noter(ui, "plus", more.rect);
        egui::Popup::menu(&more).show(|ui| menu_fixe(ui, |ui| {
            ui.set_min_width(240.0);
            // boutons qui ne tiennent pas dans la barre (fenêtre étroite)
            if repli.vues && !self.s.dev {
                let (grid, map) = (self.grille() && !self.s.space_map, self.s.space_map);
                for (nom, actif, g, m) in [
                    (tr!("Liste détaillée (Ctrl+1)"), !grid && !map, false, false),
                    (tr!("Grille / miniatures (Ctrl+2)"), grid, true, false),
                    (tr!("Carte de l’espace disque (Ctrl+3)"), map, grid, true),
                ] {
                    if ui.radio(actif, nom).clicked() {
                        if m { self.s.space_map = true } else { self.choisir_vue(g) }
                        ui.close();
                    }
                }
                ui.separator();
            }
            if repli.secondaires {
                if ui.button(tr!("Actualiser (F5)")).clicked() {
                    self.actions.push(Action::Refresh);
                    ui.close();
                }
                if ui.button(tr!("Apparence")).clicked() {
                    self.apparence_ouverte = true;
                    ui.close();
                }
                if ui.button(if self.hab.sombre() { tr!("Thème clair") } else { tr!("Thème sombre") }).clicked() {
                    self.toggle_theme();
                    ui.close();
                }
                ui.separator();
            }
            let mut hidden = self.s.show_hidden;
            if ui.checkbox(&mut hidden, tr!("Fichiers cachés (Ctrl+H)")).changed() {
                self.s.show_hidden = hidden;
                for t in &mut self.tabs {
                    t.view_dirty = true;
                }
            }
            ui.checkbox(&mut self.s.preview, tr!("Volet d’aperçu"));
            ui.checkbox(&mut self.s.vue_par_dossier, tr!("Vue par dossier")).on_hover_text(tr!("Liste ou grille, retenue pour chaque dossier"));
            ui.add_enabled_ui(self.viewer.is_some(), |ui| {
                ui.checkbox(&mut self.s.use_viewer, tr!("Viewer"))
                    .on_hover_text(tr!("Ouvre médias, PDF, Word et code dans Viewer"))
                    .on_disabled_hover_text(tr!("Viewer introuvable : installe-le avec Copper"));
                ui.checkbox(&mut self.s.quick_viewer, tr!("Espace : lecteur"))
                    .on_hover_text(tr!("Espace ouvre l’aperçu dans Viewer"));
            });
            ui.horizontal(|ui| {
                ui.label(tr!("Icônes des fichiers :"));
                ui.radio_value(&mut self.s.windows_icons, false, tr!("de l’app"));
                ui.radio_value(&mut self.s.windows_icons, true, "Windows")
                    .on_hover_text(tr!("Icônes de Windows"));
            });
            if ui
                .checkbox(&mut self.s.global_index, tr!("Index des disques (Ctrl+P)"))
                .on_hover_text(tr!("Recherche sur les disques et onglet « Récents »"))
                .changed()
            {
                self.suivre_index();
            }
            if ui.checkbox(&mut self.s.folder_sizes, tr!("Taille des dossiers")).changed() {
                for t in &mut self.tabs {
                    t.view_dirty = true;
                }
            }
            // (au moins un des deux : la case seule cochée ne se décoche pas)
            ui.horizontal(|ui| {
                let (o, f) = (self.s.onglets, self.s.plusieurs_fenetres);
                ui.label(tr!("Ouvrir dans :"));
                ui.add_enabled(!o || f, egui::Checkbox::new(&mut self.s.onglets, tr!("Onglets")))
                    .on_hover_text(tr!("Sans onglets, chaque dossier a sa fenêtre"));
                ui.add_enabled(!f || o, egui::Checkbox::new(&mut self.s.plusieurs_fenetres, tr!("Fenêtres")))
                    .on_hover_text(tr!("Ctrl+N : nouvelle fenêtre"));
            });
            let mut split = self.split_other.is_some();
            if ui.checkbox(&mut split, tr!("Double volet (F3)")).changed() {
                self.actions.push(Action::ToggleSplit);
            }
            if ui.button(tr!("Aller à…   Ctrl+P")).clicked() {
                self.actions.push(Action::OpenGoto);
                ui.close();
            }
            #[cfg(windows)]
            {
                let mut def = self.is_default;
                if ui
                    .checkbox(&mut def, tr!("Files par défaut"))
                    .on_hover_text(tr!("Ouvre les dossiers et Win+E avec Files"))
                    .changed()
                {
                    self.set_default_explorer(def);
                }
            }
            self.sync_more_menu(ui);
            if ui.button(tr!("Mes liens d’envoi…")).clicked() {
                self.actions.push(Action::Share(crate::partage_ui::ShareAct::List));
                ui.close();
            }
            ui.separator();
            if ui.button(tr!("Nouveau dossier (Ctrl+Maj+N)")).clicked() {
                self.actions.push(Action::NewFolder);
                ui.close();
            }
            if ui.button(tr!("Nouveau fichier texte")).clicked() {
                self.actions.push(Action::NewFile);
                ui.close();
            }
            ui.separator();
            if ui.button(tr!("Terminal ici")).clicked() {
                self.actions.push(Action::Terminal(cur.clone()));
                ui.close();
            }
            if ui.button(tr!("VS Code")).clicked() {
                self.actions.push(Action::Code(cur.clone()));
                ui.close();
            }
            if ui.button(tr!("Explorateur Windows")).clicked() {
                self.actions.push(Action::Reveal(cur.clone()));
                ui.close();
            }
            if ui.button(tr!("Copier le chemin")).clicked() {
                self.ctx.copy_text(cur.to_string_lossy().into_owned());
                ui.close();
            }
            ui.separator();
            let mut acts = Vec::new();
            self.pin_menu(ui, &cur, &mut acts);
            self.quick_menu(ui, &cur, &mut acts);
            self.actions.extend(acts);
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(socle::tr!(socle::i18n::txt::LANGUE));
                socle::i18n::setting(ui, &mut self.s.langue);
            });
            if ui.checkbox(&mut self.maj.reglages.auto, tr!("Mises à jour auto")).changed() {
                self.s.maj = self.maj.reglages.clone();
            }
            if ui
                .button(tr!("Mise à jour… (v{v})", v = env!("CARGO_PKG_VERSION")))
                .on_hover_text(tr!(socle::i18n::txt::VERSIONS, app = "Files", v = env!("CARGO_PKG_VERSION"), s = socle::VERSION))
                .clicked()
            {
                self.actions.push(Action::CheckUpdate);
                ui.close();
            }
            if ui.button(tr!("Raccourcis (F1)")).clicked() {
                self.show_help = true;
                ui.close();
            }
        }));
    }

    /// Bouton « sous-dossiers » (42 de large) et champ de filtre de `champ` points.
    fn draw_search(&mut self, ui: &mut Ui, champ: f32) {
        let p = self.pal;
        let ai = self.active;
        let recursive = self.tabs[ai].recursive;
        let look = if recursive { Look::active(&p) } else { Look::tool(&p) };
        if icons::button(ui, Icon::SearchDeep, 32.0, look, tr!("Chercher aussi dans les sous-dossiers")).clicked() {
            self.tabs[ai].recursive = !recursive;
            self.actions.push(Action::StartSearch);
        }
        // Autocomplétion (T4) : noms du dossier + recherches passées, Tab complète.
        let hint = if recursive { tr!("Partout dessous") } else { tr!("Filtrer") };
        let mut text = std::mem::take(&mut self.tabs[ai].filter);
        let before = text.clone();
        // champ en pilule claire sans liseré (maquette A) : 30 de haut, arrondi 15. Le cadre
        // rectangulaire du champ du socle est rogné (zone de dessin réduite de 3,5) ; la liste
        // d'autocomplétion, dans sa propre couche, garde sa bordure.
        let id = egui::Id::new("search");
        let focused = ui.memory(|m| m.has_focus(id));
        let field = Rect::from_min_size(pos2(ui.cursor().left(), ui.max_rect().center().y - 16.0), vec2(champ, 32.0));
        #[cfg(test)]
        crate::tests::noter(ui, "filtre", Rect::from_min_max(pos2(ui.max_rect().left(), field.top()), field.max));
        let pill = field.shrink2(vec2(0.0, 1.0));
        let fond = if self.hab.avec_image() { self.voile(0.55, 0.08) } else { p.code };
        ui.painter().rect(pill, CornerRadius::same(15), fond, Stroke::new(1.0, if focused { p.accent } else { Color32::TRANSPARENT }), StrokeKind::Inside);
        if text.is_empty() && !focused && champ >= 200.0 {
            let g = ui.painter().layout_no_wrap(socle::i18n::keys("Ctrl+F").replace('+', " "), FontId::proportional(11.0), p.muted);
            let k = Rect::from_min_size(pos2(pill.right() - 12.0 - g.size().x - 10.0, pill.center().y - 9.0), vec2(g.size().x + 10.0, 18.0));
            ui.painter().rect(k, CornerRadius::same(5), p.soft, Stroke::new(1.0, p.border), StrokeKind::Inside);
            ui.painter().galley(pos2(k.left() + 5.0, k.center().y - g.size().y / 2.0), g, p.muted);
        }
        let mut sp = p;
        sp.code = Color32::TRANSPARENT;
        let clip = ui.clip_rect().intersect(field.shrink(3.5));
        let r = ui
            .scope(|ui| {
                ui.set_clip_rect(clip);
                socle::ui::autocomplete_field(ui, &sp, id, &mut self.filter_field, &self.filter_ac, &mut text, hint, champ)
            })
            .inner;
        let t = &mut self.tabs[ai];
        t.filter = text;
        if t.filter != before {
            t.view_dirty = true;
            if t.recursive {
                self.actions.push(Action::StartSearch);
            }
        }
        if let Some(q) = r.submitted {
            self.filter_ac.history.record(&q);
            self.s.filter_history = self.filter_ac.history.clone();
            // Entrée : ouvrir le premier résultat
            if let Some(e) = self.tabs[ai].entry(0) {
                self.actions.push(Action::Open(e.path.clone()));
            }
        }
    }

    fn draw_address(&mut self, ui: &mut Ui) {
        let p = self.pal;
        let ai = self.active;
        let w = ui.available_width();
        let t = &mut self.tabs[ai];
        // Ligne de 28 de haut, centrée sur les boutons de la barre ; clic sur le vide = saisir le chemin
        let zone = Rect::from_center_size(pos2(ui.max_rect().left() + w / 2.0, ui.max_rect().center().y), vec2(w - 20.0, 28.0));
        if t.address.is_some() {
            // Autocomplétion (T4) : sous-dossiers du chemin tapé (lus sur un thread) + dossiers fréquents.
            let mut text = t.address.take().unwrap_or_default();
            self.refresh_address_candidates(&text);
            let id = egui::Id::new("address");
            let r = socle::ui::autocomplete_field(ui, &p, id, &mut self.addr_field, &self.addr_ac, &mut text, tr!("Chemin du dossier"), w - 4.0);
            if !r.response.has_focus() && !r.response.lost_focus() && !self.addr_focused {
                r.response.request_focus();
                self.addr_focused = true;
            }
            let go = r.submitted.clone();
            let cancel = go.is_none() && r.response.lost_focus() && !r.completed;
            let t = &mut self.tabs[ai];
            t.address = Some(text);
            if let Some(g) = go {
                self.addr_ac.history.record(&g);
                self.s.addr_history = self.addr_ac.history.clone();
                self.addr_focused = false;
                let t = &mut self.tabs[ai];
                t.address = None;
                let g = g.trim().trim_matches('"').to_string();
                let path = if g == "~" { dirs::home_dir().unwrap_or_default() } else { fsx::chemin_saisi(&g) };
                self.actions.push(Action::Navigate(path));
            } else if cancel {
                self.tabs[ai].address = None;
                self.addr_focused = false;
            }
            return;
        }
        let path = t.path.clone();
        if crate::recents::is_recents(&path) {
            ui.scope_builder(egui::UiBuilder::new().max_rect(zone).layout(Layout::left_to_right(Align::Center)), |ui| {
                let (ir, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                icons::paint(ui.painter(), ir, Icon::Clock, p.accent);
                ui.label(RichText::new(tr!("Récents")).color(p.text)).on_hover_text(tr!("Fichiers modifiés récemment, tous disques"));
            });
            return;
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(zone).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let mut parts: Vec<PathBuf> = path.ancestors().map(|a| a.to_path_buf()).collect();
            parts.reverse();
            let n = parts.len();
            let crumb = |part: &PathBuf| {
                part.file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| part.to_string_lossy().trim_end_matches('\\').to_string())
            };
            // Parents masqués (« … ») jusqu'à ce que le chemin tienne dans la barre (au plus 3
            // dossiers affichés après le disque). S'il n'y a toujours pas la place, le disque
            // part aussi et le dossier courant est coupé avec « … ».
            let police = |k: usize| if k + 1 == n { FontId::new(14.0, socle::theme::bold()) } else { FontId::proportional(14.0) };
            let pt = ui.painter().clone();
            let width = |k: usize| pt.layout_no_wrap(crumb(&parts[k]), police(k), p.text).size().x + if k + 1 == n { 18.0 } else { 30.0 };
            const POINTS: f32 = 34.0;
            let room = ui.available_width();
            let mut skip = if n > 5 { n - 3 } else { 0 };
            let mut racine = true;
            let total = |skip: usize, racine: bool| {
                if skip == 0 { (0..n).map(&width).sum::<f32>() } else { (if racine { width(0) } else { 0.0 }) + POINTS + (skip..n).map(&width).sum::<f32>() }
            };
            while skip + 1 < n && total(skip, true) > room {
                skip = (skip.max(1) + 1).min(n - 1);
            }
            if skip > 0 && total(skip, true) > room {
                racine = false;
            }
            let chevron = |ui: &mut Ui| {
                let (r, _) = ui.allocate_exact_size(vec2(16.0, 28.0), Sense::hover());
                paint_icon(ui, r.center(), 12.0, Icon::ChevronRight, p.muted);
            };
            for (k, part) in parts.iter().enumerate() {
                if skip > 0 && k < skip && (k > 0 || !racine) {
                    if k == 1 || (n == 2 && k == 0) {
                        let (r, resp) = ui.allocate_exact_size(vec2(14.0, 28.0), Sense::hover());
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, "…", FontId::proportional(14.0), p.muted);
                        resp.on_hover_text(path.display().to_string());
                        chevron(ui);
                    }
                    continue;
                }
                let name = crumb(part);
                let last = k + 1 == n;
                // Tous les éléments ont la même hauteur (28) : textes et pastille sur la même
                // ligne. Dossier courant : pastille d'accent ; les parents, texte simple.
                let (marge, voulu) = if last { (8.0, width(k) - 2.0) } else { (4.0, width(k) - 20.0) };
                let w = voulu.min(ui.available_width()).max(24.0);
                let (r, b) = ui.allocate_exact_size(vec2(w, 28.0), Sense::click());
                if last {
                    ui.painter().rect_filled(r, CornerRadius::same(8), p.accent.gamma_multiply(if b.hovered() { 0.22 } else { 0.14 }));
                }
                paint_text_left(ui, r.translate(vec2(0.0, centrage_lettres(ui, police(k)))), r.left() + marge, &name, police(k), if last { self.accent_texte() } else { p.text }, w - 2.0 * marge + 0.5);
                let b = if w < voulu { b.on_hover_text(path.display().to_string()) } else { b };
                #[cfg(test)]
                crate::tests::noter(ui, if last { "courant" } else { "parent" }, r);
                if b.clicked() {
                    self.actions.push(Action::Navigate(part.clone()));
                }
                if b.middle_clicked() {
                    self.actions.push(Action::NewTab(part.clone()));
                }
                if let Some(d) = b.dnd_release_payload::<DragPaths>() {
                    let copy = ui.input(|i| i.modifiers.ctrl);
                    self.actions.push(Action::DropInto { paths: d.0.clone(), dst: part.clone(), copy });
                }
                if !last {
                    chevron(ui);
                }
            }
            // le reste de la barre : clic = édition du chemin
            let rest = ui.available_rect_before_wrap();
            let r = ui.interact(rest, ui.id().with("addr_rest"), Sense::click());
            if r.clicked() {
                self.tabs[ai].address = Some(path.to_string_lossy().into_owned());
            }
        });
    }

    // ---------- Barre latérale ----------
    // ---------- Barre d'état ----------
    fn draw_status(&mut self, ui: &mut Ui) {
        let p = self.pal;
        egui::Panel::bottom("status")
            .show_separator_line(false)
            .frame(Frame::NONE.inner_margin(Margin { left: 20, right: 20, top: 6, bottom: 10 }))
            .show(ui, |ui| {
                // À droite d'abord, puis le reste, coupé à la place qui reste.
                let h = ui.spacing().interact_size.y;
                ui.allocate_ui_with_layout(vec2(ui.available_width(), h), Layout::right_to_left(Align::Center), |ui| {
                    let t = self.tab();
                    if t.loading {
                        ui.label(RichText::new(tr!("chargement…")).color(p.muted).size(12.0));
                    } else {
                        let ms = format!("{:.0} ms", t.load_ms.max(1.0));
                        ui.label(RichText::new(&ms).color(p.muted).size(12.0)).on_hover_text(tr!("ouvert en {ms} ms", ms = format!("{:.0}", t.load_ms.max(1.0))));
                    }
                    // (à droite, donc posée avant le texte de gauche : jamais poussée hors de la barre)
                    self.maj.pastille(ui, &p);
                    #[cfg(test)]
                    if self.maj.disponible().is_some() {
                        crate::tests::noter(ui, "installer", ui.min_rect());
                    }
                    if self.doublons.as_ref().is_some_and(|d| !d.visible) && ui.add(egui::Button::new(RichText::new(tr!("Doublons")).size(12.0).underline()).frame(false)).on_hover_text(tr!("Revenir à la recherche de doublons")).clicked() {
                        if let Some(d) = self.doublons.as_mut() {
                            d.visible = true;
                        }
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    // (le nombre d'éléments est dans l'en-tête de la zone principale)
                    let t = self.tab();
                    let (sel, total) = t.choix(&self.sizes);
                    let mut txt = String::new();
                    if let Some(s) = &t.search {
                        if s.running {
                            txt = tr!("{n} résultat…|{n} résultats…", n = s.results.len());
                        }
                    }
                    if !sel.is_empty() {
                        if !txt.is_empty() {
                            txt += " · ";
                        }
                        txt += &tr!("{n} sélectionné|{n} sélectionnés", n = sel.len());
                        if let Some(taille) = total.texte(self.s.folder_sizes) {
                            txt += " · ";
                            txt += &taille;
                        }
                    }
                    if !txt.is_empty() {
                        ui.add(egui::Label::new(RichText::new(txt).color(p.muted).size(12.0)).truncate());
                    }
                    if self.watch_ok {
                        let (r, resp) = ui.allocate_exact_size(vec2(10.0, 12.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 3.0, p.live);
                        resp.on_hover_text(tr!("Suivi en direct"));
                    }
                    if let Some((label, a)) = &self.progress {
                        let compte = if a.total > 1 { format!(" {}/{}", a.fait, a.total) } else { String::new() };
                        let suite = self.debit.texte(a).unwrap_or_else(|| a.nom.clone());
                        ui.add(egui::ProgressBar::new(a.part()).desired_width(180.0).text(format!("{label}{compte} — {suite}"))).on_hover_text(&a.nom);
                        if ui.small_button(tr!("Annuler")).clicked() {
                            self.cancel_ops();
                        }
                    }
                    if let Some((msg, _, err)) = &self.toast {
                        ui.add(egui::Label::new(RichText::new(msg).color(if *err { p.del } else { p.text }).size(12.0)).truncate()).on_hover_text(msg);
                    }
                    });
                });
            });
    }

    /// Avancement ou échec d'une mise à jour, au-dessus de la barre du bas, dans toutes les vues.
    fn draw_maj(&mut self, ui: &mut Ui) {
        egui::Panel::bottom("maj").show_separator_line(false).resizable(false).frame(Frame::NONE).show(ui, |ui| {
            let marge = vec2(10.0, 4.0);
            let mut c = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect().shrink2(marge)));
            self.maj.bandeau(&mut c, &self.pal);
            // rien à dire : aucune place prise
            if c.min_rect().height() > 1.0 {
                ui.allocate_rect(c.min_rect().expand2(marge), Sense::hover());
                #[cfg(test)]
                crate::tests::noter(ui, "maj", c.min_rect());
            }
        });
    }

    // ---------- Fichiers ----------
    fn draw_files(&mut self, ui: &mut Ui) {
        let p = self.pal;
        let ai = self.active;
        // fond : clic = désélection, clic droit = menu du dossier, dépôt = déplacer ici
        let bg = ui.interact(ui.max_rect(), ui.id().with("files_bg"), Sense::click());
        if bg.clicked() {
            self.actions.push(Action::ClearSel);
        }
        let cur = self.tab().path.clone();
        if let Some(d) = bg.dnd_release_payload::<DragPaths>() {
            let copy = ui.input(|i| i.modifiers.ctrl);
            self.actions.push(Action::DropInto { paths: d.0.clone(), dst: cur.clone(), copy });
        }
        let mut acts = Vec::new();
        bg.context_menu(|ui| {
            if ui.button(tr!("Nouveau dossier")).clicked() {
                acts.push(Action::NewFolder);
                ui.close();
            }
            if ui.button(tr!("Nouveau fichier texte")).clicked() {
                acts.push(Action::NewFile);
                ui.close();
            }
            if ui.button(tr!("Coller")).clicked() {
                acts.push(Action::Paste(cur.clone()));
                ui.close();
            }
            if ui.button(tr!("Annuler   Ctrl+Z")).clicked() {
                acts.push(Action::Undo);
                ui.close();
            }
            ui.separator();
            if !crate::recents::is_recents(&cur) && ui.button(tr!("Doublons…")).clicked() {
                acts.push(Action::Doublons(cur.clone()));
                ui.close();
            }
            if !crate::recents::is_recents(&cur) && ui.button(tr!("Recevoir du téléphone…")).on_hover_text(tr!("Par le Wi-Fi, avec un code QR")).clicked() {
                acts.push(Action::Telephone(crate::telephone::Mode::Reception(cur.clone())));
                ui.close();
            }
            if ui.button(tr!("Claude Code ici")).clicked() {
                acts.push(Action::ClaudeHere(cur.clone()));
                ui.close();
            }
            if ui.button(tr!("Actualiser")).clicked() {
                acts.push(Action::Refresh);
                ui.close();
            }
            if ui.button(tr!("Terminal ici")).clicked() {
                acts.push(Action::Terminal(cur.clone()));
                ui.close();
            }
            if ui.button(tr!("VS Code")).clicked() {
                acts.push(Action::Code(cur.clone()));
                ui.close();
            }
            if ui.button(tr!("Propriétés")).clicked() {
                acts.push(Action::Properties(cur.clone()));
                ui.close();
            }
            if ui.button(tr!("Menu Windows")).clicked() {
                acts.push(Action::NativeMenu(vec![cur.clone()]));
                ui.close();
            }
        });
        self.actions.extend(acts);

        let t = &self.tabs[ai];
        if let Some(e) = &t.error {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(tr!("Ouverture impossible")).size(16.0).strong());
                ui.label(RichText::new(e).color(p.muted));
            });
            return;
        }
        // Carte de l'espace : le dossier entier, sans filtre (pas pour l'onglet « Récents »).
        if self.s.space_map && !crate::recents::is_recents(&t.path) && t.filter.is_empty() {
            self.draw_space_map(ui);
            return;
        }
        if t.view.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                let msg = if t.loading {
                    tr!("Chargement…")
                } else if !t.filter.is_empty() {
                    tr!("Aucun résultat")
                } else {
                    tr!("Vide")
                };
                ui.label(RichText::new(msg).color(p.muted).size(15.0));
            });
            return;
        }
        if self.grille() {
            self.draw_grid(ui);
        } else {
            self.draw_list(ui);
        }
    }

    fn sort_header(&mut self, ui: &mut Ui, rect: Rect, label: &str, key: Sort, right: bool) {
        let p = self.pal;
        let r = ui.interact(rect, ui.id().with(("hdr", label)), Sense::click());
        let txt = label.to_uppercase();
        let color = if r.hovered() { p.text } else { p.muted };
        let font = FontId::proportional(socle::theme::taille::ENTETE);
        // Chevron de tri (icône vectorielle) à côté du libellé de la colonne triée
        // (onglet « Récents » : toujours trié par date, du plus récent au plus ancien)
        let (sort, asc) = self.sort_for(&self.tab().path);
        let chevron = (sort == key).then_some(if asc { Icon::ChevronUp } else { Icon::ChevronDown });
        let tw = ui.painter().layout_no_wrap(txt.clone(), font.clone(), color).size().x;
        if right {
            let x = rect.right() - 4.0 - if chevron.is_some() { 14.0 } else { 0.0 };
            paint_text_right(ui, rect, x, &txt, font, color);
            if let Some(ic) = chevron {
                paint_icon(ui, pos2(rect.right() - 10.0, rect.center().y), 11.0, ic, color);
            }
        } else {
            paint_text_left(ui, rect, rect.left(), &txt, font, color, rect.width());
            if let Some(ic) = chevron {
                paint_icon(ui, pos2(rect.left() + tw + 9.0, rect.center().y), 11.0, ic, color);
            }
        }
        if r.clicked() {
            self.actions.push(Action::Sort(key));
        }
    }

    fn draw_list(&mut self, ui: &mut Ui) {
        let p = self.pal;
        let ai = self.active;
        let has_git = self.repo.as_ref().map(|r| r.loaded && self.tab().path.starts_with(&r.root)).unwrap_or(false);
        let searching = self.tab().search.is_some() || crate::recents::is_recents(&self.tab().path);
        // colonnes
        let full = ui.available_rect_before_wrap();
        // Colonnes adaptatives : en largeur réduite (double volet), on masque Type puis Modifié.
        let width = full.width();
        // (largeurs à l'échelle du texte ; la taille part en dernier)
        let k = self.hab.apparence.taille_texte.max(1.0);
        let w_kind = if width > 700.0 * k { 120.0 * k } else { 0.0 };
        let w_date = if width > 480.0 * k { 150.0 * k } else { 0.0 };
        let w_size = if width > 250.0 * k { 86.0 * k } else { 0.0 };
        let w_git = if has_git { 34.0 } else { 0.0 };
        let x_size_r = full.right() - 16.0;
        let x_kind = x_size_r - w_size - w_kind;
        let x_date = x_kind - w_date - 8.0;
        let x_git = x_date - w_git;
        let name_w = (x_git - full.left() - 50.0).max(20.0);
        let header = Rect::from_min_size(full.min, vec2(full.width(), 32.0));
        ui.painter().line_segment([header.left_bottom(), header.right_bottom()], Stroke::new(1.0, p.border));
        let hy = |x0: f32, x1: f32| Rect::from_min_max(pos2(x0, header.top()), pos2(x1, header.bottom()));
        self.sort_header(ui, hy(full.left() + 16.0, x_git - 8.0), tr!("Nom"), Sort::Name, false);
        if w_date > 0.0 {
            self.sort_header(ui, hy(x_date, x_kind - 8.0), tr!("Modifié"), Sort::Modified, false);
        }
        if w_kind > 0.0 {
            self.sort_header(ui, hy(x_kind, x_size_r - w_size), "Type", Sort::Kind, false);
        }
        if w_size > 0.0 {
            self.sort_header(ui, hy(x_size_r - w_size, x_size_r + 4.0), tr!("Taille"), Sort::Size, true);
        }
        ui.advance_cursor_after_rect(header);

        let n = self.tabs[ai].view.len();
        let row_h = self.ligne(ui);
        let row_full = row_h + ui.spacing().item_spacing.y;
        let mut sa = egui::ScrollArea::vertical().auto_shrink([false, false]).min_scrolled_height(0.0).id_salt(("list", self.tabs[ai].id));
        if let Some(target) = self.tabs[ai].scroll_to.take() {
            let off = self.tabs[ai].scroll_offset;
            let vh = self.tabs[ai].view_h;
            let top = target as f32 * row_full;
            if std::mem::take(&mut self.tabs[ai].scroll_center) {
                sa = sa.vertical_scroll_offset((top - (vh - row_full) / 2.0).max(0.0));
            } else if top < off {
                sa = sa.vertical_scroll_offset(top);
            } else if top + row_full > off + vh {
                sa = sa.vertical_scroll_offset(top + row_full - vh);
            }
        }
        let mut acts: Vec<Action> = Vec::new();
        let cherche = crate::filtre::Filtre::lire(&self.tabs[ai].filter).surligne().to_string();
        let accent = self.accent_texte();
        let out = sa.show_rows(ui, row_h, n, |ui, range| {
            for vi in range {
                let t = &self.tabs[ai];
                let Some(e) = t.entry(vi).cloned() else { continue };
                let e = &e;
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::click_and_drag());
                #[cfg(test)]
                crate::tests::noter(ui, "ligne", rect);
                let selected = t.selected.contains(&e.path);
                let mark = t.marks.get(&e.path).copied();
                let renaming = t.renaming.as_ref().map(|r| r.path == e.path).unwrap_or(false);
                // fond
                let drop_hover = e.is_dir && resp.dnd_hover_payload::<DragPaths>().is_some();
                let mut bg = if selected || drop_hover {
                    p.sel_bg
                } else if resp.hovered() {
                    p.hover_bg
                } else {
                    Color32::TRANSPARENT
                };
                let mut live_t = 0.0;
                if let Some(m) = mark {
                    live_t = 1.0 - (m.at.elapsed().as_secs_f32() / MARK_SECS);
                    if live_t > 0.0 && !selected {
                        let target = if m.kind == Act::Created { p.add_bg } else { p.live_bg };
                        bg = blend(if bg == Color32::TRANSPARENT { p.surface } else { bg }, target, live_t);
                    }
                }
                ui.painter().rect_filled(rect.shrink2(vec2(6.0, 0.0)), CornerRadius::same(self.coin(6.0) as u8), bg);
                let eclat = reveal_glow(t, &e.path);
                if eclat > 0.0 {
                    // « Afficher dans le dossier » : la ligne est cerclée d'accent quelques secondes
                    let rr = rect.shrink2(vec2(6.0, 0.0));
                    let rc = CornerRadius::same(self.coin(6.0) as u8);
                    ui.painter().rect_filled(rr, rc, p.accent.gamma_multiply(0.22 * eclat));
                    ui.painter().rect_stroke(rr, rc, Stroke::new(2.0, p.accent.gamma_multiply(eclat)), StrokeKind::Inside);
                }
                if live_t > 0.0 {
                    let c = if mark.map(|m| m.kind) == Some(Act::Created) { p.add } else { p.live };
                    let bar = Rect::from_min_size(pos2(rect.left() + 6.0, rect.top() + 4.0), vec2(3.0, rect.height() - 8.0));
                    ui.painter().rect_filled(bar, CornerRadius::same(1), c.gamma_multiply(live_t.max(0.2)));
                }
                // flèche d'un dossier (déplié sur place) ; son contenu est décalé d'un cran
                let t = &self.tabs[ai];
                let dx = if t.arbre { 10.0 + (f32::from(e.niveau) * 18.0).min(name_w * 0.6) } else { 0.0 };
                if t.arbre && e.is_dir {
                    let ouvert = t.deplies.contains(&e.path);
                    let r = Rect::from_center_size(pos2(rect.left() + 8.0 + dx, rect.center().y), vec2(20.0, row_h));
                    let fr = ui.interact(r, ui.id().with(("deplier", &e.path)), Sense::click());
                    #[cfg(test)]
                    crate::tests::noter(ui, "fleche", r);
                    paint_icon(ui, r.center(), 11.0, if ouvert { Icon::ChevronDown } else { Icon::ChevronRight }, if fr.hovered() { p.text } else { p.muted });
                    if fr.clicked() {
                        acts.push(Action::Deplier(e.path.clone(), !ouvert));
                    }
                }
                let name_w = (name_w - dx).max(20.0);
                // icône + nom
                let tint = self.color_of(&e.path);
                let icon_color = tint.unwrap_or(if e.is_dir { p.accent } else { p.muted });
                self.paint_entry_icon(ui, pos2(rect.left() + 26.0 + dx, rect.center().y), 16.0, e, icon_color);
                // pastille de synchro, en bas à droite de l'icône
                if let Some((icon, c)) = self.sync_badge(&e.path) {
                    let at = pos2(rect.left() + 33.0 + dx, rect.center().y + 6.0);
                    ui.painter().circle_filled(at, 6.0, p.surface);
                    socle::icons::paint(ui.painter(), Rect::from_center_size(at, vec2(10.0, 10.0)), icon, c);
                }
                let name = if searching { e.display.clone().unwrap_or_else(|| e.name.clone()) } else { e.name.clone() };
                let name_color = tint.unwrap_or(if e.hidden { p.muted } else { p.text });
                if !renaming {
                    paint_nom(ui, rect, rect.left() + 42.0 + dx, &name, &cherche, FontId::proportional(13.5), name_color, accent, name_w);
                }
                // git
                if has_git {
                    if let Some(k) = self.git_kind(&e.path) {
                        let c = match k {
                            git::Kind::Untracked | git::Kind::Added => p.add,
                            git::Kind::Deleted => p.del,
                            _ => p.live,
                        };
                        ui.painter().text(pos2(x_git + 8.0, rect.center().y), Align2::LEFT_CENTER, k.letter(), FontId::monospace(12.5), c);
                    }
                }
                // date (« modifié il y a 3 s » quand c'est live)
                let (date, dc) = match mark {
                    Some(m) if live_t > 0.0 => (format!("{} · {}", m.kind.label(), ago(m.at.elapsed().as_secs_f32())), if m.kind == Act::Created { p.add } else { p.live }),
                    _ => (fsx::human_time(self.date_of(e)), p.muted),
                };
                if w_date > 0.0 {
                    paint_text_left(ui, rect, x_date, &date, FontId::proportional(12.5), dc, w_date);
                }
                if w_kind > 0.0 {
                    paint_text_left(ui, rect, x_kind, &fsx::kind_label(e), FontId::proportional(12.5), p.muted, w_kind - 8.0);
                }
                if w_size == 0.0 {
                    // (volet très étroit : le nom prend toute la ligne)
                } else if !e.is_dir {
                    paint_text_right(ui, rect, x_size_r, &fsx::human_size(e.size), FontId::proportional(12.5), p.muted);
                } else if self.s.folder_sizes {
                    // taille du dossier, calculée en arrière-plan
                    let txt = match self.sizes.map.get(&e.path) {
                        Some(s) => fsx::human_size(*s),
                        None if self.sizes.is_pending(&e.path) => "…".into(),
                        None => String::new(),
                    };
                    paint_text_right(ui, rect, x_size_r, &txt, FontId::proportional(12.5), p.muted.gamma_multiply(0.85));
                }
                if renaming {
                    let r_rect = Rect::from_min_max(pos2(rect.left() + 38.0 + dx, rect.top() + 2.0), pos2(rect.left() + 42.0 + dx + name_w, rect.bottom() - 2.0));
                    self.rename_box(ui, r_rect, &mut acts);
                }
                self.row_interactions(ui, &resp, e.clone(), selected, &mut acts);
            }
        });
        let t = &mut self.tabs[ai];
        t.scroll_offset = out.state.offset().y;
        t.view_h = out.inner_rect.height();
        self.actions.extend(acts);
    }

    fn draw_grid(&mut self, ui: &mut Ui) {
        let p = self.pal;
        let ai = self.active;
        // grandes vignettes : colonnes d'au moins 180 px étirées sur toute la largeur
        let (gap, k) = ((12.0 * self.hab.densite()).round(), self.hab.apparence.taille_texte);
        let avail = ui.available_width() - 32.0;
        if ui.rect_contains_pointer(ui.max_rect()) {
            let z = ui.input(|i| i.zoom_delta());
            self.s.vignettes = (self.s.vignettes * z).clamp(0.6, 3.0);
        }
        let v = self.s.vignettes;
        let cols = ((avail + gap) / (160.0 * v + gap)).floor().max(1.0) as usize;
        let cell_w = ((avail - gap * (cols as f32 - 1.0)) / cols as f32).min(300.0 * v.max(1.0));
        let thumb_h = (cell_w * 0.47).round();
        // maquette A : carte = vignette + 58, 12 entre deux rangées
        let card_h = thumb_h + (58.0 * k).round();
        let cell_h = card_h + gap - ui.spacing().item_spacing.y;
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("grid_cols"), cols));
        let n = self.tabs[ai].view.len();
        let rows = n.div_ceil(cols);
        let row_full = cell_h + ui.spacing().item_spacing.y;
        let mut sa = egui::ScrollArea::vertical().auto_shrink([false, false]).min_scrolled_height(0.0).id_salt(("grid", self.tabs[ai].id));
        if let Some(target) = self.tabs[ai].scroll_to.take() {
            let row = target / cols;
            let off = self.tabs[ai].scroll_offset;
            let vh = self.tabs[ai].view_h;
            let top = row as f32 * row_full;
            if std::mem::take(&mut self.tabs[ai].scroll_center) {
                sa = sa.vertical_scroll_offset((top - (vh - row_full) / 2.0).max(0.0));
            } else if top < off {
                sa = sa.vertical_scroll_offset(top);
            } else if top + row_full > off + vh {
                sa = sa.vertical_scroll_offset(top + row_full - vh);
            }
        }
        let mut acts = Vec::new();
        let searching = self.tabs[ai].search.is_some() || crate::recents::is_recents(&self.tabs[ai].path);
        let cherche = crate::filtre::Filtre::lire(&self.tabs[ai].filter).surligne().to_string();
        let accent = self.accent_texte();
        // carte choisie / survolée : aplat clair sur le verre (maquette A), à l'opacité choisie
        let (carte_sel, carte_survol) = if self.hab.avec_image() { (self.voile(0.7, 0.10), self.voile(0.45, 0.06)) } else { (p.sel_bg, p.hover_bg) };
        let out = sa.show_rows(ui, cell_h, rows, |ui, range| {
            for row in range {
                let (row_rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), cell_h), Sense::hover());
                for c in 0..cols {
                    let vi = row * cols + c;
                    let t = &self.tabs[ai];
                    let Some(e) = t.entry(vi).cloned() else { break };
                    let rect = Rect::from_min_size(pos2(row_rect.left() + 16.0 + c as f32 * (cell_w + gap), row_rect.top()), vec2(cell_w, card_h));
                    let resp = ui.interact(rect, ui.id().with(("cell", &e.path)), Sense::click_and_drag());
                    let selected = t.selected.contains(&e.path);
                    let mark = t.marks.get(&e.path).copied();
                    let renaming = t.renaming.as_ref().map(|r| r.path == e.path).unwrap_or(false);
                    let drop_hover = e.is_dir && resp.dnd_hover_payload::<DragPaths>().is_some();
                    // (survol sans fondu : une animation par cellule garderait un état par fichier vu)
                    let bg = if drop_hover {
                        p.sel_bg
                    } else if selected {
                        carte_sel
                    } else if resp.hovered() {
                        carte_survol
                    } else {
                        Color32::TRANSPARENT
                    };
                    let rc = CornerRadius::same(self.coin(12.0) as u8);
                    ui.painter().rect_filled(rect, rc, bg);
                    if selected {
                        ui.painter().rect_stroke(rect, rc, Stroke::new(2.0, p.accent), StrokeKind::Inside);
                    }
                    let eclat = reveal_glow(t, &e.path);
                    if eclat > 0.0 {
                        ui.painter().rect_filled(rect, rc, p.accent.gamma_multiply(0.22 * eclat));
                        ui.painter().rect_stroke(rect.expand(2.0), rc, Stroke::new(3.0, p.accent.gamma_multiply(eclat)), StrokeKind::Outside);
                    }
                    let thumb = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(cell_w - 16.0, thumb_h));
                    let mut drawn = false;
                    if e.has_thumb() {
                        if let Some(tex) = self.thumbs.get(&e.path, if cell_w > 330.0 { 640 } else { 320 }) {
                            paint_thumb(ui, &tex, thumb, 9);
                            drawn = true;
                        }
                        if e.is_video() {
                            play_badge(ui, thumb.center(), 18.0);
                        }
                    }
                    if !drawn {
                        ui.painter().rect_filled(thumb, CornerRadius::same(9), p.soft);
                    }
                    // changé sur le disque : étiquette « modifié · 3 s » sur la vignette, qui s'estompe
                    if let Some(m) = mark {
                        let lt = 1.0 - m.at.elapsed().as_secs_f32() / MARK_SECS;
                        if lt > 0.0 {
                            let col = if m.kind == Act::Created { p.add } else { p.live };
                            let txt = format!("{} · {}", m.kind.label(), ago(m.at.elapsed().as_secs_f32()));
                            let g = ui.painter().layout_no_wrap(txt, FontId::new(10.5, socle::theme::bold()), Color32::WHITE.gamma_multiply(lt.max(0.3)));
                            let lr = Rect::from_min_size(thumb.min + vec2(6.0, 6.0), vec2(g.size().x + 20.0, 20.0));
                            ui.painter().rect_filled(lr, CornerRadius::same(10), col.gamma_multiply(lt.max(0.3)));
                            ui.painter().galley(pos2(lr.left() + 10.0, lr.center().y - g.size().y / 2.0), g, Color32::WHITE);
                        }
                    }
                    let tint = self.color_of(&e.path);
                    if !drawn {
                        let col = tint.unwrap_or(if e.is_dir { p.accent } else { p.muted });
                        self.paint_entry_icon(ui, thumb.center(), 44.0, &e, col);
                    }
                    if let (Some(c), true) = (tint, drawn) {
                        // couleur sur une miniature : pastille dans le coin
                        ui.painter().circle_filled(pos2(thumb.right() - 9.0, thumb.top() + 9.0), 5.0, c);
                    }
                    let name = if searching { e.display.clone().unwrap_or_else(|| e.name.clone()) } else { e.name.clone() };
                    let name_rect = Rect::from_min_size(pos2(rect.left() + 10.0, thumb.bottom() + 6.0), vec2(cell_w - 20.0, 20.0 * k));
                    if renaming {
                        self.rename_box(ui, name_rect, &mut acts);
                    } else {
                        let font = if selected { FontId::new(13.0, socle::theme::bold()) } else { FontId::proportional(13.0) };
                        paint_nom(ui, name_rect, name_rect.left(), &name, &cherche, font, tint.unwrap_or(p.text), accent, name_rect.width());
                    }
                    let meta = if e.is_dir { tr!("Dossier").to_string() } else { fsx::human_size(e.size) };
                    let meta_rect = name_rect.translate(vec2(0.0, 18.0 * k));
                    paint_text_left(ui, meta_rect, meta_rect.left(), &meta, FontId::proportional(11.5), p.muted, meta_rect.width());
                    self.row_interactions(ui, &resp, e, selected, &mut acts);
                }
            }
        });
        let t = &mut self.tabs[ai];
        t.scroll_offset = out.state.offset().y;
        t.view_h = out.inner_rect.height();
        self.actions.extend(acts);
    }

    fn rename_box(&mut self, ui: &mut Ui, rect: Rect, acts: &mut Vec<Action>) {
        let ai = self.active;
        let Some(r) = self.tabs[ai].renaming.as_mut() else { return };
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        let mut out = egui::TextEdit::singleline(&mut r.text).desired_width(rect.width()).show(&mut child);
        if r.fresh {
            r.fresh = false;
            // Sélectionner le nom sans l'extension, comme l'Explorateur
            let is_dir = r.path.is_dir();
            let stem_len = if is_dir {
                r.text.chars().count()
            } else {
                match r.text.rfind('.') {
                    Some(i) if i > 0 => r.text[..i].chars().count(),
                    _ => r.text.chars().count(),
                }
            };
            use egui::text::{CCursor, CCursorRange};
            out.state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(stem_len))));
            out.state.store(ui.ctx(), out.response.id);
            out.response.request_focus();
        }
        if out.response.lost_focus() {
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                acts.push(Action::CancelRename);
            } else {
                acts.push(Action::CommitRename);
            }
        }
    }

    fn row_interactions(&mut self, ui: &mut Ui, resp: &egui::Response, e: Entry, selected: bool, acts: &mut Vec<Action>) {
        let mods = ui.input(|i| i.modifiers);
        if resp.clicked() {
            acts.push(Action::Select { path: e.path.clone(), ctrl: mods.command, shift: mods.shift });
        }
        if resp.double_clicked() {
            acts.push(Action::Open(e.path.clone()));
        }
        if resp.middle_clicked() && e.is_dir {
            acts.push(Action::NewTab(e.path.clone()));
        }
        if resp.secondary_clicked() && !selected {
            acts.push(Action::SelectOnly(e.path.clone()));
        }
        // (liste gardée : elle n'est recopiée qu'au moment d'agir)
        let targets = if selected { self.tab().choix(&self.sizes).0 } else { std::rc::Rc::new(vec![e.path.clone()]) };
        // Maj+clic droit : directement le menu complet de Windows (comme dans l'Explorateur)
        if resp.secondary_clicked() && mods.shift {
            acts.push(Action::NativeMenu(targets.to_vec()));
        }
        if resp.drag_started() {
            resp.dnd_set_drag_payload(DragPaths(targets.to_vec()));
        }
        if e.is_dir {
            if let Some(d) = resp.dnd_release_payload::<DragPaths>() {
                acts.push(Action::DropInto { paths: d.0.clone(), dst: e.path.clone(), copy: mods.ctrl });
            }
        }
        let tab_path = self.tab().path.clone();
        let multi = self.tab().selected.len() > 1 && selected;
        let split = self.split_other.is_some();
        let has_viewer = self.viewer.is_some();
        if mods.shift {
            return;
        }
        let p = self.pal;
        resp.context_menu(|ui| menu_fixe(ui, |ui| {
            ui.set_min_width(230.0);
            if ui.button(tr!("Ouvrir")).clicked() {
                acts.push(Action::Open(e.path.clone()));
                ui.close();
            }
            if e.is_dir {
                self.menu_ouvrir_ailleurs(ui, &e.path, acts);
                if ui.button(tr!("Doublons…")).clicked() {
                    acts.push(Action::Doublons(e.path.clone()));
                    ui.close();
                }
                if ui.button(tr!("Terminal ici")).clicked() {
                    acts.push(Action::Terminal(e.path.clone()));
                    ui.close();
                }
            } else if ui.button(tr!("Ouvrir avec…")).clicked() {
                acts.push(Action::OpenWith(e.path.clone()));
                ui.close();
            }
            if !e.is_dir && has_viewer && crate::viewer::handles(&e.ext) {
                if ui.button(tr!("Ouvrir avec Viewer")).clicked() {
                    acts.push(Action::OpenInViewer(targets.to_vec()));
                    ui.close();
                }
            }
            if !e.is_dir && has_viewer && !crate::viewer::targets(&e.ext).is_empty() {
                ui.menu_button(tr!("Convertir en"), |ui| {
                    let same = |f: &str| f == e.ext || (f == "jpg" && e.ext == "jpeg") || (f == "tiff" && e.ext == "tif");
                    // D'après le lecteur (--formats) s'il sait répondre, sinon la liste interne.
                    for t in self.convert_targets(&e.ext).iter().filter(|t| !same(&t.ext)) {
                        let label = if t.label.is_empty() { t.ext.to_uppercase() } else { t.label.clone() };
                        let b = ui.button(label);
                        let b = if t.detail.is_empty() { b } else { b.on_hover_text(&t.detail) };
                        if b.clicked() {
                            acts.push(Action::Convert(t.ext.clone(), targets.to_vec()));
                            ui.close();
                        }
                    }
                });
            }
            if !e.is_dir && !crate::coffre::est_coffre(&e.path) && socle::images::is_supported(&e.path) && ui.button(tr!("Mettre en fond ici")).clicked() {
                acts.push(Action::SetBackground(e.path.clone()));
                ui.close();
            }
            if ui.button(tr!("VS Code")).clicked() {
                acts.push(Action::Code(e.path.clone()));
                ui.close();
            }
            if e.display.is_some() && ui.button(tr!("Voir dans son dossier")).clicked() {
                acts.push(Action::ShowInFolder(e.path.clone()));
                ui.close();
            }
            ui.separator();
            if ui.button(tr!("Couper   Ctrl+X")).clicked() {
                acts.push(Action::Copy(true));
                ui.close();
            }
            if ui.button(tr!("Copier   Ctrl+C")).clicked() {
                acts.push(Action::Copy(false));
                ui.close();
            }
            if e.is_dir && ui.button(tr!("Coller ici")).clicked() {
                acts.push(Action::Paste(e.path.clone()));
                ui.close();
            }
            if ui.button(tr!("Copier le chemin   Ctrl+Maj+C")).clicked() {
                acts.push(Action::CopyPath);
                ui.close();
            }
            if split {
                if ui.button(tr!("Copier à côté   F6")).clicked() {
                    acts.push(Action::ToOtherPane(false));
                    ui.close();
                }
                if ui.button(tr!("Déplacer à côté   Maj+F6")).clicked() {
                    acts.push(Action::ToOtherPane(true));
                    ui.close();
                }
            }
            ui.separator();
            if !multi && ui.button(RichText::new(tr!("Renommer   F2")).color(self.accent_texte())).clicked() {
                acts.push(Action::StartRename(e.path.clone()));
                ui.close();
            }
            if multi && ui.button(RichText::new(tr!("Renommer en lot…   F2")).color(self.accent_texte())).clicked() {
                acts.push(Action::OpenBatchRename);
                ui.close();
            }
            if ui.button(tr!("Compresser en .zip")).clicked() {
                acts.push(Action::Zip(targets.to_vec()));
                ui.close();
            }
            if e.ext == "zip" && ui.button(tr!("Extraire ici")).clicked() {
                acts.push(Action::Unzip(e.path.clone()));
                ui.close();
            }
            if ui.button(RichText::new(tr!("Corbeille   Suppr")).color(p.del)).clicked() {
                acts.push(Action::Trash);
                ui.close();
            }
            if ui.button(RichText::new(tr!("Supprimer   Maj+Suppr")).color(p.del).strong()).clicked() {
                acts.push(Action::AskDelete);
                ui.close();
            }
            ui.separator();
            self.color_menu(ui, &targets, acts);
            if e.is_dir {
                self.pin_menu(ui, &e.path, acts);
                self.quick_menu(ui, &e.path, acts);
            }
            self.sync_menu(ui, &e.path, e.is_dir, acts);
            self.share_menu(ui, &targets, acts);
            if ui.button(tr!("Vers le téléphone…")).on_hover_text(tr!("Par le Wi-Fi, avec un code QR")).clicked() {
                acts.push(Action::Telephone(crate::telephone::Mode::Envoi(targets.to_vec())));
                ui.close();
            }
            if ui.button(tr!("Explorateur Windows")).clicked() {
                acts.push(Action::Reveal(e.path.clone()));
                ui.close();
            }
            if ui.button(tr!("Claude Code ici")).clicked() {
                acts.push(Action::ClaudeHere(if e.is_dir { e.path.clone() } else { tab_path.clone() }));
                ui.close();
            }
            if ui.button(tr!("Propriétés")).clicked() {
                acts.push(Action::Properties(e.path.clone()));
                ui.close();
            }
            ui.separator();
            if ui.button(tr!("Menu Windows   Maj+clic droit")).clicked() {
                acts.push(Action::NativeMenu(targets.to_vec()));
                ui.close();
            }
        }));
    }

    // ---------- Aperçu ----------
    fn draw_preview(&mut self, ui: &mut Ui) {
        let p = self.pal;
        let t = self.tab();
        let (sel, total) = t.choix(&self.sizes);
        let doublons = self.doublons.as_ref().filter(|d| d.visible);
        let focus = if let Some(d) = doublons {
            d.focus.clone()
        } else if sel.len() == 1 {
            t.source().iter().find(|e| e.path == sel[0]).cloned()
        } else {
            None
        };
        if doublons.is_some() && focus.is_none() {
            ui.label(RichText::new(tr!("Aucun fichier choisi")).color(p.muted));
            return;
        }
        if doublons.is_none() && sel.len() > 1 {
            let taille = total.texte(self.s.folder_sizes);
            ui.label(RichText::new(tr!("{n} sélectionné|{n} sélectionnés", n = sel.len())).size(15.0).strong());
            ui.label(RichText::new(taille.unwrap_or_default()).color(p.muted));
            return;
        }
        let Some(e) = focus else {
            ui.label(RichText::new(t.title()).size(15.0).strong());
            ui.label(RichText::new(tr!("{n} élément|{n} éléments", n = t.propres().count())).color(p.muted));
            return;
        };
        // Coffre : aucun aperçu (contenu chiffré), juste de quoi l'ouvrir.
        if crate::coffre::est_coffre(&e.path) {
            ui.label(RichText::new(&e.name).size(15.0).strong());
            ui.label(RichText::new(tr!("Coffre chiffré")).color(p.muted));
            if ui.button(tr!("Ouvrir")).clicked() {
                self.actions.push(Action::Coffre(Some(e.path.clone())));
            }
            return;
        }
        let w = ui.available_width();
        let box_h = (w * 0.647).clamp(150.0, 240.0); // (176 pour 272 de large, comme la maquette)
        let (rect, _) = ui.allocate_exact_size(vec2(w, box_h), Sense::hover());
        let mut drawn = false;
        if e.has_thumb() {
            if let Some(tex) = self.thumbs.get(&e.path, 640) {
                // ombre douce sous l'image (maquette A : flou 20, 8 vers le bas, noir 18 %) ;
                // une seule, dans l'aperçu qui ne défile pas
                ui.painter().add(egui::Shadow { offset: [0, 8], blur: 20, spread: 0, color: Color32::BLACK.gamma_multiply(0.18) }.as_shape(rect, CornerRadius::same(12)));
                paint_thumb(ui, &tex, rect, 12);
                drawn = true;
            }
            if e.is_video() {
                // Cliquer sur l'aperçu lance la vidéo dans le lecteur par défaut.
                play_badge(ui, rect.center(), 28.0);
                let r = ui.interact(rect, ui.id().with("preview_play"), Sense::click());
                if r.on_hover_text(tr!("Lire la vidéo")).clicked() {
                    self.actions.push(Action::Open(e.path.clone()));
                }
                drawn = true;
            }
        }
        let text_preview = if !e.is_dir && !e.has_thumb() && (fsx::is_text_ext(&e.ext) || e.size < 64 * 1024) {
            self.text_preview(&e.path, e.modified)
        } else {
            None
        };
        if !drawn {
            ui.painter().rect_filled(rect, CornerRadius::same(12), p.soft);
            if let Some(txt) = &text_preview {
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(10.0)));
                egui::ScrollArea::both().id_salt("txtprev").auto_shrink([false, false]).show(&mut child, |ui| {
                    let lines: String = txt.lines().take(300).collect::<Vec<_>>().join("\n");
                    ui.label(RichText::new(lines).monospace().size(11.5).color(p.text));
                });
            } else {
                let col = self.color_of(&e.path).unwrap_or(if e.is_dir { p.accent } else { p.muted });
                paint_icon(ui, rect.center(), 64.0, entry_icon(&e), col);
            }
        }
        // Mesures de la maquette A (en points, depuis le bas de l'image) : nom +24, type +46,
        // détails toutes les 32 à partir de +76 (trait fin sous chacun), puis les boutons.
        let x0 = rect.left() + 4.0;
        let x1 = rect.right() - 4.0;
        let nom = Rect::from_min_max(pos2(x0, rect.bottom() + 12.0), pos2(x1, rect.bottom() + 36.0));
        paint_text_left(ui, nom, x0, &e.name, FontId::new(17.0, socle::theme::bold()), p.text, nom.width());
        let kind = nom.translate(vec2(0.0, 22.0));
        paint_text_left(ui, kind, x0, &fsx::kind_label(&e), FontId::proportional(12.5), p.muted, kind.width());
        // détails : libellé à gauche, valeur à droite, séparés par des traits fins
        let mut rows: Vec<(&str, String, Color32)> = Vec::new();
        if !e.is_dir && e.has_thumb() && socle::images::is_supported(&e.path) {
            if let Some((w, h)) = self.image_dims(&e.path, e.modified) {
                rows.push((tr!("Dimensions"), format!("{w} × {h}"), p.text));
            }
        }
        if !e.is_dir {
            rows.push((tr!("Taille"), fsx::human_size(e.size), p.text));
        } else if let Some(s) = self.sizes.map.get(&e.path) {
            rows.push((tr!("Taille"), fsx::human_size(*s), p.text));
        }
        rows.push((tr!("Modifié"), fsx::human_time(self.date_of(&e)), p.text));
        if let Some(a) = self.sync_author(&e.path) {
            rows.push((tr!("Par"), a, p.text));
        }
        if let Some(k) = self.git_kind(&e.path) {
            rows.push(("Git", k.label().to_string(), p.live));
        }
        // dossier : les deux derniers niveaux (« Images › Fonds d'écran »), utile dans les
        // résultats de recherche et les récents
        if let Some(parent) = e.path.parent() {
            let noms: Vec<String> = parent.components().rev().take(2).map(|c| c.as_os_str().to_string_lossy().trim_end_matches('\\').to_string()).collect();
            let deux = noms.iter().rev().cloned().collect::<Vec<_>>().join(" › ");
            let large = ui.painter().layout_no_wrap(deux.clone(), FontId::proportional(12.5), p.text).size().x > (rect.width() - 8.0) * 0.62;
            let txt = if large { noms.first().cloned().unwrap_or_default() } else { deux };
            rows.push((tr!("Dossier"), txt, p.text));
        }
        let mut yy = rect.bottom() + 76.0;
        for (k, v, c) in rows {
            let r = Rect::from_min_max(pos2(x0, yy - 12.0), pos2(x1, yy + 12.0));
            paint_text_left(ui, r, x0, k, FontId::proportional(12.5), p.muted, r.width() * 0.4);
            // valeur à droite, abrégée si elle mange le libellé
            let max = r.width() * 0.62;
            if ui.painter().layout_no_wrap(v.clone(), FontId::proportional(12.5), c).size().x > max {
                paint_text_left(ui, r, x1 - max, &v, FontId::proportional(12.5), c, max);
            } else {
                paint_text_right(ui, r, x1, &v, FontId::proportional(12.5), c);
            }
            ui.painter().hline(x0..=x1, yy + 15.0, Stroke::new(1.0, p.border));
            yy += 32.0;
        }
        yy += 10.0;
        // Action principale en grand bouton d'accent : « Mettre en fond ici » pour une image,
        // sinon « Ouvrir » ; les autres en dessous, côte à côte.
        let image = !e.is_dir && socle::images::is_supported(&e.path);
        let (bx0, bx1) = (rect.left() + 2.0, rect.right() - 2.0);
        let big = |ui: &mut Ui, r: Rect, icon: Icon, label: &str| {
            let resp = ui.interact(r, ui.id().with(("apercu_action", label)), Sense::click());
            let fill = if resp.hovered() { blend(p.accent, Color32::BLACK, 0.12) } else { p.accent };
            ui.painter().rect_filled(r, CornerRadius::same(20), fill);
            let g = ui.painter().layout_no_wrap(label.to_string(), FontId::new(14.0, socle::theme::bold()), p.on_accent);
            let x = r.center().x - (g.size().x + 24.0) / 2.0;
            paint_icon(ui, pos2(x + 8.0, r.center().y), 16.0, icon, p.on_accent);
            ui.painter().galley(pos2(x + 24.0, r.center().y - g.size().y / 2.0), g, p.on_accent);
            resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        };
        let fond_bouton = if self.hab.avec_image() { self.voile(0.5, 0.06) } else { Color32::TRANSPARENT };
        let second = |ui: &mut Ui, r: Rect, icon: Icon, label: &str| {
            let resp = ui.interact(r, ui.id().with(("apercu_action2", label)), Sense::click());
            ui.painter().rect(r, CornerRadius::same(18), if resp.hovered() { p.hover_bg } else { fond_bouton }, Stroke::new(1.0, p.border), StrokeKind::Inside);
            paint_icon(ui, pos2(r.left() + 22.0, r.center().y), 15.0, icon, p.text);
            paint_text_left(ui, r, r.left() + 38.0, label, FontId::proportional(13.0), p.text, r.width() - 44.0);
            resp
        };
        let b1 = Rect::from_min_max(pos2(bx0, yy), pos2(bx1, yy + 40.0));
        if image {
            if big(ui, b1, Icon::Image, tr!("Mettre en fond ici")).on_hover_text(tr!("Cette image devient le fond de Files")).clicked() {
                self.actions.push(Action::SetBackground(e.path.clone()));
            }
        } else if big(ui, b1, Icon::Open, tr!("Ouvrir")).clicked() {
            self.actions.push(Action::Open(e.path.clone()));
        }
        let bw = (bx1 - bx0 - 8.0) / 2.0;
        let b2 = Rect::from_min_size(pos2(bx0, yy + 48.0), vec2(bw, 36.0));
        let b3 = Rect::from_min_size(pos2(b2.right() + 8.0, yy + 48.0), vec2(bw, 36.0));
        let copier = if image {
            if second(ui, b2, Icon::Open, tr!("Ouvrir")).clicked() {
                self.actions.push(Action::Open(e.path.clone()));
            }
            second(ui, b3, Icon::Copy, tr!("Chemin")).on_hover_text(tr!("Copier le chemin"))
        } else {
            second(ui, b2.union(b3), Icon::Copy, tr!("Copier le chemin"))
        };
        if copier.clicked() {
            self.ctx.copy_text(e.path.to_string_lossy().into_owned());
            self.toast(tr!("Chemin copié"), false);
        }
        ui.advance_cursor_after_rect(b2.union(b3));
    }

    // ---------- Vue Dev ----------
    fn draw_dev(&mut self, ui: &mut Ui) {
        // diff à droite ; dessous quand la fenêtre est trop étroite pour deux colonnes
        let libre = ui.available_width() - 330.0 * self.hab.apparence.taille_texte.max(1.0);
        let dessous = self.repo.is_some() && libre < 320.0;
        if self.repo.is_some() && !dessous {
            egui::Panel::right("diff")
                .resizable(true)
                .default_size(560.0)
                .min_size(320.0)
                .max_size(libre)
                .frame(Frame::NONE)
                .show(ui, |ui| self.draw_diff_panel(ui));
        } else if self.repo.is_some() {
            let h = ui.available_height();
            egui::Panel::bottom("diff-bas").exact_size((h * 0.55).round()).frame(Frame::NONE).show(ui, |ui| self.draw_diff_panel(ui));
        }
        egui::CentralPanel::default().frame(Frame::NONE).show(ui, |ui| {
            // (fenêtre étroite et basse : les changements d'abord, l'activité revient en agrandissant)
            let h = ui.available_height();
            if !dessous || h >= 300.0 {
                egui::Panel::bottom("activity")
                    .resizable(true)
                    .default_size(260.0)
                    .min_size(120.0)
                    .max_size((h * 0.6).max(120.0))
                    .frame(Frame::NONE.inner_margin(Margin::symmetric(16, 10)))
                    .show(ui, |ui| self.draw_activity(ui));
            }
            egui::CentralPanel::default()
                .frame(Frame::NONE.inner_margin(Margin::symmetric(0, 8)))
                .show(ui, |ui| self.draw_changes(ui));
        });
    }

    fn draw_changes(&mut self, ui: &mut Ui) {
        let p = self.pal;
        let cur = self.tab().path.clone();
        let Some(repo) = self.repo.as_mut() else {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(tr!("Pas de dépôt git")).size(16.0).strong());
                ui.add_space(10.0);
                if ui.button(tr!("Créer un dépôt")).clicked() {
                    self.actions.push(Action::GitInit(cur.clone()));
                }
            });
            return;
        };
        let mut acts = Vec::new();
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            let large = ui.available_width() >= 420.0 * self.hab.apparence.taille_texte.max(1.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(12.0);
                if icons::button(ui, Icon::Refresh, 28.0, Look::tool(&p), tr!("Actualiser le statut git")).clicked() {
                    acts.push(Action::GitRefresh);
                }
                let all = repo.excluded.is_empty();
                if ui.button(if all { tr!("Tout décocher") } else { tr!("Tout cocher") }).clicked() {
                    if all {
                        repo.excluded = repo.changes.iter().map(|c| c.rel.clone()).collect();
                    } else {
                        repo.excluded.clear();
                    }
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(tr!("Changements ({n})", n = repo.changes.len())).size(15.0).strong()).truncate());
                    // (la branche est aussi rappelée au-dessus du message de commit)
                    if large {
                        Frame::new().fill(p.soft).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(8, 2)).show(ui, |ui| {
                            let (ir, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                            icons::paint(ui.painter(), ir, Icon::Git, p.text);
                            ui.label(RichText::new(&repo.branch).monospace().size(12.0));
                        });
                        if !repo.ahead.is_empty() {
                            ui.label(RichText::new(&repo.ahead).color(p.muted).size(12.0));
                        }
                    }
                });
            });
        });
        ui.add_space(4.0);
        if repo.changes.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(if repo.loaded { tr!("Rien à commit") } else { tr!("Chargement…") }).color(p.muted));
            });
            self.actions.extend(acts);
            return;
        }
        let root = repo.root.clone();
        let marks: Vec<(PathBuf, crate::app::Mark)> = self.tabs.iter().flat_map(|t| t.marks.iter().map(|(k, v)| (k.clone(), *v))).collect();
        let recent: std::collections::HashMap<PathBuf, f32> = self
            .activity
            .iter()
            .filter(|a| a.at.elapsed().as_secs_f32() < MARK_SECS)
            .map(|a| (a.path.clone(), 1.0 - a.at.elapsed().as_secs_f32() / MARK_SECS))
            .chain(marks.iter().map(|(k, m)| (k.clone(), 1.0 - m.at.elapsed().as_secs_f32() / MARK_SECS)))
            .collect();
        let repo = self.repo.as_mut().unwrap();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, 34.0, repo.changes.len(), |ui, range| {
            for i in range {
                let ch = repo.changes[i].clone();
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
                let sel = repo.selected.as_ref() == Some(&ch.rel);
                let abs = root.join(ch.rel.replace('/', "\\"));
                let live = recent.get(&abs).copied().unwrap_or(0.0);
                let mut bg = if sel { p.sel_bg } else if resp.hovered() { p.hover_bg } else { Color32::TRANSPARENT };
                if live > 0.0 && !sel {
                    bg = blend(p.surface, p.live_bg, live);
                }
                ui.painter().rect_filled(rect.shrink2(vec2(8.0, 1.0)), CornerRadius::same(6), bg);
                if live > 0.0 {
                    let bar = Rect::from_min_size(pos2(rect.left() + 8.0, rect.top() + 5.0), vec2(3.0, rect.height() - 10.0));
                    ui.painter().rect_filled(bar, CornerRadius::same(1), p.live);
                }
                // case à cocher
                let cb = Rect::from_center_size(pos2(rect.left() + 28.0, rect.center().y), vec2(16.0, 16.0));
                let cb_resp = ui.interact(cb.expand(4.0), ui.id().with(("cb", i)), Sense::click());
                let included = !repo.excluded.contains(&ch.rel);
                ui.painter().rect(cb, CornerRadius::same(4), if included { p.accent } else { p.surface }, Stroke::new(1.5, if included { p.accent } else { p.border }), StrokeKind::Inside);
                if included {
                    paint_icon(ui, cb.center(), 13.0, Icon::Check, p.on_accent);
                }
                if cb_resp.clicked() {
                    if included {
                        repo.excluded.insert(ch.rel.clone());
                    } else {
                        repo.excluded.remove(&ch.rel);
                    }
                }
                let kc = match ch.kind {
                    git::Kind::Untracked | git::Kind::Added => p.add,
                    git::Kind::Deleted => p.del,
                    git::Kind::Conflict => p.del,
                    _ => p.live,
                };
                let right = rect.right() - 16.0;
                let stats_w = 90.0;
                let kind_w = if rect.width() > 360.0 { 80.0 } else { 0.0 }; // (étroit : la couleur du +/− suffit)
                paint_text_left(ui, rect, rect.left() + 48.0, &ch.rel, FontId::monospace(12.5), p.text, right - stats_w - kind_w - rect.left() - 60.0);
                if kind_w > 0.0 {
                    paint_text_left(ui, rect, right - stats_w - kind_w, ch.kind.label(), FontId::proportional(12.0), kc, kind_w);
                }
                let plus = ch.plus.map(|v| format!("+{v}")).unwrap_or_default();
                let minus = ch.minus.filter(|&v| v > 0).map(|v| format!("−{v}")).unwrap_or_default();
                let mr = paint_galley_right(ui, rect, right, &minus, p.del);
                paint_galley_right(ui, rect, mr - 6.0, &plus, p.add);
                if resp.clicked() {
                    acts.push(Action::GitSelect(ch.rel.clone()));
                }
                if resp.double_clicked() {
                    acts.push(Action::Open(abs.clone()));
                }
                resp.context_menu(|ui| {
                    if ui.button(tr!("Ouvrir")).clicked() {
                        acts.push(Action::Open(abs.clone()));
                        ui.close();
                    }
                    if ui.button(tr!("VS Code")).clicked() {
                        acts.push(Action::Code(abs.clone()));
                        ui.close();
                    }
                    if ui.button(tr!("Voir dans son dossier")).clicked() {
                        acts.push(Action::ShowInFolder(abs.clone()));
                        ui.close();
                    }
                    if ui.button(tr!("Copier le chemin")).clicked() {
                        ui.ctx().copy_text(abs.to_string_lossy().into_owned());
                        ui.close();
                    }
                    ui.separator();
                    let label = if ch.kind == git::Kind::Untracked { tr!("Mettre à la corbeille") } else { tr!("Restaurer") };
                    if ui.button(label).clicked() {
                        acts.push(Action::GitRestoreAsk(ch.rel.clone(), ch.kind.nouveau()));
                        ui.close();
                    }
                });
            }
        });
        self.actions.extend(acts);
    }

    fn draw_activity(&mut self, ui: &mut Ui) {
        let p = self.pal;
        let titre = |ui: &mut Ui, pause: bool| {
            ui.label(RichText::new("●").color(if pause { p.muted } else { p.live }));
            ui.label(RichText::new(tr!("Activité en direct")).size(14.0).strong());
        };
        // étroit : le titre sur sa propre ligne
        let large = ui.available_width() >= 440.0 * self.hab.apparence.taille_texte.max(1.0);
        if !large {
            ui.horizontal(|ui| titre(ui, self.activity_paused));
        }
        ui.horizontal(|ui| {
            if large {
                titre(ui, self.activity_paused);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(tr!("Effacer")).clicked() {
                    self.activity.clear();
                }
                let label = if self.activity_paused { tr!("Reprendre") } else { "Pause" };
                if ui.button(label).clicked() {
                    self.activity_paused = !self.activity_paused;
                }
                if self.repo.is_some() {
                    // (disposition de droite à gauche : éléments inversés)
                    let mut seg = if self.activity_by_burst { 1 } else { 0 };
                    if socle::ui::segmented(ui, &p, &mut seg, &[(None, tr!("Fichiers")), (None, "Passes")]) {
                        self.activity_by_burst = seg == 1;
                    }
                }
            });
        });
        ui.add_space(4.0);
        if self.activity_by_burst && self.repo.is_some() {
            self.draw_bursts(ui);
            return;
        }
        if self.activity.is_empty() {
            ui.label(RichText::new(tr!("Aucun changement")).color(p.muted));
            return;
        }
        let root = self.repo.as_ref().map(|r| r.root.clone());
        let mut acts = Vec::new();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, 30.0, self.activity.len(), |ui, range| {
            for i in range {
                let a = &self.activity[i];
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
                let bg = if resp.hovered() { p.hover_bg } else { p.soft };
                ui.painter().rect_filled(rect.shrink2(vec2(0.0, 2.0)), CornerRadius::same(6), bg);
                let col = match a.kind {
                    Act::Created => p.add,
                    Act::Removed => p.del,
                    Act::Modified => p.live,
                };
                paint_text_left(ui, rect, rect.left() + 10.0, &tr!("il y a {duree}", duree = ago(a.at.elapsed().as_secs_f32())), FontId::proportional(11.5), p.muted, 90.0);
                paint_text_left(ui, rect, rect.left() + 100.0, &a.label, FontId::monospace(12.0), p.text, rect.width() - 230.0);
                let what = if a.count > 1 { format!("{} ×{}", a.kind.label(), a.count) } else { a.kind.label().to_string() };
                paint_text_right(ui, rect, rect.right() - 10.0, &what, FontId::proportional(12.0), col);
                if resp.clicked() {
                    if let Some(r) = &root {
                        if let Ok(rel) = a.path.strip_prefix(r) {
                            acts.push(Action::GitSelect(rel.to_string_lossy().replace('\\', "/")));
                        }
                    }
                }
                if resp.double_clicked() && a.kind != Act::Removed {
                    acts.push(Action::ShowInFolder(a.path.clone()));
                }
                resp.on_hover_text(format!("{}\n{}", a.path.display(), fsx::human_time(Some(a.wall))));
            }
        });
        self.actions.extend(acts);
    }

    fn draw_diff_panel(&mut self, ui: &mut Ui) {
        let p = self.pal;
        let mut acts = Vec::new();
        let Some(repo) = self.repo.as_mut() else { return };
        // Zone de commit (en bas) ; elle laisse sa place à la remarque qu'on écrit, pour que les lignes
        // choisies restent visibles (et Ctrl+Entrée n'a alors qu'un sens)
        if self.remarques.saisie.is_none() {
            egui::Panel::bottom("commit")
                .frame(Frame::NONE.inner_margin(Margin::same(14)))
                .show(ui, |ui| {
                    let n = repo.included().len();
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Commit").strong());
                        ui.label(RichText::new(tr!("sur {branche}", branche = repo.branch)).color(p.muted).monospace().size(12.0));
                    });
                    ui.add(
                        egui::TextEdit::multiline(&mut repo.msg)
                            .hint_text(tr!("Message (Ctrl+Entrée)"))
                            .desired_rows(2)
                            .desired_width(f32::INFINITY),
                    );
                    let ctrl_enter = ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter));
                    ui.horizontal(|ui| {
                        let can = n > 0 && !repo.msg.trim().is_empty() && repo.busy.is_none();
                        let label = repo.busy.unwrap_or("");
                        let btn = egui::Button::new(RichText::new(if label.is_empty() { tr!("Commit ({n})", n = n) } else { label.to_string() }).color(p.on_accent).strong())
                            .fill(p.accent)
                            .min_size(vec2(160.0, 36.0));
                        if ui.add_enabled(can, btn).clicked() || (can && ctrl_enter) {
                            acts.push(Action::GitCommit);
                        }
                        let push_label = if repo.ahead.contains(tr!("en avance de")) { format!("Push ({})", repo.ahead) } else { "Push".into() };
                        if ui.add_enabled(repo.busy.is_none(), egui::Button::new(push_label).min_size(vec2(0.0, 36.0))).clicked() {
                            acts.push(Action::GitPush);
                        }
                    });
                    if let Some((m, ok)) = &repo.last {
                        ui.label(RichText::new(m).size(12.0).color(if *ok { p.add } else { p.del }));
                    }
                });
        }
        self.draw_remarques(ui);
        // Passe d'agent affichée : son diff cumulé remplace celui du fichier.
        if let Some(id) = self.burst_view.filter(|id| self.bursts.get(*id).is_some()) {
            self.draw_burst_diff(ui, id, &mut acts);
            self.actions.extend(acts);
            return;
        }
        let Some(repo) = self.repo.as_mut() else { return };
        // En-tête du fichier
        let sel = repo.selected.clone();
        egui::Panel::top("diff_head")
            .frame(Frame::new().fill(p.code).inner_margin(Margin::symmetric(14, 10)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    match &sel {
                        Some(rel) => {
                            // boutons à droite d'abord, puis le chemin, coupé à la place restante
                            let c = repo.changes.iter().find(|c| &c.rel == rel);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if let Some(c) = c {
                                    let jete = c.kind.nouveau();
                                    if ui.button(tr!("Restaurer")).on_hover_text(tr!("Annuler les changements de ce fichier")).clicked() {
                                        acts.push(Action::GitRestoreAsk(rel.clone(), jete));
                                    }
                                    if ui.button(tr!("Ouvrir")).clicked() {
                                        acts.push(Action::Open(repo.root.join(rel.replace('/', "\\"))));
                                    }
                                    ui.label(RichText::new(c.kind.label()).color(p.live).size(12.0));
                                }
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(egui::Label::new(RichText::new(rel).monospace().strong()).truncate()));
                            });
                        }
                        None => {
                            ui.label(RichText::new(tr!("Aucun fichier choisi")).color(p.muted));
                        }
                    }
                });
            });
        // Le diff
        egui::CentralPanel::default().frame(Frame::new().fill(p.code)).show(ui, |ui| {
            if repo.diff_for.is_none() || repo.diff_for != sel {
                if sel.is_some() {
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| ui.label(RichText::new(tr!("Chargement…")).color(p.muted)));
                }
                return;
            }
            if repo.diff.is_empty() {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| ui.label(RichText::new(tr!("Pas de texte à comparer")).color(p.muted)));
                return;
            }
            diff_view(ui, &p, &repo.diff, "diff_scroll", &repo.root, sel.as_deref(), &mut self.remarques);
        });
        self.actions.extend(acts);
    }

    /// Volet de droite quand une passe d'agent est affichée : en-tête + diff cumulé.
    fn draw_burst_diff(&mut self, ui: &mut Ui, id: u64, acts: &mut Vec<Action>) {
        let p = self.pal;
        let Some(b) = self.bursts.get(id) else { return };
        let (n, busy, undone, can) = (b.files.len(), b.busy, b.undo.is_some(), b.closed && b.before.is_some());
        let when = burst_when(b);
        let stats = self.burst_diff.as_ref().filter(|d| d.0 == id).map(|d| (d.2, d.3));
        egui::Panel::top("burst_head").frame(Frame::new().fill(p.code).inner_margin(Margin::symmetric(14, 10))).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr!("Passe {heure}", heure = when)).strong());
                ui.label(RichText::new(tr!("{n} fichier|{n} fichiers", n = n)).color(p.muted).size(12.0));
                if let Some((a, d)) = stats {
                    ui.label(RichText::new(format!("+{a}")).color(p.add).size(12.0));
                    ui.label(RichText::new(format!("−{d}")).color(p.del).size(12.0));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icons::button(ui, Icon::Close, 26.0, Look::tool(&p), tr!("Fermer le diff de la passe")).clicked() {
                        acts.push(Action::BurstView(id));
                    }
                    if busy {
                        ui.spinner();
                    } else if undone {
                        if ui.button(tr!("Rétablir")).on_hover_text(tr!("Remettre les fichiers comme à la fin de la passe")).clicked() {
                            acts.push(Action::BurstRedo(id));
                        }
                    } else if can && ui.button(tr!("Annuler la passe")).on_hover_text(tr!("Remettre tous ses fichiers dans l’état d’avant")).clicked() {
                        acts.push(Action::BurstRestoreAsk(id));
                    }
                });
            });
        });
        let Some(root) = self.bursts.get(id).map(|b| b.root.clone()) else { return };
        let remarques = &mut self.remarques;
        egui::CentralPanel::default().frame(Frame::new().fill(p.code)).show(ui, |ui| match &self.burst_diff {
            Some((i, lines, _, _)) if *i == id => {
                if lines.is_empty() {
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| ui.label(RichText::new(tr!("Pas de texte à comparer")).color(p.muted)));
                } else {
                    diff_view(ui, &p, lines, "burst_diff_scroll", &root, None, remarques);
                }
            }
            _ => {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| ui.label(RichText::new(tr!("Chargement…")).color(p.muted)));
            }
        });
    }

    /// Passes d'agent (E1) : une ligne par passe, dépliable ; un clic affiche son diff cumulé.
    fn draw_bursts(&mut self, ui: &mut Ui) {
        let p = self.pal;
        let Some(root) = self.repo.as_ref().map(|r| r.root.clone()) else { return };
        let ids: Vec<u64> = self.bursts.list.iter().filter(|b| b.root == root).map(|b| b.id).collect();
        if ids.is_empty() {
            ui.label(RichText::new(tr!("Aucune passe")).color(p.muted))
                .on_hover_text(tr!("Fichiers changés d’affilée, regroupés"));
            return;
        }
        let mut acts = Vec::new();
        let mut toggle = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("bursts").show(ui, |ui| {
            for id in ids {
                let Some(b) = self.bursts.get(id) else { continue };
                let open = b.open();
                let expanded = self.burst_expanded.contains(&id);
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
                let bg = if self.burst_view == Some(id) {
                    p.sel_bg
                } else if resp.hovered() {
                    p.hover_bg
                } else if open {
                    blend(p.soft, p.live_bg, 0.8)
                } else {
                    p.soft
                };
                ui.painter().rect_filled(rect.shrink2(vec2(0.0, 2.0)), CornerRadius::same(6), bg);
                if open {
                    let bar = Rect::from_min_size(pos2(rect.left(), rect.top() + 6.0), vec2(3.0, rect.height() - 12.0));
                    ui.painter().rect_filled(bar, CornerRadius::same(1), p.live);
                }
                let cy = rect.center().y;
                paint_icon(ui, pos2(rect.left() + 16.0, cy), 14.0, if expanded { Icon::ChevronDown } else { Icon::ChevronRight }, p.muted);
                paint_text_left(ui, rect, rect.left() + 30.0, &burst_when(b), FontId::monospace(12.0), p.text, 170.0);
                let count = |k: fn(&Act) -> bool| b.files.values().filter(|a| k(a)).count();
                let (c, m, r) = (count(|a| matches!(a, Act::Created)), count(|a| matches!(a, Act::Modified)), count(|a| matches!(a, Act::Removed)));
                let mut parts = vec![tr!("{n} fichier|{n} fichiers", n = b.files.len())];
                if m > 0 {
                    parts.push(tr!("{n} modifié|{n} modifiés", n = m));
                }
                if c > 0 {
                    parts.push(tr!("{n} créé|{n} créés", n = c));
                }
                if r > 0 {
                    parts.push(tr!("{n} supprimé|{n} supprimés", n = r));
                }
                let status = if b.busy {
                    "…"
                } else if b.undo.is_some() {
                    tr!("annulée")
                } else if open {
                    tr!("en cours")
                } else {
                    ""
                };
                paint_text_left(ui, rect, rect.left() + 205.0, &parts.join(" · "), FontId::proportional(12.5), p.text, (rect.width() - 330.0).max(40.0));
                let col = if open { p.live } else { p.muted };
                paint_text_right(ui, rect, rect.right() - 40.0, status, FontId::proportional(12.0), col);
                // Claude Code sur le dépôt (à droite de la ligne)
                let br = Rect::from_center_size(pos2(rect.right() - 18.0, cy), vec2(26.0, 26.0));
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(br));
                if icons::button(&mut child, Icon::Command, 24.0, Look::tool(&p), tr!("Claude Code ici")).clicked() {
                    acts.push(Action::ClaudeHere(root.clone()));
                }
                if resp.clicked() {
                    toggle = Some(id);
                    if self.burst_view != Some(id) {
                        acts.push(Action::BurstView(id));
                    }
                }
                resp.on_hover_text(tr!("Voir le diff"));
                if expanded {
                    for (rel, a) in b.files.iter().take(500) {
                        let (fr, fresp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
                        if fresp.hovered() {
                            ui.painter().rect_filled(fr, CornerRadius::same(4), p.hover_bg);
                        }
                        let kc = match a {
                            Act::Created => p.add,
                            Act::Removed => p.del,
                            Act::Modified => p.live,
                        };
                        paint_text_left(ui, fr, fr.left() + 34.0, rel, FontId::monospace(12.0), p.text, fr.width() - 140.0);
                        paint_text_right(ui, fr, fr.right() - 10.0, a.label(), FontId::proportional(12.0), kc);
                        if fresp.clicked() {
                            acts.push(Action::GitSelect(rel.clone()));
                        }
                        if fresp.double_clicked() && !matches!(a, Act::Removed) {
                            acts.push(Action::ShowInFolder(root.join(rel.replace('/', "\\"))));
                        }
                    }
                    ui.add_space(4.0);
                }
            }
        });
        if let Some(id) = toggle {
            if !self.burst_expanded.remove(&id) {
                self.burst_expanded.insert(id);
            }
        }
        self.actions.extend(acts);
    }

    // ---------- Fenêtres ----------
    fn draw_drag_ghost(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if let Some(payload) = egui::DragAndDrop::payload::<DragPaths>(&ctx) {
            if let Some(pos) = ctx.pointer_interact_pos() {
                let p = self.pal;
                let copy = ctx.input(|i| i.modifiers.ctrl);
                egui::Area::new(egui::Id::new("drag_ghost"))
                    .fixed_pos(pos + vec2(14.0, 10.0))
                    .order(egui::Order::Tooltip)
                    .interactable(false)
                    .show(&ctx, |ui| {
                        Frame::new().fill(p.accent).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(10, 5)).show(ui, |ui| {
                            let n = payload.0.len();
                            let label = if copy { tr!("Copier {n} élément|Copier {n} éléments", n = n) } else { tr!("Déplacer {n} élément|Déplacer {n} éléments", n = n) };
                            ui.label(RichText::new(label).color(p.on_accent));
                        });
                    });
            }
        }
    }

    fn draw_confirm(&mut self, ui: &mut Ui) {
        let Some(c) = &self.confirm else { return };
        let (title, body, yes) = match c {
            Confirm::Delete(paths) => (
                tr!("Supprimer définitivement ?"),
                tr!("{n} élément, sans corbeille. Irréversible.|{n} éléments, sans corbeille. Irréversible.", n = paths.len()),
                tr!("Supprimer"),
            ),
            Confirm::Doublons { n, octets, .. } => (
                tr!("Mettre les doublons à la Corbeille ?"),
                tr!("{n} fichier ({taille}). Une copie de chacun est gardée.|{n} fichiers ({taille}). Une copie de chacun est gardée.", n = n, taille = fsx::human_size(*octets)),
                tr!("Mettre à la Corbeille"),
            ),
            Confirm::Restore { rel, jete } => (
                tr!("Annuler les changements ?"),
                if *jete {
                    tr!("« {rel} » ira à la corbeille.", rel = rel)
                } else {
                    tr!("« {rel} » : retour au dernier commit, modifications perdues.", rel = rel)
                },
                tr!("Restaurer"),
            ),
            Confirm::BurstRestore(id) => {
                let (n, created) = self
                    .bursts
                    .get(*id)
                    .map(|b| (b.restorable().len(), b.files.values().filter(|a| matches!(a, Act::Created)).count()))
                    .unwrap_or((0, 0));
                (
                    tr!("Annuler toute la passe ?"),
                    format!(
                        "{}{}. {}",
                        tr!("{n} fichier remis comme avant|{n} fichiers remis comme avant", n = n),
                        if created > 0 { format!(" ({})", tr!("{n} à la corbeille", n = created)) } else { String::new() },
                        tr!("Réversible.")
                    ),
                    tr!("Annuler la passe"),
                )
            }
        };
        match self.question(ui, "confirmer", title, true, &[yes, tr!("Annuler")], |ui| {
            ui.label(body);
        }) {
            Some(0) => self.confirm_yes(),
            Some(_) => self.confirm = None,
            None => {}
        }
    }

    /// Question au centre de la fenêtre. Le premier bouton est le principal (Entrée), le dernier
    /// ne change rien (Échap). Renvoie le rang du bouton choisi.
    fn question(&self, ui: &mut Ui, id: &str, titre: &str, rouge: bool, boutons: &[&str], corps: impl FnOnce(&mut Ui)) -> Option<usize> {
        use egui::{Event, Key, Modifiers};
        let (p, ctx, id) = (self.pal, ui.ctx().clone(), egui::Id::new(id));
        // Nouvelle : ce qui avait le clavier (recherche, renommage…) le rend.
        let image = ctx.cumulative_pass_nr();
        let nouvelle = ctx.data_mut(|d| d.get_temp::<u64>(id).is_none_or(|v| {
            let trou = v + 1 < image;
            d.insert_temp(id, image);
            trou
        }));
        ctx.data_mut(|d| d.insert_temp(id, image));
        let focus = ctx.memory(|m| m.focused());
        if let Some(f) = focus.filter(|_| nouvelle) {
            ctx.memory_mut(|m| m.surrender_focus(f));
        }
        let mut choix = ctx.input_mut(|i| {
            // (Entrée tenue depuis avant la question : ne répond pas à sa place)
            let franche = i.events.iter().any(|e| matches!(e, Event::Key { key: Key::Enter, pressed: true, repeat: false, .. }));
            if i.consume_key(Modifiers::NONE, Key::Escape) {
                Some(boutons.len() - 1)
            } else {
                // (un bouton choisi avec Tab répond lui-même)
                (!nouvelle && focus.is_none() && i.consume_key(Modifiers::NONE, Key::Enter) && franche).then_some(0)
            }
        });
        egui::Window::new(titre).id(id.with("fenetre")).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(&ctx, |ui| {
            ui.set_max_width(380.0);
            corps(ui);
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                let (fond, texte) = if rouge { (p.del, self.sur_rouge()) } else { (p.accent, p.on_accent) };
                for (i, b) in boutons.iter().enumerate() {
                    let r = if i == 0 { ui.add(egui::Button::new(RichText::new(*b).color(texte).strong()).fill(fond)) } else { ui.button(*b) };
                    if r.clicked() {
                        choix = Some(i);
                    }
                }
            });
        });
        choix
    }

    /// Fermeture demandée pendant une opération.
    fn draw_fermeture(&mut self, ui: &mut Ui) {
        if self.fermeture != crate::app::Fermeture::Question {
            return;
        }
        let titre = match &self.progress {
            Some((label, _)) => tr!("{label} en cours", label = label),
            None => tr!("Travail en cours").to_string(),
        };
        let nom = self.progress.as_ref().map(|p| p.1.nom.clone()).unwrap_or_default();
        match self.question(ui, "fermeture", &titre, false, &[tr!("Finir puis fermer"), tr!("Arrêter"), tr!("Rester")], |ui| {
            ui.add(egui::Label::new(RichText::new(nom).color(self.pal.muted)).truncate());
        }) {
            Some(0) => self.fermeture = crate::app::Fermeture::Attend,
            Some(1) => {
                self.ops.arreter();
                self.fermeture = crate::app::Fermeture::Arret;
            }
            Some(_) => self.fermeture = crate::app::Fermeture::Non,
            None => {}
        }
    }

    /// Noms déjà pris à l'arrivée : une seule réponse pour tous.
    fn draw_conflit(&mut self, ui: &mut Ui) {
        let Some((t, _)) = self.conflits.front().filter(|_| self.confirm.is_none() && self.blocage.is_none()) else { return };
        let id = egui::Id::new("conflit");
        // (lus une fois : la question peut rester longtemps à l'écran)
        let clef = (t.dst.clone(), t.srcs.len(), self.ops_finies);
        let lus = ui.data(|d| d.get_temp::<(_, Vec<PathBuf>, bool, Option<[String; 2]>)>(id)).filter(|l| l.0 == clef);
        let (_, pris, dossiers, detail) = lus.unwrap_or_else(|| {
            let pris = t.pris();
            let dit = |p: &std::path::Path| p.metadata().ok().filter(|m| m.is_file()).map(|m| format!("{} · {}", fsx::human_size(m.len()), fsx::human_time(m.modified().ok())));
            let detail = match pris.as_slice() {
                [s] => dit(s).zip(dit(&t.place(s))).map(|(a, b)| [a, b]),
                _ => None,
            };
            let l = (clef, pris.clone(), pris.iter().any(|p| p.is_dir()), detail);
            ui.data_mut(|d| d.insert_temp(id, l.clone()));
            l
        });
        let nom = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let titre = match pris.as_slice() {
            [s] => tr!("« {nom} » existe déjà", nom = nom(s)),
            v => tr!("{n} nom déjà pris|{n} noms déjà pris", n = v.len()),
        };
        let muet = self.pal.muted;
        match self.question(ui, "conflits", &titre, false, &[tr!("Garder les deux"), tr!("Remplacer"), tr!("Ignorer"), tr!("Annuler")], |ui| {
            if let Some([neuf, vieux]) = &detail {
                egui::Grid::new("versions").num_columns(2).spacing(vec2(14.0, 4.0)).show(ui, |ui| {
                    for (qui, quoi) in [(tr!("Nouveau"), neuf), (tr!("Actuel"), vieux)] {
                        ui.label(RichText::new(qui).color(muet));
                        ui.label(quoi);
                        ui.end_row();
                    }
                });
            } else if pris.len() > 1 {
                for p in pris.iter().take(4) {
                    ui.add(egui::Label::new(nom(p)).truncate());
                }
                if pris.len() > 4 {
                    ui.label("…");
                }
            }
            if dossiers {
                ui.label(RichText::new(tr!("Les dossiers sont fusionnés")).color(muet));
            }
        }) {
            Some(0) => self.repondre_conflit(Some(Conflit::Deux)),
            Some(1) => self.repondre_conflit(Some(Conflit::Remplacer)),
            Some(2) => self.repondre_conflit(Some(Conflit::Ignorer)),
            Some(_) => self.repondre_conflit(None),
            None => {}
        }
    }

    /// Opération arrêtée par un fichier utilisé ailleurs : par qui, et « Réessayer ».
    fn draw_blocage(&mut self, ui: &mut Ui) {
        let Some(b) = self.blocage.as_ref().filter(|_| self.confirm.is_none()) else { return };
        let nom = b.fichiers[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let titre = if b.fichiers.len() == 1 { tr!("Fichier utilisé") } else { tr!("Fichiers utilisés") };
        let quoi = if b.fichiers.len() == 1 { tr!("« {nom} »", nom = nom) } else { tr!("« {nom} » et {n} autre|« {nom} » et {n} autres", nom = nom, n = b.fichiers.len() - 1) };
        let programmes = b.programmes.clone();
        match self.question(ui, "blocage", titre, false, &[tr!("Réessayer"), tr!("Laisser")], |ui| {
            ui.label(RichText::new(quoi).strong());
            ui.add_space(6.0);
            if programmes.is_empty() {
                ui.label(tr!("Programme inconnu"));
            } else {
                ui.label(tr!("Utilisé par :"));
                for nom in programmes.iter().take(6) {
                    ui.label(format!("•  {nom}"));
                }
                if programmes.len() > 6 {
                    ui.label("…");
                }
            }
        }) {
            Some(0) => {
                if let Some(b) = self.blocage.take() {
                    self.ops.submit(b.reprise);
                }
            }
            Some(_) => self.laisser_blocage(),
            None => {}
        }
    }

    /// Palette Ctrl+K (T5) et aide F1, toutes deux du socle, sur la même liste de commandes.
    fn draw_palette_and_help(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let p = self.pal;
        let cmds = self.commands();
        if self.goto.is_none() && self.batch.is_none() && self.fullview.is_none() && !self.saisie_raccourci() {
            self.palette.handle_shortcut(&ctx);
        }
        if let Some(id) = self.palette.show(&ctx, &p, &cmds) {
            self.run_command(&id);
        }
        // F1 : les commandes avec raccourci, plus quelques gestes sans commande.
        let mut help = cmds;
        let geste = |label: &str, keys: &str| Command::new("", label).group(tr!("Gestes")).keys(keys).enabled(false);
        help.extend([
            geste(tr!("Ouvrir"), "Entrée"),
            geste(tr!("Aller à un fichier"), "Lettres"),
            geste(tr!("Déplacer (Ctrl : copier)"), "Glisser"),
            geste(tr!("Ouvrir en onglet"), "Clic molette"),
            geste(tr!("Étendre la sélection"), "Maj+flèches"),
            geste(tr!("Taille des vignettes"), "Ctrl+molette"),
            geste(tr!("Déplier / replier"), "→ / ←"),
            geste(tr!("Filtres"), "type:image ext:pdf size:>10mb dm:7d"),
        ]);
        socle::ui::help_window(&ctx, &p, &mut self.show_help, &help);
    }
}

/// Miniature : une photo (paysage) remplit le cadre, rognée au centre ; une image en hauteur,
/// un document ou une petite icône sont montrés entiers, centrés.
fn paint_thumb(ui: &Ui, tex: &egui::TextureHandle, r: Rect, rayon: u8) {
    let s = tex.size_vec2();
    let (ra, ta) = (r.width() / r.height(), s.x / s.y);
    if ta >= 1.2 && s.x > 128.0 {
        let uv = if ta > ra {
            let w = ra / ta;
            Rect::from_min_max(pos2(0.5 - w / 2.0, 0.0), pos2(0.5 + w / 2.0, 1.0))
        } else {
            let h = ta / ra;
            Rect::from_min_max(pos2(0.0, 0.5 - h / 2.0), pos2(1.0, 0.5 + h / 2.0))
        };
        egui::Image::new((tex.id(), r.size())).uv(uv).corner_radius(CornerRadius::same(rayon)).paint_at(ui, r);
    } else {
        let scale = (r.width() / s.x).min(r.height() / s.y).min(if s.x.max(s.y) <= 128.0 { 8.0 } else { 1.0 });
        let d = Rect::from_center_size(r.center(), s * scale);
        egui::Image::new((tex.id(), d.size())).corner_radius(CornerRadius::same(rayon)).paint_at(ui, d);
    }
}

fn play_badge(ui: &Ui, c: egui::Pos2, r: f32) {
    ui.painter().circle_filled(c, r, Color32::from_black_alpha(150));
    let s = r * 0.45;
    let pts = vec![pos2(c.x - s * 0.7, c.y - s), pos2(c.x - s * 0.7, c.y + s), pos2(c.x + s, c.y)];
    ui.painter().add(egui::Shape::convex_polygon(pts, Color32::WHITE, Stroke::NONE));
}

fn paint_galley_right(ui: &Ui, rect: Rect, right: f32, text: &str, color: Color32) -> f32 {
    if text.is_empty() {
        return right;
    }
    let g = ui.painter().layout_no_wrap(text.to_string(), FontId::monospace(12.0), color);
    let w = g.size().x;
    let y = rect.center().y - g.size().y / 2.0;
    ui.painter().galley(pos2(right - w, y), g, color);
    right - w
}

/// « 14:32:05 → 14:34:10 » (ou « → en cours »).
fn burst_when(b: &crate::bursts::Burst) -> String {
    let t = |t: std::time::SystemTime| chrono::DateTime::<chrono::Local>::from(t).format("%H:%M:%S").to_string();
    if b.open() { tr!("{debut} → en cours", debut = t(b.start)) } else { format!("{} → {}", t(b.start), t(b.end)) }
}

/// Lignes d'un diff (fichier seul ou passe de plusieurs fichiers), virtualisées. Cliquer sur une
/// ligne, glisser ou Maj+clic : remarque sur ces lignes (voir `commentaires.rs`).
fn diff_view(ui: &mut Ui, p: &socle::theme::Palette, lines: &[crate::git::DiffLine], salt: &str, root: &std::path::Path, seul: Option<&str>, rq: &mut crate::commentaires::Remarques) {
    let line_h = 19.0;
    let font = FontId::monospace(12.5);
    let max_chars = lines.iter().map(|l| l.text.len()).max().unwrap_or(40);
    let width = (max_chars as f32 * 7.4 + 110.0).max(ui.available_width());
    egui::ScrollArea::both().auto_shrink([false, false]).id_salt(salt).show_rows(ui, line_h, lines.len(), |ui, range| {
        ui.set_min_width(width);
        let mut fichier = crate::commentaires::fichier_de(lines, range.start.min(lines.len() - 1), seul);
        let bord = ui.clip_rect().left();
        let (maj, tenu, souris) = ui.input(|i| (i.modifiers.shift, i.pointer.primary_down(), i.pointer.latest_pos()));
        for i in range {
            let l = &lines[i];
            let (rect, resp) = ui.allocate_exact_size(vec2(width, line_h), Sense::click_and_drag());
            #[cfg(test)]
            crate::tests::noter(ui, "diff", rect);
            if l.kind == LineKind::File {
                fichier = Some(&l.text);
                ui.painter().rect_filled(rect, CornerRadius::ZERO, p.side);
                ui.painter().text(pos2(rect.left() + 14.0, rect.center().y), Align2::LEFT_CENTER, &l.text, FontId::monospace(12.5), p.accent);
                continue;
            }
            let (bg, fg, sign) = match l.kind {
                LineKind::Add => (p.add_bg, p.add, "+"),
                LineKind::Del => (p.del_bg, p.del, "−"),
                LineKind::Hunk => (p.soft, p.muted, ""),
                LineKind::Ctx | LineKind::File => (Color32::TRANSPARENT, p.text, ""),
            };
            ui.painter().rect_filled(rect, CornerRadius::ZERO, bg);
            if l.kind != LineKind::Hunk {
                let visee = rq.saisie.as_ref().is_some_and(|r| r.vise(root, fichier, l));
                if visee {
                    ui.painter().rect_filled(rect, CornerRadius::ZERO, p.accent.gamma_multiply(0.18));
                }
                if visee || rq.liste.iter().any(|r| r.vise(root, fichier, l)) {
                    ui.painter().rect_filled(Rect::from_min_size(pos2(bord, rect.top()), vec2(3.0, line_h)), CornerRadius::ZERO, p.accent);
                }
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    paint_icon(ui, pos2(bord + 12.0, rect.center().y), 12.0, Icon::Plus, p.accent);
                }
                // début : clic ou glisser ; suite : Maj+clic, ou pointeur tenu sur une autre ligne
                let suite = resp.clicked() && maj && rq.ancre.is_some() || tenu && rq.glisse && souris.is_some_and(|s| rect.y_range().contains(s.y));
                let debut = !suite && (resp.drag_started() || resp.clicked());
                if debut {
                    (rq.ancre, rq.glisse) = (Some(i), resp.drag_started());
                }
                if debut || suite {
                    if let Some(r) = rq.ancre.and_then(|a| crate::commentaires::viser(root, lines, seul, a, i)) {
                        rq.commencer(r);
                    }
                }
                rq.glisse &= tenu;
            }
            let no = l.new_no.or(l.old_no).map(|n| n.to_string()).unwrap_or_default();
            ui.painter().text(pos2(rect.left() + 44.0, rect.center().y), Align2::RIGHT_CENTER, no, font.clone(), p.muted);
            ui.painter().text(pos2(rect.left() + 56.0, rect.center().y), Align2::LEFT_CENTER, sign, font.clone(), fg);
            let text = l.text.replace('\t', "    ");
            ui.painter().text(pos2(rect.left() + 72.0, rect.center().y), Align2::LEFT_CENTER, text, font.clone(), fg);
        }
    });
}

impl App {
    /// Icône d'un élément : icône vectorielle de l'app (ou icône Windows, selon le réglage).
    pub fn paint_entry_icon(&mut self, ui: &Ui, center: egui::Pos2, size: f32, e: &Entry, color: Color32) {
        if self.s.windows_icons {
            if let Some(tex) = self.sysicons.get(e, self.color_of(&e.path)) {
                let side = size * 1.15;
                let r = Rect::from_center_size(center, vec2(side, side));
                ui.painter().image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                return;
            }
        }
        paint_icon(ui, center, size, entry_icon(e), color);
    }
}

/// Intensité du surlignage d'« Afficher dans le dossier » : pleine 3 s, puis s'estompe en 1 s.
fn reveal_glow(t: &crate::app::Tab, path: &std::path::Path) -> f32 {
    match &t.revealed {
        Some((p, at)) if p == path => (4.0 - at.elapsed().as_secs_f32()).clamp(0.0, 1.0),
        _ => 0.0,
    }
}
