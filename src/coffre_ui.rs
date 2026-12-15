//! Interface du coffre : création, ouverture (Windows Hello ou mot de passe), notes avec copie
//! d'une ligne, fichiers, réglages. Le contenu en clair vit dans `coffre::OUVERT` (mémoire seule).
use crate::app::{Action, App};
use crate::coffre::{self, Coffre, Note};
use egui::{Align2, Color32, CornerRadius, FontId, Key, Modifiers, RichText, Sense, Ui, pos2, vec2};
use socle::icons::Icon;
use socle::tr;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// Éditeur des raccourcis (état de la saisie en cours, partagé par Apparence et le coffre).
pub fn id_raccourcis() -> egui::Id {
    egui::Id::unique("explorateur-raccourcis")
}
/// Délai d'effacement d'un secret copié.
const EFFACER_APRES: u64 = 30;

enum Resultat {
    Ouvert(Coffre),
    Refus(String),
    HelloDispo(bool),
    HelloActive(Result<bool, String>),
    MdpChange(Result<(), String>),
    /// Fichiers lus sur un fil (ou l'erreur de lecture de chacun).
    Fichiers(Vec<Result<coffre::Fichier, String>>),
}

pub struct CoffreUi {
    pub visible: bool,
    pub chemin: PathBuf,
    mdp: Zeroizing<String>,
    mdp2: Zeroizing<String>,
    erreur: Option<String>,
    travail: Option<Receiver<Resultat>>,
    hello_dispo: Option<bool>,
    /// Windows Hello déjà proposé pour cette ouverture de fenêtre.
    hello_propose: bool,
    note: usize,
    fichier: Option<usize>,
    edition: bool,
    filtre: String,
    reglages: bool,
    sauver_a: Option<Instant>,
}

impl Default for CoffreUi {
    fn default() -> Self {
        CoffreUi {
            visible: false,
            chemin: coffre::chemin_defaut(),
            mdp: Default::default(),
            mdp2: Default::default(),
            erreur: None,
            travail: None,
            hello_dispo: None,
            hello_propose: false,
            note: 0,
            fichier: None,
            edition: false,
            filtre: String::new(),
            reglages: false,
            sauver_a: None,
        }
    }
}

impl CoffreUi {
    fn effacer_saisies(&mut self) {
        self.mdp = Default::default();
        self.mdp2 = Default::default();
        self.erreur = None;
    }
}

/// Champ de mot de passe ; `id` fixe (`coffre.mdp`, `coffre.mdp2`) : le focus survit au texte d'aide.
fn mdp_field(ui: &mut Ui, s: &mut Zeroizing<String>, id: &str, hint: &str) -> egui::Response {
    ui.add(egui::TextEdit::singleline(&mut **s).id(egui::Id::new(id)).password(true).hint_text(hint).desired_width(260.0))
}

/// Entrée dans le champ : il a encore le focus (le déverrouillage le redemande à chaque image,
/// donc il ne le « perd » jamais) ou vient de le rendre.
fn entree(ui: &Ui, r: &egui::Response) -> bool {
    (r.has_focus() || r.lost_focus()) && ui.input(|i| i.key_pressed(Key::Enter))
}

#[cfg(test)]
impl CoffreUi {
    /// Plus de travail en cours (disponibilité de Windows Hello connue, rien n'est chiffré).
    pub fn au_repos(&self) -> bool {
        self.travail.is_none() && self.hello_dispo.is_some()
    }
}

impl App {
    /// Ouvre la fenêtre du coffre (`chemin` : un autre fichier `.coffre`, sinon celui par défaut).
    /// Un raccourci est en cours de saisie (les raccourcis de l'appli attendent).
    pub fn saisie_raccourci(&self) -> bool {
        self.ctx.data(|d| d.get_temp::<usize>(id_raccourcis())).is_some()
    }

