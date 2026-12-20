//! Interface de l'envoi par lien (`partage.rs`) : fenêtre « Envoyer par lien », « Mes liens »,
//! QR code (aussi pour appairer un téléphone Android à la synchro).

use crate::app::{Action, App};
use crate::partage::{self, Share};
use crossbeam_channel::{Receiver, Sender, unbounded};
use egui::{Align2, Color32, RichText, Ui, vec2};
use socle::tr;
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub enum ShareAct {
    New(Vec<PathBuf>),
    List,
}

pub enum Msg {
    /// Lien prêt : (jeton, adresse complète) ou erreur.
    Ready(Result<(String, String), String>),
    /// Liens, compteurs et adresse du tunnel, relus sur le disque.
    List(Vec<Share>, std::collections::HashMap<String, u32>, String),
    Done(String, bool),
}

pub enum Step {
    Form,
    Wait,
    Link(String),
    Failed(String),
}

pub enum ShareWin {
    New { paths: Vec<PathBuf>, name: String, hours: i64, password: String, step: Step },
    List(Option<(Vec<Share>, std::collections::HashMap<String, u32>, String)>),
}

pub struct ShareState {
    pub win: Option<ShareWin>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

impl Default for ShareState {
    fn default() -> Self {
        let (tx, rx) = unbounded();
        ShareState { win: None, tx, rx }
    }
}

/// Dessine un QR code (`text`) dans un carré de `size` px, fond clair (lisible par un téléphone).
pub fn draw_qr(ui: &mut Ui, text: &str, size: f32) {
    let Ok(code) = qrcode::QrCode::new(text.as_bytes()) else { return };
    let w = code.width();
    let colors = code.to_colors();
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 6.0, Color32::WHITE);
    let quiet = 2.0;
    let cell = size / (w as f32 + 2.0 * quiet);
    for (i, c) in colors.iter().enumerate() {
        if *c == qrcode::Color::Dark {
            let (x, y) = ((i % w) as f32 + quiet, (i / w) as f32 + quiet);
            let r = egui::Rect::from_min_size(rect.min + vec2(x * cell, y * cell), vec2(cell + 0.3, cell + 0.3));
            p.rect_filled(r, 0.0, Color32::BLACK);
        }
    }
}

fn link_of(url: &str, token: &str) -> String {
    format!("{url}/t/{token}")
}

impl App {
    pub fn share_menu(&self, ui: &mut Ui, targets: &[PathBuf], acts: &mut Vec<Action>) {
        if crate::recents::is_recents(&self.tab().path) && targets.is_empty() {
            return;
        }
        if ui.button(tr!("Envoyer par lien…")).on_hover_text(tr!("Téléchargeable depuis un navigateur, PC allumé")).clicked() {
            acts.push(Action::Share(ShareAct::New(targets.to_vec())));
            ui.close();
        }
    }

    pub fn share_apply(&mut self, a: ShareAct) {
        match a {
            ShareAct::New(paths) => {
                let name = match paths.as_slice() {
                    [one] => one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    many => tr!("{n} élément|{n} éléments", n = many.len()),
                };
                self.share.win = Some(ShareWin::New { paths, name, hours: 24, password: String::new(), step: Step::Form });
            }
            ShareAct::List => {
                self.share.win = Some(ShareWin::List(None));
                self.share_reload();
            }
        }
    }

