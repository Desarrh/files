//! Remarques sur un diff (vue Dev) : on clique sur une ligne (ou on glisse sur plusieurs), on écrit,
//! puis l'ensemble devient une demande prête pour l'agent, avec fichiers, lignes et extraits.
//! Gardées en mémoire seulement.
use crate::app::{Action, App};
use crate::git::{DiffLine, LineKind};
use egui::{vec2, Frame, Margin, RichText, Sense, Ui};
use socle::icons::{self, Icon, Look};
use socle::tr;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Remarque {
    pub root: PathBuf,
    pub fichier: String,
    /// Lignes du fichier actuel, ou de l'ancien si `retire`.
    pub debut: u32,
    pub fin: u32,
    pub retire: bool,
    pub extrait: Vec<String>,
    pub texte: String,
}

#[derive(Default)]
pub struct Remarques {
    pub liste: Vec<Remarque>,
    pub saisie: Option<Remarque>,
    /// Le champ doit prendre le clavier.
    frais: bool,
    /// Ligne du diff où la sélection a commencé (glisser, Maj+clic).
    pub ancre: Option<usize>,
    /// Sélection en cours à la souris.
    pub glisse: bool,
}

/// Lignes d'extrait gardées par remarque.
const EXTRAIT: usize = 20;

/// Fichier de la ligne `i` : le dernier en-tête au-dessus, sinon celui du diff affiché.
pub fn fichier_de<'a>(lignes: &'a [DiffLine], i: usize, seul: Option<&'a str>) -> Option<&'a str> {
    lignes[..=i].iter().rev().find(|l| l.kind == LineKind::File).map(|l| l.text.as_str()).or(seul)
}

/// Remarque vide sur les lignes `a` à `b` du diff (dans un seul fichier).
pub fn viser(root: &Path, lignes: &[DiffLine], seul: Option<&str>, a: usize, b: usize) -> Option<Remarque> {
    let fichier = fichier_de(lignes, a.min(lignes.len().checked_sub(1)?), seul)?;
    // rester dans le fichier de départ
    let (bas, haut) = (a.min(b), a.max(b).min(lignes.len() - 1));
    let bas = (bas..=a).rev().take_while(|&i| lignes[i].kind != LineKind::File).last()?;
    let haut = (a..=haut).take_while(|&i| lignes[i].kind != LineKind::File).last()?;
    let prises: Vec<&DiffLine> = lignes[bas..=haut].iter().filter(|l| l.kind != LineKind::Hunk).collect();
    let nouv: Vec<u32> = prises.iter().filter_map(|l| l.new_no).collect();
    let retire = nouv.is_empty();
    let nos = if retire { prises.iter().filter_map(|l| l.old_no).collect() } else { nouv };
    let mut extrait: Vec<String> = prises
        .iter()
        .take(EXTRAIT)
        .map(|l| format!("{}{}", match l.kind { LineKind::Add => "+", LineKind::Del => "-", _ => " " }, l.text))
        .collect();
    if prises.len() > EXTRAIT {
        extrait.push("…".into());
    }
    Some(Remarque { root: root.into(), fichier: fichier.into(), debut: *nos.iter().min()?, fin: *nos.iter().max()?, retire, extrait, texte: String::new() })
}

impl Remarque {
    pub fn vise(&self, root: &Path, fichier: Option<&str>, l: &DiffLine) -> bool {
        let no = if self.retire { l.old_no.filter(|_| l.kind == LineKind::Del) } else { l.new_no };
        self.root == root && fichier == Some(self.fichier.as_str()) && no.is_some_and(|n| n >= self.debut && n <= self.fin)
    }

    /// « src/main.rs:12-14 »
    pub fn lieu(&self) -> String {
        let l = if self.debut == self.fin { self.debut.to_string() } else { format!("{}-{}", self.debut, self.fin) };
        if self.retire { tr!("{fichier}, anciennes lignes {lignes} (supprimées)", fichier = self.fichier, lignes = l) } else { format!("{}:{l}", self.fichier) }
    }
}