    /// Raccourcis réglables de l'appli (éditeur commun du socle) : le coffre.
    pub fn editeur_raccourcis(&mut self, ui: &mut egui::Ui) {
        use socle::ui::raccourcis::{Entree, Raccourci, editeur};
        let mut liste = vec![Entree { raccourci: Raccourci::lire(&self.s.coffre_raccourci), ..Entree::new("coffre", tr!("Coffre"), Raccourci::lire("Ctrl+Maj+L")) }];
        if editeur(ui, &self.pal, id_raccourcis(), "Files", &mut liste).is_some() {
            self.s.coffre_raccourci = liste[0].raccourci.map(|r| r.texte()).unwrap_or_default();
        }
    }

    pub fn coffre_montrer(&mut self, chemin: Option<PathBuf>) {
        if let Some(p) = chemin {
            if p != self.coffre.chemin {
                coffre::fermer();
                self.coffre.chemin = p;
            }
        }
        let c = &mut self.coffre;
        c.visible = true;
        c.hello_propose = false;
        c.effacer_saisies();
        coffre::toucher();
        if c.hello_dispo.is_none() && c.travail.is_none() {
            let (tx, rx) = channel();
            c.travail = Some(rx);
            std::thread::spawn(move || {
                let _ = tx.send(Resultat::HelloDispo(coffre::hello::disponible()));
            });
        }
    }

    /// Ferme le coffre (efface la clé et le contenu de la mémoire) et la fenêtre.
    pub fn coffre_fermer(&mut self) {
        coffre::fermer();
        let c = &mut self.coffre;
        c.visible = false;
        c.reglages = false;
        c.edition = false;
        c.sauver_a = None;
        c.effacer_saisies();
    }

    fn coffre_modifie(&mut self) {
        if let Some(o) = coffre::ouvert().as_mut() {
            o.modifie = true;
        }
        self.coffre.sauver_a = Some(Instant::now() + Duration::from_millis(800));
    }