    fn share_reload(&self) {
        let (tx, ctx) = (self.share.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let d = partage::dir();
            let _ = tx.send(Msg::List(partage::load(&d), partage::counts(&d), partage::state(&d).url));
            ctx.request_repaint();
        });
    }

    pub fn tick_share(&mut self) {
        let msgs: Vec<Msg> = self.share.rx.try_iter().collect();
        for m in msgs {
            match m {
                Msg::Ready(r) => {
                    if let Some(ShareWin::New { step, .. }) = &mut self.share.win {
                        *step = match r {
                            Ok((_, link)) => {
                                self.ctx.copy_text(link.clone());
                                Step::Link(link)
                            }
                            Err(e) => Step::Failed(e),
                        };
                    }
                }
                Msg::List(l, c, u) => {
                    if let Some(ShareWin::List(data)) = &mut self.share.win {
                        *data = Some((l, c, u));
                    }
                }
                Msg::Done(m, err) => {
                    self.toast(m, err);
                    self.share_reload();
                }
            }
        }
    }

    pub fn draw_share_windows(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let p = self.pal;
        let mut close = false;
        let win = |t: &str| egui::Window::new(t.to_string()).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0));
        let (tx, app_ctx) = (self.share.tx.clone(), self.ctx.clone());
        match &mut self.share.win {
            None => return,
            Some(ShareWin::New { paths, name, hours, password, step }) => {
                win(tr!("Envoyer par lien")).show(&ctx, |ui| {
                    ui.set_max_width(440.0);
                    match step {
                        Step::Form => {
                            ui.label(RichText::new(name.as_str()).size(15.0).strong());
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.label(tr!("Valable :"));
                                for (h, l) in [(24, tr!("24 h")), (24 * 7, tr!("7 jours")), (24 * 30, tr!("30 jours")), (0, tr!("sans limite"))] {
                                    ui.radio_value(hours, h, l);
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label(tr!("Mot de passe :"));
                                ui.add(egui::TextEdit::singleline(password).password(true).desired_width(180.0));
                            });
                            ui.label(RichText::new(tr!("Cloudflare voit les fichiers. PC allumé requis.")).size(12.0).color(p.muted));
                            ui.horizontal(|ui| {
                                if ui.add(egui::Button::new(RichText::new(tr!("Créer le lien")).color(p.on_accent).strong()).fill(p.accent)).clicked() {
                                    let mut sh = Share {
                                        token: partage::token(),
                                        name: name.clone(),
                                        paths: paths.clone(),
                                        created: chrono::Utc::now().timestamp(),
                                        expires: (*hours > 0).then(|| chrono::Utc::now().timestamp() + *hours * 3600),
                                        password: None,
                                    };
                                    sh.set_password(password);
                                    *step = Step::Wait;
                                    let (tx, c2) = (tx.clone(), app_ctx.clone());
                                    std::thread::spawn(move || {
                                        let d = partage::dir();
                                        let r = (|| {
                                            let mut all = partage::load(&d);
                                            all.push(sh.clone());
                                            partage::save(&d, &all)?;
                                            partage::ensure_server(&d)?;
                                            let url = partage::wait_url(&d)?;
                                            Ok((sh.token.clone(), link_of(&url, &sh.token)))
                                        })();
                                        let _ = tx.send(Msg::Ready(r));
                                        c2.request_repaint();
                                    });
                                }
                                if ui.button(tr!("Annuler")).clicked() {
                                    close = true;
                                }
                            });
                        }
                        Step::Wait => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(tr!("Préparation…"));
                            });
                        }
                        Step::Link(link) => {
                            ui.label(RichText::new(tr!("Lien copié")).color(p.add));
                            ui.add(egui::TextEdit::singleline(&mut link.as_str()).font(egui::TextStyle::Monospace).desired_width(420.0));
                            ui.horizontal(|ui| {
                                draw_qr(ui, link, 150.0);
                            });
                            ui.horizontal(|ui| {
                                if ui.button(tr!("Copier")).clicked() {
                                    ui.ctx().copy_text(link.clone());
                                }
                                if ui.button(tr!("Fermer")).clicked() {
                                    close = true;
                                }
                            });
                        }
                        Step::Failed(e) => {
                            ui.label(RichText::new(tr!("Lien impossible : {e}", e = e)).color(p.del));
                            if ui.button(tr!("Fermer")).clicked() {
                                close = true;
                            }
                        }
                    }
                });
            }
            Some(ShareWin::List(data)) => {
                let mut stop: Option<String> = None;
                egui::Window::new(tr!("Mes liens d’envoi")).collapsible(false).default_width(560.0).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(&ctx, |ui| {
                    match data {
                        None => {
                            ui.spinner();
                        }
                        Some((list, counts, url)) => {
                            let list: Vec<&Share> = list.iter().filter(|s| s.active()).collect();
                            if list.is_empty() {
                                ui.label(tr!("Aucun"));
                            }
                            if url.is_empty() && !list.is_empty() {
                                ui.label(RichText::new(tr!("Démarrage…")).color(p.muted));
                            }
                            for s in list {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&s.name).strong());
                                    let until = match s.expires {
                                        Some(e) => chrono::DateTime::from_timestamp(e, 0).map(|d| d.with_timezone(&chrono::Local).format(tr!("jusqu’au %d/%m %H:%M")).to_string()).unwrap_or_default(),
                                        None => tr!("sans expiration").into(),
                                    };
                                    let n = counts.get(&s.token).copied().unwrap_or(0);
                                    let mut info = tr!("{fin} · {n} téléchargement|{fin} · {n} téléchargements", fin = until, n = n);
                                    if s.password.is_some() {
                                        info = format!("{info} · {}", tr!("mot de passe"));
                                    }
                                    ui.label(RichText::new(info).size(12.0).color(p.muted));
                                });
                                ui.horizontal(|ui| {
                                    if ui.add_enabled(!url.is_empty(), egui::Button::new(tr!("Copier le lien"))).clicked() {
                                        ui.ctx().copy_text(link_of(url, &s.token));
                                    }
                                    if ui.button(RichText::new(tr!("Arrêter")).color(p.del)).clicked() {
                                        stop = Some(s.token.clone());
                                    }
                                });
                                ui.separator();
                            }
                        }
                    }
                    if ui.button(tr!("Fermer")).clicked() {
                        close = true;
                    }
                });
                if let Some(tok) = stop {
                    let (tx, c2) = (tx.clone(), app_ctx.clone());
                    std::thread::spawn(move || {
                        let d = partage::dir();
                        let mut all = partage::load(&d);
                        all.retain(|s| s.token != tok);
                        let m = match partage::save(&d, &all) {
                            Ok(()) => Msg::Done(tr!("Lien arrêté : il ne marche plus").into(), false),
                            Err(e) => Msg::Done(tr!("Impossible d’arrêter le lien : {e}", e = e), true),
                        };
                        let _ = tx.send(m);
                        c2.request_repaint();
                    });
                }
            }
        }
        if close || (self.share.win.is_some() && ctx.input(|i| i.key_pressed(egui::Key::Escape))) {
            self.share.win = None;
        }
    }
}