/// La demande complète, prête à coller.
pub fn demande(root: &Path, liste: &[Remarque]) -> String {
    let nom = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut t = tr!("Voici mes remarques sur les derniers changements de « {dossier} ». Applique-les, puis dis-moi ce que tu as changé.", dossier = nom);
    for (i, r) in liste.iter().filter(|r| r.root == root).enumerate() {
        // clôture plus longue que celles de l'extrait (fichiers Markdown)
        let mut cloture = String::from("```");
        while r.extrait.iter().any(|l| l.contains(&cloture)) {
            cloture.push('`');
        }
        t += &format!("\n\n{}. {}\n{cloture}diff\n{}\n{cloture}\n{}", i + 1, r.lieu(), r.extrait.join("\n"), r.texte.trim());
    }
    t.push('\n');
    t
}

impl Remarques {
    pub fn commencer(&mut self, r: Remarque) {
        // (autres lignes choisies : le texte déjà tapé reste)
        let texte = self.saisie.take().map_or(r.texte.clone(), |s| s.texte);
        self.saisie = Some(Remarque { texte, ..r });
        self.frais = true;
    }

    /// Range la saisie dans la liste (rien si elle est vide).
    pub fn valider(&mut self) {
        if let Some(r) = self.saisie.take_if(|r| !r.texte.trim().is_empty()) {
            self.liste.push(r);
            self.ancre = None;
        }
    }

    pub fn du_depot(&self, root: &Path) -> usize {
        self.liste.iter().filter(|r| r.root == root).count()
    }
}