    /// À chaque image : raccourci, fermeture automatique, écriture différée, résultats des threads.
    pub fn coffre_tick(&mut self) {
        let ctx = self.ctx.clone();
        if coffre::FERMER.swap(false, std::sync::atomic::Ordering::SeqCst) {
            self.coffre_fermer();
            if coffre::FERME_INACTIF.swap(false, std::sync::atomic::Ordering::SeqCst) {
                self.toast(tr!("Coffre refermé après {n} min sans activité|Coffre refermé après {n} min sans activité", n = self.s.coffre_minutes), false);
            }
        }
        // texte enregistré (« Ctrl+Maj+L ») relu par le socle : n'importe quelle combinaison, AZERTY compris
        if !self.saisie_raccourci()
            && let Some(r) = socle::ui::raccourcis::Raccourci::lire(&self.s.coffre_raccourci)
            && r.appuye(&ctx)
        {
            if self.coffre.visible { self.coffre.visible = false } else { self.coffre_montrer(None) }
        }
        // (la fermeture elle-même est faite par le fil de `coffre`, même fenêtre réduite)
        coffre::LIMITE_S.store(60 * self.s.coffre_minutes.clamp(1, 240) as u64, std::sync::atomic::Ordering::Relaxed);
        if self.coffre.visible && ctx.input(|i| !i.events.is_empty()) {
            coffre::toucher();
        }
        if coffre::est_ouvert() {
            // (pour afficher la fermeture : une image toutes les 2 s au plus, seulement coffre ouvert)
            ctx.request_repaint_after(Duration::from_secs(2));
        } else if self.coffre.sauver_a.is_some() {
            self.coffre.sauver_a = None; // fermé ailleurs (veille, verrouillage) : déjà écrit
        }
        if self.coffre.sauver_a.is_some_and(|t| Instant::now() >= t) {
            self.coffre.sauver_a = None;
            coffre::enregistrer_plus_tard();
        }
        if let Some(e) = coffre::ERREUR.lock().unwrap_or_else(|e| e.into_inner()).take() {
            self.toast(tr!("Coffre non enregistré : {e}", e = e), true);
        }
        let Some(rx) = &self.coffre.travail else { return };
        let Ok(r) = rx.try_recv() else {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        };
        self.coffre.travail = None;
        match r {
            Resultat::Ouvert(c) => {
                // Ancienne protection (DPAPI seule) ou Hello inutilisable ici : on la retire, puis
                // Hello est réactivé avec une vraie clé Windows Hello s'il est disponible.
                let retirer = c.hello_a_retirer(self.coffre.hello_dispo == Some(true));
                let reactiver = retirer && coffre::hello_ancien_de(&c) && self.coffre.hello_dispo == Some(true);
                coffre::installer(c);
                if retirer {
                    match coffre::desactiver_hello_ouvert() {
                        Ok(()) if reactiver => self.coffre_activer_hello(),
                        Ok(()) => self.toast(tr!("Windows Hello n’est pas disponible sur ce PC : il est désactivé pour ce coffre, le mot de passe l’ouvre."), false),
                        Err(e) => self.coffre.erreur = Some(e),
                    }
                }
                self.coffre.effacer_saisies();
                self.coffre.note = 0;
                self.coffre.fichier = None;
            }
            Resultat::Refus(e) => self.coffre.erreur = Some(e),
            Resultat::HelloDispo(d) => self.coffre.hello_dispo = Some(d),
            Resultat::HelloActive(Ok(true)) => self.toast(tr!("Windows Hello activé pour ce coffre"), false),
            Resultat::HelloActive(Ok(false)) => self.coffre.erreur = Some(tr!("Windows Hello : vérification annulée").into()),
            Resultat::HelloActive(Err(e)) | Resultat::MdpChange(Err(e)) => self.coffre.erreur = Some(e),
            Resultat::Fichiers(lus) => {
                let mut ajoute = false;
                if let Some(o) = coffre::ouvert().as_mut() {
                    for f in lus {
                        match f {
                            Ok(f) if o.coffre.contenu.taille() + f.donnees.len() <= coffre::MAX_CONTENU => {
                                o.coffre.contenu.fichiers.push(f);
                                ajoute = true;
                            }
                            Ok(_) => self.coffre.erreur = Some(tr!("Coffre trop gros (256 Mo au plus)").into()),
                            Err(e) => self.coffre.erreur = Some(e),
                        }
                    }
                }
                if ajoute {
                    self.coffre_modifie();
                }
            }
            Resultat::MdpChange(Ok(())) => self.toast(tr!("Mot de passe changé. Réactive Windows Hello si tu l’utilisais."), false),
        }
    }

    /// Crée la clé Windows Hello du coffre et l'enveloppe (gestes demandés par Windows, sur un fil).
    fn coffre_activer_hello(&mut self) {
        self.coffre_lancer(|| Resultat::HelloActive(coffre::activer_hello_ouvert()));
    }

    fn coffre_lancer(&mut self, f: impl FnOnce() -> Resultat + Send + 'static) {
        let (tx, rx) = channel();
        self.coffre.travail = Some(rx);
        self.coffre.erreur = None;
        let occupe = crate::occupe::Occupe::nouveau();
        std::thread::spawn(move || {
            let _occupe = occupe;
            let _ = tx.send(f());
        });
    }

    /// Entrée « Coffre » de la barre latérale.
    pub fn coffre_entree(&mut self, ui: &mut Ui, acts: &mut Vec<Action>) {
        let p = self.pal;
        let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
        let bg = if self.coffre.visible { p.soft } else if r.hovered() { p.hover_bg } else { Color32::TRANSPARENT };
        ui.painter().rect_filled(rect, CornerRadius::same(9), bg);
        let ouvert = coffre::est_ouvert();
        crate::ui::paint_icon(ui, pos2(rect.left() + 22.0, rect.center().y), 17.0, Icon::Shield, if ouvert { p.live } else { p.accent });
        socle::ui::paint_text_left(ui, rect, rect.left() + 40.0, tr!("Coffre"), FontId::proportional(13.5), p.text, rect.width() - 46.0);
        let tip = if self.s.coffre_raccourci.is_empty() {
            tr!("Notes et fichiers privés, chiffrés").to_string()
        } else {
            tr!("Notes et fichiers privés, chiffrés ({raccourci})", raccourci = socle::i18n::keys(&self.s.coffre_raccourci))
        };
        if r.on_hover_text(tip).clicked() {
            acts.push(Action::Coffre(None));
        }
    }

