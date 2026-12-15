//! Vue « Doublons » : à la place de la liste des fichiers, les groupes de fichiers identiques
//! (`doublons.rs`) triés par place récupérable. Rien n'est coché au départ, et un groupe garde
//! toujours au moins une copie. Changer de dossier cache la vue ; la barre du bas y ramène.
use crate::app::{Action, App, Confirm};
use crate::doublons::{self, Garder, Groupe, Lot, Recherche};
use crate::fsx::{self, Entry};
use crate::ui::paint_icon;
use egui::{Align, Align2, CornerRadius, FontId, Layout, Rect, RichText, Sense, Ui, pos2, vec2};
use socle::icons::{self, Icon, Look};
use socle::tr;
use socle::ui::{paint_text_left, paint_text_right};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

pub struct Doublons {
    dossier: PathBuf,
    /// Dossiers de programmes et de code compris.
    tout: bool,
    pub visible: bool,
    recherche: Recherche,
    annulee: bool,
    pub groupes: Vec<Groupe>,
    /// Groupes triés par place récupérable, et première ligne de chacun dans la liste.
    ordre: Vec<u32>,
    lignes: Vec<u32>,
    /// Totaux et ordre à refaire (au plus deux fois par seconde pendant la recherche).
    change: bool,
    calcule: Instant,
    gain: u64,
    coches: (usize, u64),
    frequents: Option<Vec<PathBuf>>,
    /// Fichier montré dans le volet d'aperçu.
    pub focus: Option<Entry>,
}

impl Doublons {
    fn new(dossier: PathBuf, tout: bool, ctx: &egui::Context) -> Doublons {
        Doublons {
            recherche: doublons::demarrer(dossier.clone(), tout, ctx.clone()),
            dossier,
            tout,
            visible: true,
            annulee: false,
            groupes: Vec::new(),
            ordre: Vec::new(),
            lignes: Vec::new(),
            change: true,
            calcule: Instant::now(),
            gain: 0,
            coches: (0, 0),
            frequents: None,
            focus: None,
        }
    }

    pub fn finie(&self) -> bool {
        self.recherche.progres.fini.load(Relaxed) && self.recherche.rx.is_empty()
    }

    /// Ordre, lignes et totaux.
    fn recalculer(&mut self) {
        let g = &self.groupes;
        self.ordre = (0..g.len() as u32).collect();
        self.ordre.sort_by_cached_key(|&i| std::cmp::Reverse(g[i as usize].gain()));
        let mut n = 0;
        self.lignes.clear();
        for &i in &self.ordre {
            self.lignes.push(n);
            n += 1 + g[i as usize].fichiers.len() as u32;
        }
        self.lignes.push(n);
        self.gain = g.iter().map(Groupe::gain).sum();
        self.frequents = None;
        self.compter();
        self.change = false;
        self.calcule = Instant::now();
    }

    fn compter(&mut self) {
        self.coches = self.groupes.iter().fold((0, 0), |(n, o), g| (n + g.coches(), o + g.taille * g.coches() as u64));
    }

    fn garder(&mut self, regle: Garder) {
        self.groupes.iter_mut().for_each(|g| g.garder(&regle));
        self.compter();
    }

    /// Fichiers partis : leurs groupes diminuent ou disparaissent.
    pub fn retirer(&mut self, partis: &HashSet<&PathBuf>) {
        for g in self.groupes.iter_mut().filter(|g| g.coches() > 0) {
            g.fichiers.retain(|f| !f.coche || !partis.contains(&f.chemin()));
        }
        self.groupes.retain(|g| g.fichiers.len() > 1 && g.gain() > 0);
        self.focus = self.focus.take().filter(|e| !partis.contains(&e.path));
        self.recalculer();
    }

    fn lots(&self) -> Vec<Lot> {
        self.ordre.iter().filter_map(|&i| self.groupes[i as usize].lot()).collect()
    }
}

impl App {
    pub fn doublons_visibles(&self) -> bool {
        self.doublons.as_ref().is_some_and(|d| d.visible)
    }

    pub fn doublons_cacher(&mut self) {
        if let Some(d) = self.doublons.as_mut() {
            d.visible = false;
        }
    }

    pub fn doublons_chercher(&mut self, dossier: PathBuf, tout: bool) {
        self.doublons = Some(Doublons::new(dossier, tout, &self.ctx));
    }