impl App {
    /// Bas du volet de diff : remarque en cours, liste, et les deux façons de l'envoyer.
    pub fn draw_remarques(&mut self, ui: &mut Ui) {
        let Some(root) = self.repo.as_ref().map(|r| r.root.clone()) else { return };
        if self.remarques.saisie.as_ref().is_none_or(|s| s.root != root) && self.remarques.du_depot(&root) == 0 {
            return;
        }
        let p = self.pal;
        let mut acts = Vec::new();
        egui::Panel::bottom("remarques").frame(Frame::NONE.inner_margin(Margin::symmetric(14, 10))).show(ui, |ui| {
            let rq = &mut self.remarques;
            let n = rq.du_depot(&root);
            if n > 0 {
                ui.label(RichText::new(tr!("Remarques ({n})", n = n)).strong());
                let mut retirer = None;
                let mut reprendre = None;
                egui::ScrollArea::vertical().id_salt("remarques").max_height(120.0).auto_shrink([false, true]).show(ui, |ui| {
                    for (i, r) in rq.liste.iter().enumerate().filter(|(_, r)| r.root == root) {
                        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click());
                        if resp.hovered() {
                            ui.painter().rect_filled(rect, 6.0, p.hover_bg);
                        }
                        let police = egui::FontId::monospace(12.0);
                        let l = ui.painter().layout_no_wrap(r.lieu(), police.clone(), p.muted).size().x.min(rect.width() * 0.45);
                        socle::ui::paint_text_left(ui, rect, rect.left() + 6.0, &r.lieu(), police, p.muted, l + 1.0);
                        socle::ui::paint_text_left(ui, rect, rect.left() + l + 18.0, &r.texte.replace('\n', " "), egui::FontId::proportional(13.0), p.text, rect.width() - l - 48.0);
                        let x = egui::Rect::from_center_size(egui::pos2(rect.right() - 14.0, rect.center().y), vec2(22.0, 22.0));
                        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(x));
                        if icons::button(&mut c, Icon::Close, 20.0, Look::tool(&p), tr!("Retirer")).clicked() {
                            retirer = Some(i);
                        } else if resp.on_hover_text(&r.texte).clicked() {
                            reprendre = Some(i);
                        }
                    }
                });
                if let Some(i) = retirer {
                    rq.liste.remove(i);
                }
                if let Some(i) = reprendre {
                    rq.valider();
                    rq.saisie = Some(rq.liste.remove(i));
                    rq.frais = true;
                }
            }
            if let Some(s) = rq.saisie.as_mut().filter(|s| s.root == root) {
                ui.add_space(4.0);
                ui.add(egui::Label::new(RichText::new(s.lieu()).monospace().size(12.0).color(p.accent)).truncate());
                let r = ui.add(egui::TextEdit::multiline(&mut s.texte).id(egui::Id::new("remarque")).hint_text(tr!("Ta remarque sur ces lignes")).desired_rows(2).desired_width(f32::INFINITY));
                if std::mem::take(&mut rq.frais) {
                    r.request_focus();
                }
                let (valider, annuler) = ui.input(|i| (i.modifiers.command && i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
                let pleine = !s.texte.trim().is_empty();
                ui.horizontal(|ui| {
                    if ui.add_enabled(pleine, egui::Button::new(tr!("Ajouter"))).on_hover_text(socle::i18n::keys("Ctrl+Entrée")).clicked() || valider {
                        rq.valider();
                    }
                    if ui.button(tr!("Annuler")).clicked() || annuler {
                        (rq.saisie, rq.ancre) = (None, None);
                    }
                });
            }
            let prete = rq.du_depot(&root) > 0 || rq.saisie.as_ref().is_some_and(|s| !s.texte.trim().is_empty());
            if prete {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    let b = egui::Button::new(RichText::new(tr!("Copier comme demande")).color(p.on_accent).strong()).fill(p.accent);
                    let (copier, ouvrir) = (ui.add(b).clicked(), ui.button(tr!("Ouvrir Claude Code ici")).on_hover_text(tr!("Nouvelle session sur ce dépôt, demande déjà écrite : il ne reste qu’à l’envoyer")).clicked());
                    if copier || ouvrir {
                        rq.valider();
                        let texte = demande(&root, &rq.liste);
                        acts.push(if ouvrir { Action::ClaudeDemande(root.clone(), texte) } else { Action::CopierDemande(texte) });
                    }
                    if ui.button(tr!("Tout effacer")).clicked() {
                        rq.liste.retain(|r| r.root != root);
                        (rq.saisie, rq.ancre) = (None, None);
                    }
                });
            }
        });
        self.actions.extend(acts);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -10,3 +10,3 @@\n avant\n-vieux\n+neuf\n fin\ndiff --git a/b.md b/b.md\n@@ -1 +0,0 @@\n-```\n";

    #[test]
    fn lignes_et_demande() {
        let l = crate::git::parse_diff(DIFF);
        let root = Path::new(r"C:\depots\démo");
        // 0 fichier, 1 hunk, 2 ctx 10, 3 retirée 11, 4 ajoutée 11, 5 ctx 12, 6 fichier, 7 hunk, 8 retirée 1
        let mut a = viser(root, &l, None, 2, 4).unwrap();
        assert_eq!((a.lieu().as_str(), a.extrait.len()), ("src/a.rs:10-11", 3));
        assert!(a.vise(root, Some("src/a.rs"), &l[4]) && !a.vise(root, Some("src/a.rs"), &l[5]) && !a.vise(root, Some("b.md"), &l[4]));
        // une sélection qui déborde reste dans son fichier, dans les deux sens
        assert_eq!(viser(root, &l, None, 5, 8).unwrap().lieu(), "src/a.rs:12");
        assert_eq!(viser(root, &l, None, 8, 2).unwrap().fichier, "b.md");
        assert!(viser(root, &l, None, 0, 0).is_none() && viser(root, &l, None, 1, 1).is_none());
        let mut b = viser(root, &l, None, 8, 8).unwrap();
        assert!(b.retire);
        a.texte = "Garde l'ancien nom".into();
        b.texte = " Pourquoi ? ".into();
        let mut rq = Remarques::default();
        rq.commencer(a);
        rq.valider();
        rq.commencer(b);
        rq.valider();
        rq.commencer(viser(root, &l, None, 5, 5).unwrap());
        rq.valider(); // vide : pas ajoutée
        assert_eq!(rq.du_depot(root), 2);
        let t = demande(root, &rq.liste);
        assert!(t.contains("1. src/a.rs:10-11\n```diff\n avant\n-vieux\n+neuf\n```\nGarde l'ancien nom"), "{t}");
        assert!(t.contains("\n````diff\n-```\n````\nPourquoi ?\n"), "{t}");
        // diff d'un seul fichier : pas d'en-tête
        assert_eq!(viser(root, &l[1..6], Some("x.rs"), 1, 1).unwrap().lieu(), "x.rs:10");
    }
}
