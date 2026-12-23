//! Fenêtre « Téléphone » (`telephone.rs`) : code QR, lien en clair, « Copier le lien », temps
//! restant, ce qui a été envoyé ou reçu. Fermer la fenêtre arrête le lien.

use crate::app::App;
use crate::telephone::{self, Evt, Mode, Serveur};
use egui::{Align2, RichText, Ui, vec2};
use socle::tr;
use std::time::{Duration, Instant};

pub struct TelWin {
    mode: Mode,
    serveur: Result<Serveur, String>,
    /// (ligne, erreur ?)
    journal: Vec<(String, bool)>,
}

#[cfg(test)]
impl TelWin {
    /// Captures : l'adresse affichée (et celle du code QR), pour la remplacer par une inventée.
    pub fn url_mut(&mut self) -> Option<&mut String> {
        self.serveur.as_mut().ok().map(|s| &mut s.url)
    }
    /// Le lien a expiré, vu de la fenêtre.
    pub fn expirer(&mut self) {
        self.serveur.as_mut().unwrap().fin = Instant::now();
    }
}

impl App {
    /// Ouvre la fenêtre et démarre le lien (sur l'adresse locale du PC).
    pub fn telephone_ouvrir(&mut self, mode: Mode) {
        // (mode test : 127.0.0.1 seulement, aucune demande du pare-feu — règle n° 0)
        let ip = if socle::testmode::enabled() { Some(std::net::Ipv4Addr::LOCALHOST) } else { telephone::ip_locale() };
        let serveur = match ip {
            None => Err(tr!("Pas de réseau local").to_string()),
            Some(ip) => telephone::demarrer(mode.clone(), ip, Some(self.ctx.clone())).map_err(|e| tr!("Lien impossible : {e}", e = e)),
        };
        self.telephone = Some(TelWin { mode, serveur, journal: Vec::new() });
    }

    pub fn draw_telephone(&mut self, ui: &mut Ui) {
        let Some(w) = self.telephone.as_mut() else { return };
        let ctx = ui.ctx().clone();
        let p = self.pal;
        let envoi = matches!(w.mode, Mode::Envoi(_));
        if let Ok(s) = &w.serveur {
            for e in s.evts.try_iter() {
                w.journal.push(match e {
                    Evt::Envoye(n) => (tr!("{nom} envoyé", nom = n), false),
                    Evt::Recu(p) => (tr!("{nom} reçu", nom = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), false),
                    Evt::Erreur(m) => (m, true),
                });
            }
        }
        let mut ouvert = true;
        let mut fermer = false;
        let mut nouveau = false;
        let titre = if envoi { tr!("Envoyer vers le téléphone") } else { tr!("Recevoir depuis le téléphone") };
        egui::Window::new(titre)
            .id(egui::Id::new("telephone"))
            .open(&mut ouvert)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(&ctx, |ui| {
                ui.set_max_width(400.0);
                let resume = match &w.mode {
                    Mode::Envoi(v) => match v.as_slice() {
                        [un] => un.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                        tous => tr!("{n} élément|{n} éléments", n = tous.len()),
                    },
                    Mode::Reception(d) => tr!("Vers : {dossier}", dossier = d.display()),
                };
                ui.label(RichText::new(resume).strong());
                match &w.serveur {
                    Err(e) => {
                        ui.label(RichText::new(e.as_str()).color(p.del));
                    }
                    Ok(s) if Instant::now() >= s.fin => {
                        ui.label(tr!("Lien expiré"));
                        // (un lien neuf couperait ce qui passe encore)
                        if s.en_cours() {
                            ui.label(RichText::new(tr!("Transfert en cours…")).color(p.live));
                            ctx.request_repaint_after(Duration::from_secs(1));
                        } else {
                            nouveau = ui.button(tr!("Nouveau lien")).clicked();
                        }
                    }
                    Ok(s) => {
                        ui.label(RichText::new(tr!("Même Wi-Fi que ce PC")).color(p.muted).size(12.5)).on_hover_text(tr!("Si Windows le demande, autorise Files sur les réseaux privés"));
                        ui.vertical_centered(|ui| crate::partage_ui::draw_qr(ui, &s.url, 220.0));
                        ui.horizontal(|ui| {
                            ui.add(egui::Label::new(RichText::new(s.url.as_str()).monospace().size(12.0)).selectable(true).wrap());
                        });
                        ui.horizontal(|ui| {
                            if ui.button(tr!("Copier le lien")).clicked() {
                                ui.ctx().copy_text(s.url.clone());
                            }
                            let reste = s.fin.saturating_duration_since(Instant::now()).as_secs().div_ceil(60);
                            ui.label(RichText::new(tr!("Expire dans {n} min", n = reste)).color(p.muted).size(12.0));
                        });
                        ctx.request_repaint_after(Duration::from_secs(1));
                    }
                }
                for (l, err) in w.journal.iter().rev().take(8) {
                    ui.label(RichText::new(l.as_str()).size(12.0).color(if *err { p.del } else { p.text }));
                }
                ui.add_space(4.0);
                fermer = ui.button(tr!("Arrêter")).clicked();
            });
        if nouveau {
            let mode = w.mode.clone();
            self.telephone_ouvrir(mode);
        } else if !ouvert || fermer {
            self.telephone = None; // (arrête le serveur)
        }
    }
}