    pub fn draw_doublons(&mut self, ui: &mut Ui) {
        let Some(mut d) = self.doublons.take() else { return };
        let mut relancer = None;
        let mut fermer = false;
        while let Ok(g) = d.recherche.rx.try_recv() {
            d.groupes.push(g);
            d.change = true;
        }
        let finie = d.finie();
        if d.change && (finie || d.ordre.is_empty() || d.calcule.elapsed() > Duration::from_millis(500)) {
            d.recalculer();
        }
        if !finie {
            ui.ctx().request_repaint_after(Duration::from_millis(150));
        }
        egui::Frame::NONE.inner_margin(egui::Margin { left: 18, right: 14, top: 12, bottom: 4 }).show(ui, |ui| {
            self.doublons_entete(ui, &mut d, finie, &mut relancer, &mut fermer);
        });
        self.doublons_liste(ui, &mut d, finie);
        match relancer {
            Some(tout) => self.doublons_chercher(d.dossier.clone(), tout),
            None if fermer => {}
            None => self.doublons = Some(d),
        }
    }

    fn doublons_entete(&mut self, ui: &mut Ui, d: &mut Doublons, finie: bool, relancer: &mut Option<bool>, fermer: &mut bool) {
        let p = self.pal;
        let muet = |t: String| RichText::new(t).color(p.muted).size(12.5);
        let h = 30.0;
        ui.allocate_ui_with_layout(vec2(ui.available_width(), h), Layout::right_to_left(Align::Center), |ui| {
            *fermer = icons::button(ui, Icon::Close, 28.0, Look::tool(&p), tr!("Fermer les doublons")).clicked();
            if finie {
                if icons::button(ui, Icon::Refresh, 28.0, Look::tool(&p), tr!("Chercher à nouveau")).clicked() {
                    *relancer = Some(d.tout);
                }
            } else if ui.button(tr!("Arrêter")).clicked() {
                d.recherche.stop.store(true, Relaxed);
                d.annulee = true;
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let nom = d.dossier.file_name().map_or_else(|| d.dossier.display().to_string(), |n| n.to_string_lossy().into_owned());
                let titre = RichText::new(tr!("Doublons dans {dossier}", dossier = nom)).size(17.0).family(socle::theme::bold());
                ui.add(egui::Label::new(titre).truncate()).on_hover_text(d.dossier.display().to_string());
            });
        });
        // avancement ou bilan
        let pr = &d.recherche.progres;
        let (vus, total, faits) = (pr.fichiers.load(Relaxed), pr.total.load(Relaxed), pr.faits.load(Relaxed));
        let fichiers = tr!("{n} fichier vu|{n} fichiers vus", n = vus);
        if !finie {
            ui.horizontal(|ui| {
                if total > 0 {
                    let w = (ui.available_width() * 0.4).min(220.0);
                    ui.add(egui::ProgressBar::new(faits as f32 / total as f32).desired_width(w).desired_height(8.0));
                    ui.add(egui::Label::new(muet(tr!("comparaison : {fait} sur {total}", fait = fsx::human_size(faits), total = fsx::human_size(total)))).truncate());
                } else {
                    ui.spinner();
                    ui.add(egui::Label::new(muet(tr!("lecture des dossiers… {fichiers}", fichiers = fichiers))).truncate());
                }
            });
        }
        let n = d.groupes.len();
        let mut bilan = if n == 0 { String::new() } else { tr!("{n} groupe · {taille} récupérables|{n} groupes · {taille} récupérables", n = n, taille = fsx::human_size(d.gain)) };
        if finie {
            let mut ajouter = |t: String| {
                if !bilan.is_empty() {
                    bilan += " · ";
                }
                bilan += &t;
            };
            ajouter(fichiers);
            if d.annulee {
                ajouter(tr!("recherche arrêtée").into());
            }
            if pr.limite.load(Relaxed) {
                ajouter(tr!("trop de fichiers, les derniers n’ont pas été vus").into());
            }
            for (v, t) in [
                (pr.en_ligne.load(Relaxed), tr!("{n} en ligne seulement, ignoré|{n} en ligne seulement, ignorés", n = pr.en_ligne.load(Relaxed))),
                (pr.illisibles.load(Relaxed), tr!("{n} illisible|{n} illisibles", n = pr.illisibles.load(Relaxed))),
            ] {
                if v > 0 {
                    ajouter(t);
                }
            }
        }
        if !bilan.is_empty() {
            ui.add(egui::Label::new(muet(bilan.clone())).truncate()).on_hover_text(bilan);
        }
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(n > 0, |ui| {
                ui.menu_button(tr!("Choisir quoi garder"), |ui| {
                    if ui.button(tr!("Garder le plus ancien")).clicked() {
                        d.garder(Garder::Ancien);
                        ui.close();
                    }
                    if ui.button(tr!("Garder le plus récent")).clicked() {
                        d.garder(Garder::Recent);
                        ui.close();
                    }
                    ui.menu_button(tr!("Garder ceux d’un dossier"), |ui| {
                        let v = d.frequents.get_or_insert_with(|| doublons::dossiers_frequents(&d.groupes, 12)).clone();
                        for dossier in v {
                            if ui.button(court(&dossier, &d.dossier)).on_hover_text(dossier.display().to_string()).clicked() {
                                d.garder(Garder::Dossier(&dossier));
                                ui.close();
                            }
                        }
                    });
                    ui.separator();
                    if ui.button(tr!("Tout garder")).clicked() {
                        d.groupes.iter_mut().flat_map(|g| &mut g.fichiers).for_each(|f| f.coche = false);
                        d.compter();
                        ui.close();
                    }
                });
            });
            let (n, octets) = d.coches;
            let texte = if n == 0 { tr!("Mettre à la Corbeille").to_string() } else { tr!("Mettre à la Corbeille ({n} · {taille})", n = n, taille = fsx::human_size(octets)) };
            let b = egui::Button::new(RichText::new(texte).color(if n > 0 { self.sur_rouge() } else { p.muted })).fill(if n > 0 { p.del } else { p.soft });
            if ui.add_enabled(n > 0, b).clicked() {
                self.confirm = Some(Confirm::Doublons { lots: d.lots(), n, octets });
            }
            let mut tout = d.tout;
            if ui
                .checkbox(&mut tout, tr!("Programmes et code"))
                .on_hover_text(tr!("Cherche aussi dans Program Files, AppData, .git, node_modules, target… Supprimer une copie là-dedans peut casser une appli. Les dossiers de Windows restent exclus."))
                .changed()
            {
                *relancer = Some(tout);
            }
        });
    }

    fn doublons_liste(&mut self, ui: &mut Ui, d: &mut Doublons, finie: bool) {
        let p = self.pal;
        if d.groupes.is_empty() {
            let c = ui.available_rect_before_wrap().center();
            let t = if finie { tr!("Aucun fichier en double") } else { tr!("Recherche en cours…") };
            ui.painter().text(c, Align2::CENTER_CENTER, t, FontId::proportional(15.0), p.muted);
            return;
        }
        let k = self.hab.apparence.taille_texte.max(1.0);
        let h = (30.0 * k).round();
        let n = d.lignes.last().copied().unwrap_or_default() as usize;
        let mut acts = Vec::new();
        let mut garder_dossier: Option<PathBuf> = None;
        let mut refus = false;
        egui::ScrollArea::vertical().id_salt("doublons").auto_shrink([false, false]).min_scrolled_height(0.0).show_rows(ui, h, n, |ui, lignes| {
            for l in lignes {
                let rang = d.lignes.partition_point(|&x| x as usize <= l) - 1;
                let g = &mut d.groupes[d.ordre[rang] as usize];
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
                let r = rect.shrink2(vec2(8.0, 0.0));
                let Some(i) = (l - d.lignes[rang] as usize).checked_sub(1) else {
                    // titre du groupe
                    ui.painter().rect_filled(r.shrink2(vec2(0.0, 2.0)), CornerRadius::same(self.coin(7.0) as u8), p.soft);
                    let gain = tr!("{taille} récupérables", taille = fsx::human_size(g.gain()));
                    let lg = ui.painter().layout_no_wrap(gain.clone(), FontId::proportional(12.0), p.muted).size().x;
                    let t = tr!("{n} copies de {taille}", n = g.fichiers.len(), taille = fsx::human_size(g.taille));
                    paint_text_left(ui, r, r.left() + 12.0, &t, FontId::new(13.0, socle::theme::bold()), p.text, r.width() - lg - 40.0);
                    paint_text_right(ui, r, r.right() - 12.0, &gain, FontId::proportional(12.0), p.muted);
                    continue;
                };
                let (chemin, sig) = (g.fichiers[i].chemin(), g.fichiers[i].sig);
                let f = &g.fichiers[i];
                let montre = d.focus.as_ref().is_some_and(|e| e.path == chemin);
                if montre || resp.hovered() {
                    ui.painter().rect_filled(r, CornerRadius::same(self.coin(6.0) as u8), if montre { p.sel_bg } else { p.hover_bg });
                }
                // case : cochée = part à la Corbeille
                let case = Rect::from_center_size(pos2(r.left() + 20.0, r.center().y), vec2(20.0, 20.0));
                let mut coche = f.coche;
                let liens = f.liens;
                // (ui enfant : la case ne doit pas déplacer la ligne suivante)
                let c = ui.new_child(egui::UiBuilder::new().max_rect(case).id_salt(l)).add_enabled(!liens, egui::Checkbox::without_text(&mut coche));
                let c = if liens {
                    c.on_disabled_hover_text(tr!("Ce fichier a plusieurs noms (liens physiques) : en supprimer un ne libère pas de place."))
                } else {
                    c.on_hover_text(tr!("Coché : ira à la Corbeille"))
                };
                // nom, dossier, date, « ouvrir l'emplacement »
                let bouton = Rect::from_center_size(pos2(r.right() - 18.0, r.center().y), vec2(26.0, 26.0));
                let b = ui.interact(bouton, ui.id().with(("doublon", l)), Sense::click());
                if b.hovered() {
                    ui.painter().rect_filled(bouton, CornerRadius::same(6), p.soft);
                }
                paint_icon(ui, bouton.center(), 15.0, Icon::Folder, if b.hovered() { p.text } else { p.muted });
                let b = b.on_hover_text(tr!("Ouvrir l’emplacement"));
                let mut fin = bouton.left() - 8.0;
                if r.width() > 560.0 * k {
                    paint_text_right(ui, r, fin, &fsx::human_time(fsx::date_filetime(sig.modifie)), FontId::proportional(12.0), p.muted);
                    fin -= 130.0 * k;
                }
                let x = r.left() + 38.0;
                let libre = fin - x;
                let part = if liens { "🔗 " } else { "" };
                let nom = format!("{part}{}", f.nom());
                let lg = ui.painter().layout_no_wrap(nom.clone(), FontId::proportional(13.0), p.text).size().x;
                let w = lg.min(libre * 0.55);
                paint_text_left(ui, r, x, &nom, FontId::proportional(13.0), if coche { p.muted } else { p.text }, w + 1.0);
                if coche {
                    ui.painter().hline(x..=x + w, r.center().y + 1.0, egui::Stroke::new(1.0, p.muted));
                }
                paint_text_left(ui, r, x + w + 12.0, &court(f.dossier(), &d.dossier), FontId::proportional(12.0), p.muted, (libre - w - 12.0).max(0.0));
                let resp = resp.on_hover_text(chemin.display().to_string());
                if c.changed() {
                    let avant = g.fichiers[i].coche;
                    if g.cocher(i, coche) {
                        let (n, o) = d.coches;
                        d.coches = if coche && !avant { (n + 1, o + g.taille) } else { (n - 1, o - g.taille) };
                    } else {
                        refus = true;
                    }
                }
                if resp.clicked() || resp.secondary_clicked() {
                    d.focus = Entry::stat(&chemin);
                }
                if resp.double_clicked() {
                    acts.push(Action::Open(chemin.clone()));
                }
                if b.clicked() {
                    acts.push(Action::ShowInFolder(chemin.clone()));
                }
                resp.context_menu(|ui| {
                    if ui.button(tr!("Ouvrir")).clicked() {
                        acts.push(Action::Open(chemin.clone()));
                        ui.close();
                    }
                    if ui.button(tr!("Ouvrir l’emplacement")).clicked() {
                        acts.push(Action::ShowInFolder(chemin.clone()));
                        ui.close();
                    }
                    if ui.button(tr!("Copier le chemin")).clicked() {
                        ui.ctx().copy_text(chemin.display().to_string());
                        ui.close();
                    }
                    ui.menu_button(tr!("Garder ceux d’un dossier"), |ui| {
                        for a in chemin.ancestors().skip(1).take_while(|a| a.starts_with(&d.dossier) && *a != d.dossier) {
                            if ui.button(court(a, &d.dossier)).on_hover_text(a.display().to_string()).clicked() {
                                garder_dossier = Some(a.to_path_buf());
                                ui.close();
                            }
                        }
                    });
                });
            }
        });
        if let Some(a) = garder_dossier {
            d.garder(Garder::Dossier(&a));
        }
        if refus {
            self.toast(tr!("Il faut garder au moins une copie"), true);
        }
        self.actions.extend(acts);
    }
}

/// Chemin vu depuis le dossier de la recherche.
fn court(p: &Path, base: &Path) -> String {
    match p.strip_prefix(base) {
        Ok(r) if !r.as_os_str().is_empty() => r.display().to_string(),
        _ => p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned()),
    }
}