    pub fn draw_coffre(&mut self, ui: &mut Ui) {
        if !self.coffre.visible {
            return;
        }
        let ctx = ui.ctx().clone();
        let mut ouvert_fenetre = true;
        let mut couche = None;
        let titre = if coffre::est_ouvert() { tr!("Coffre — ouvert") } else { tr!("Coffre") };
        let r = egui::Window::new(titre)
            .id(egui::Id::new("coffre"))
            .open(&mut ouvert_fenetre)
            .collapsible(false)
            .default_size(vec2(760.0, 480.0))
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(&ctx, |ui| {
                if coffre::est_ouvert() {
                    if self.coffre.reglages { self.coffre_reglages(ui) } else { self.coffre_contenu(ui) }
                } else if self.coffre.chemin.exists() {
                    self.coffre_deverrouiller(ui);
                } else {
                    self.coffre_creation(ui);
                }
                if let Some(e) = &self.coffre.erreur {
                    ui.colored_label(self.pal.del, e);
                }
            });
        if let Some(r) = r {
            couche = Some(r.response.layer_id);
        }
        // Échap ferme la fenêtre seulement si elle est au premier plan (pas sous la palette…)
        let devant = couche.is_some() && ctx.top_layer_id() == couche;
        if !ouvert_fenetre || (devant && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))) {
            self.coffre.visible = false;
            self.coffre.effacer_saisies();
        }
    }

    fn coffre_creation(&mut self, ui: &mut Ui) {
        ui.label(RichText::new(tr!("Créer ton coffre")).strong());
        ui.label(tr!("Un fichier chiffré pour tes notes privées (mots de passe, infos perso) et quelques fichiers."));
        ui.label(RichText::new(self.coffre.chemin.display().to_string()).color(self.pal.muted).size(12.0));
        ui.add_space(6.0);
        mdp_field(ui, &mut self.coffre.mdp, "coffre.mdp", tr!("Mot de passe (12 caractères au moins)"));
        let r = mdp_field(ui, &mut self.coffre.mdp2, "coffre.mdp2", tr!("Le même, une 2ᵉ fois"));
        ui.label(RichText::new(tr!("Sans ce mot de passe, personne ne peut ouvrir le coffre, pas même toi : note-le dans un endroit sûr. Windows Hello pourra ensuite l’ouvrir plus vite.")).color(self.pal.muted).size(12.0));
        let busy = self.coffre.travail.is_some();
        let ok = ui.add_enabled(!busy, egui::Button::new(tr!("Créer le coffre"))).clicked() || entree(ui, &r);
        if busy {
            ui.spinner();
        }
        if ok && !busy {
            if self.coffre.mdp.chars().count() < 12 {
                self.coffre.erreur = Some(tr!("Mot de passe trop court : 12 caractères au moins").into());
            } else if *self.coffre.mdp != *self.coffre.mdp2 {
                self.coffre.erreur = Some(tr!("Les deux mots de passe sont différents").into());
            } else {
                let (chemin, mdp) = (self.coffre.chemin.clone(), self.coffre.mdp.clone());
                self.coffre_lancer(move || match Coffre::creer(&chemin, &mdp) {
                    Ok(c) => Resultat::Ouvert(c),
                    Err(e) => Resultat::Refus(e),
                });
            }
        }
    }

    fn coffre_deverrouiller(&mut self, ui: &mut Ui) {
        let env = coffre::lire_entete(&self.coffre.chemin).map(|e| e.hello).unwrap_or_default();
        let hello = coffre::id_hello(&env).is_some();
        let busy = self.coffre.travail.is_some();
        ui.label(RichText::new(tr!("Coffre verrouillé")).strong());
        ui.label(RichText::new(self.coffre.chemin.display().to_string()).color(self.pal.muted).size(12.0));
        ui.add_space(6.0);
        // Hello prévu mais inutilisable ici, ou ancienne protection : le dire clairement.
        if coffre::hello_ancien(&env) {
            ui.label(RichText::new(tr!("Windows Hello a changé : ouvre une fois avec le mot de passe, il sera réactivé.")).color(self.pal.muted));
        } else if hello && self.coffre.hello_dispo == Some(false) {
            ui.label(RichText::new(tr!("Windows Hello n’est pas disponible sur ce PC : utilise le mot de passe.")).color(self.pal.muted));
        }
        let lancer_hello = hello && self.coffre.hello_dispo == Some(true) && !busy;
        // Windows Hello est proposé tout de suite, une fois ; ensuite par le bouton.
        let auto = lancer_hello && !self.coffre.hello_propose;
        if (lancer_hello && ui.button(tr!("Ouvrir avec Windows Hello")).clicked()) || auto {
            self.coffre.hello_propose = true;
            let chemin = self.coffre.chemin.clone();
            self.coffre_lancer(move || match coffre::ouvrir_hello(&chemin) {
                Ok(Some(c)) => Resultat::Ouvert(c),
                Ok(None) => Resultat::Refus(tr!("Windows Hello : vérification annulée").into()),
                Err(e) => Resultat::Refus(e),
            });
        }
        let r = mdp_field(ui, &mut self.coffre.mdp, "coffre.mdp", tr!("Mot de passe"));
        if !busy && !auto && !hello {
            r.request_focus();
        }
        let ok = ui.add_enabled(!busy, egui::Button::new(tr!("Ouvrir"))).clicked() || entree(ui, &r);
        if busy {
            ui.spinner();
        }
        if ok && !busy && !self.coffre.mdp.is_empty() {
            let (chemin, mdp) = (self.coffre.chemin.clone(), self.coffre.mdp.clone());
            self.coffre.mdp = Default::default();
            self.coffre_lancer(move || match Coffre::ouvrir_mdp(&chemin, &mdp) {
                Ok(Some(c)) => Resultat::Ouvert(c),
                Ok(None) => Resultat::Refus(tr!("Mot de passe incorrect").into()),
                Err(e) => Resultat::Refus(e),
            });
        }
    }

    fn coffre_contenu(&mut self, ui: &mut Ui) {
        let p = self.pal;
        let mut fermer = false;
        let mut modifie = false;
        let mut ajouter = false;
        let mut exporter_fichier: Option<usize> = None;
        let selection = self.tab().selection();
        let dossier = self.tab().path.clone();
        {
            let mut g = coffre::ouvert();
            let Some(o) = g.as_mut() else { return };
            let c = &mut o.coffre.contenu;
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.coffre.filtre).hint_text(tr!("Chercher dans les notes")).desired_width(220.0));
                if ui.button(tr!("+ Note")).clicked() {
                    c.notes.push(Note { titre: tr!("Nouvelle note").into(), texte: String::new() });
                    self.coffre.note = c.notes.len() - 1;
                    self.coffre.fichier = None;
                    self.coffre.edition = true;
                    modifie = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr!("Fermer le coffre")).on_hover_text(tr!("Efface la clé et le contenu de la mémoire")).clicked() {
                        fermer = true;
                    }
                    if ui.button(tr!("Réglages du coffre…")).clicked() {
                        self.coffre.reglages = true;
                    }
                });
            });
            ui.separator();
            ui.columns(2, |cols| {
                let (gauche, droite) = cols.split_at_mut(1);
                let (gauche, droite) = (&mut gauche[0], &mut droite[0]);
                // Liste des notes et des fichiers
                egui::ScrollArea::vertical().id_salt("coffre-liste").max_height(380.0).show(gauche, |ui| {
                    let f = self.coffre.filtre.to_lowercase();
                    for (i, n) in c.notes.iter().enumerate() {
                        if !f.is_empty() && !n.titre.to_lowercase().contains(&f) && !n.texte.to_lowercase().contains(&f) {
                            continue;
                        }
                        let on = self.coffre.fichier.is_none() && self.coffre.note == i;
                        if ui.selectable_label(on, if n.titre.is_empty() { tr!("(sans titre)") } else { n.titre.as_str() }).clicked() {
                            self.coffre.note = i;
                            self.coffre.fichier = None;
                            self.coffre.edition = false;
                        }
                    }
                    if c.notes.is_empty() {
                        ui.label(RichText::new(tr!("Aucune note. « + Note » pour commencer.")).color(p.muted));
                    }
                    ui.add_space(8.0);
                    ui.label(RichText::new(tr!("FICHIERS")).size(11.0).color(p.muted));
                    for (i, fi) in c.fichiers.iter().enumerate() {
                        let txt = format!("{} · {}", fi.nom, crate::fsx::human_size(fi.donnees.len() as u64));
                        if ui.selectable_label(self.coffre.fichier == Some(i), txt).clicked() {
                            self.coffre.fichier = Some(i);
                        }
                    }
                    let n = selection.iter().filter(|p| p.is_file()).count();
                    if ui
                        .add_enabled(n > 0 && self.coffre.travail.is_none(), egui::Button::new(tr!("Ajouter la sélection ({n} fichier)|Ajouter la sélection ({n} fichiers)", n = n)))
                        .on_hover_text(tr!("Copie les fichiers sélectionnés dans le coffre. L’original reste où il est : supprime-le ensuite si besoin."))
                        .clicked()
                    {
                        ajouter = true;
                    }
                });
                // Détail
                let ui = droite;
                if let Some(i) = self.coffre.fichier.filter(|&i| i < c.fichiers.len()) {
                    ui.label(RichText::new(&c.fichiers[i].nom).strong());
                    ui.label(crate::fsx::human_size(c.fichiers[i].donnees.len() as u64));
                    ui.label(RichText::new(tr!("Pas d’aperçu : le fichier n’est jamais écrit en clair sur le disque.")).color(p.muted).size(12.0));
                    if ui.button(tr!("Enregistrer une copie dans le dossier ouvert")).on_hover_text(dossier.display().to_string()).clicked() {
                        exporter_fichier = Some(i);
                    }
                    if ui.button(tr!("Retirer du coffre")).clicked() {
                        c.fichiers.remove(i);
                        self.coffre.fichier = None;
                        modifie = true;
                    }
                } else if let Some(n) = c.notes.get_mut(self.coffre.note) {
                    ui.horizontal(|ui| {
                        if self.coffre.edition {
                            modifie |= ui.add(egui::TextEdit::singleline(&mut n.titre).desired_width(240.0)).changed();
                        } else {
                            ui.label(RichText::new(if n.titre.is_empty() { tr!("(sans titre)") } else { n.titre.as_str() }).strong());
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let lib = if self.coffre.edition { tr!("Terminé") } else { tr!("Modifier") };
                            if ui.button(lib).clicked() {
                                self.coffre.edition = !self.coffre.edition;
                            }
                        });
                    });
                    egui::ScrollArea::vertical().id_salt("coffre-note").max_height(340.0).show(ui, |ui| {
                        if self.coffre.edition {
                            modifie |= ui.add(egui::TextEdit::multiline(&mut n.texte).desired_width(f32::INFINITY).desired_rows(14)).changed();
                        } else {
                            for ligne in n.texte.lines() {
                                ui.horizontal(|ui| {
                                    let petit = |t: &str| egui::Button::new(RichText::new(t).size(11.5)).small();
                                    let effacee = tr!("Effacée du presse-papiers après 30 s, hors historique");
                                    if !ligne.trim().is_empty() && ui.add(petit(tr!("Copier"))).on_hover_text(effacee).clicked() {
                                        let _ = coffre::copier_secret(ligne.trim(), EFFACER_APRES);
                                    }
                                    if let Some(v) = valeur(ligne) {
                                        if ui.add(petit(tr!("Copier la valeur"))).on_hover_text(effacee).clicked() {
                                            let _ = coffre::copier_secret(v, EFFACER_APRES);
                                        }
                                    }
                                    ui.label(ligne);
                                });
                            }
                            if n.texte.is_empty() {
                                ui.label(RichText::new(tr!("Note vide : « Modifier » pour écrire.")).color(p.muted));
                            }
                        }
                    });
                    if self.coffre.edition && ui.button(RichText::new(tr!("Supprimer cette note")).color(p.del)).clicked() {
                        c.notes.remove(self.coffre.note);
                        self.coffre.note = self.coffre.note.saturating_sub(1);
                        self.coffre.edition = false;
                        modifie = true;
                    }
                }
            });
            if let Some(i) = exporter_fichier {
                let fi = &c.fichiers[i];
                let dest = crate::coffre_ui::libre(&dossier.join(coffre::nom_sur(&fi.nom)));
                // (jamais hors du dossier ouvert, quel que soit le nom enregistré dans le coffre)
                let r = if dest.parent() == Some(dossier.as_path()) { std::fs::write(&dest, &fi.donnees) } else { Err(std::io::ErrorKind::InvalidInput.into()) };
                match r {
                    Ok(()) => self.coffre.erreur = None,
                    Err(e) => self.coffre.erreur = Some(tr!("{chemin} : {e}", chemin = dest.display(), e = e)),
                }
            }
        }
        if modifie {
            self.coffre_modifie();
        }
        if ajouter {
            // lecture sur un fil : un gros fichier ne bloque jamais la fenêtre
            let fichiers: Vec<PathBuf> = selection.into_iter().filter(|p| p.is_file()).collect();
            self.coffre_lancer(move || {
                Resultat::Fichiers(
                    fichiers
                        .iter()
                        .map(|f| match std::fs::metadata(f) {
                            Ok(m) if m.len() as usize > coffre::MAX_CONTENU => Err(tr!("Coffre trop gros (256 Mo au plus)").to_string()),
                            _ => std::fs::read(f)
                                .map(|d| coffre::Fichier { nom: coffre::nom_sur(&f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), donnees: d })
                                .map_err(|e| tr!("{chemin} : {e}", chemin = f.display(), e = e)),
                        })
                        .collect(),
                )
            });
        }
        if fermer {
            self.coffre_fermer();
            self.toast(tr!("Coffre fermé"), false);
        }
    }

    fn coffre_reglages(&mut self, ui: &mut Ui) {
        let p = self.pal;
        if ui.button(tr!("← Retour aux notes")).clicked() {
            self.coffre.reglages = false;
            self.coffre.effacer_saisies();
        }
        ui.add_space(6.0);
        ui.label(RichText::new(self.coffre.chemin.display().to_string()).color(p.muted).size(12.0));
        ui.horizontal(|ui| {
            ui.label(tr!("Refermer après"));
            ui.add(egui::Slider::new(&mut self.s.coffre_minutes, 1..=60).suffix(format!(" {}", tr!("min"))));
            ui.label(tr!("sans activité (et toujours au verrouillage du PC ou à la mise en veille)"));
        });
        self.editeur_raccourcis(ui);
        ui.separator();
        let busy = self.coffre.travail.is_some();
        let actif = coffre::ouvert().as_ref().is_some_and(|o| o.coffre.hello_actif());
        if actif {
            ui.label(tr!("Windows Hello : activé sur ce PC"));
            if ui.button(tr!("Désactiver Windows Hello")).clicked() {
                if let Err(e) = coffre::desactiver_hello_ouvert() {
                    self.coffre.erreur = Some(e);
                }
            }
        } else if self.coffre.hello_dispo == Some(true) {
            if ui.add_enabled(!busy, egui::Button::new(tr!("Activer Windows Hello"))).on_hover_text(tr!("Empreinte, visage ou code PIN à la place du mot de passe, sur ce PC")).clicked() {
                self.coffre_activer_hello();
            }
        } else {
            ui.label(RichText::new(tr!("Windows Hello n’est pas configuré sur ce PC (Paramètres > Comptes > Options de connexion) : seul le mot de passe ouvre le coffre.")).color(p.muted));
        }
        ui.separator();
        ui.label(RichText::new(tr!("Changer le mot de passe")).strong());
        mdp_field(ui, &mut self.coffre.mdp, "coffre.mdp", tr!("Nouveau mot de passe (12 caractères au moins)"));
        mdp_field(ui, &mut self.coffre.mdp2, "coffre.mdp2", tr!("Le même, une 2ᵉ fois"));
        if ui.add_enabled(!busy, egui::Button::new(tr!("Changer le mot de passe"))).clicked() {
            if self.coffre.mdp.chars().count() < 12 {
                self.coffre.erreur = Some(tr!("Mot de passe trop court : 12 caractères au moins").into());
            } else if *self.coffre.mdp != *self.coffre.mdp2 {
                self.coffre.erreur = Some(tr!("Les deux mots de passe sont différents").into());
            } else {
                let mdp = self.coffre.mdp.clone();
                self.coffre.effacer_saisies();
                // (Argon2id prend ~0,5 s : sur un thread ; Windows Hello est désactivé par le changement)
                self.coffre_lancer(move || Resultat::MdpChange(coffre::changer_mdp_ouvert(&mdp)));
            }
        }
        ui.separator();
        if ui.button(tr!("Exporter une copie chiffrée dans le dossier ouvert")).on_hover_text(tr!("Pour une sauvegarde : s’ouvre avec le mot de passe seulement (Windows Hello est lié à ce PC)")).clicked() {
            let date = chrono::Local::now().format("%Y-%m-%d");
            let dest = libre(&self.tab().path.join(format!("Coffre {date}.{}", coffre::EXT)));
            let r = coffre::ouvert().as_ref().map(|o| o.coffre.exporter(&dest));
            match r {
                Some(Ok(())) => self.toast(tr!("Copie chiffrée enregistrée : {chemin}", chemin = dest.display()), false),
                Some(Err(e)) => self.coffre.erreur = Some(e),
                None => {}
            }
        }
    }
}

/// Valeur d'une ligne « libellé : valeur » (libellé court, sans chiffres ni « : »), sinon `None`.
/// « mot de passe : ab: cd » → « ab: cd » ; « ab: cd » seul (sans libellé reconnu) → `None`.
pub fn valeur(ligne: &str) -> Option<&str> {
    // (deux-points suivi d'un espace : « https://… » n'est pas une ligne « libellé : valeur »)
    let (lib, v) = ligne.split_once(": ")?;
    let (lib, v) = (lib.trim(), v.trim());
    let lib_ok = !lib.is_empty() && lib.chars().count() <= 30 && lib.chars().all(|c| c.is_alphabetic() || c == ' ' || c == '-' || c == '\'' || c == '’');
    (lib_ok && !v.is_empty() && lib.chars().any(|c| c.is_alphabetic()) && lib.split_whitespace().count() <= 4).then_some(v)
}

/// `chemin`, ou « nom (2).ext » s'il existe déjà : jamais d'écrasement.
pub fn libre(chemin: &std::path::Path) -> PathBuf {
    if !chemin.exists() {
        return chemin.to_path_buf();
    }
    let stem = chemin.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = chemin.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (2..).map(|n| chemin.with_file_name(format!("{stem} ({n}){ext}"))).find(|p| !p.exists()).unwrap_or_else(|| chemin.to_path_buf())
}
