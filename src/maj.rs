//! Installation d'une mise à jour, visible du début à la fin : bandeau avec l'avancement, et en cas
//! d'échec un message qui reste, avec la raison, « Réessayer » et « Télécharger à la main ».
//!
//! Le socle renomme l'exe en cours en `Files.exe.old`. Un processus Files peut encore tourner depuis
//! le `.old` de la mise à jour d'avant : surtout le serveur des liens d'envoi (`--partage`), qui vit
//! tant qu'un lien est valable (le relancer changerait l'adresse des liens déjà donnés), ou une
//! deuxième fenêtre. Windows refuse alors de remplacer ce fichier (« accès refusé »), mais accepte
//! de le renommer : `liberer_ancien` le met de côté, `nettoyer` l'efface à un démarrage suivant.
use crate::app::{Action, App, UpdateMsg};
use crate::viewer::Lancement;
use egui::{Color32, CornerRadius, Margin, RichText, Ui};
use socle::tr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

pub enum Maj {
    /// Avancement, en pour cent.
    EnCours(Arc<AtomicU32>),
    Echec(String),
}

/// `<exe><fin>` (`Files.exe` + `.old`).
fn avec(exe: &Path, fin: &str) -> PathBuf {
    let mut s = exe.as_os_str().to_owned();
    s.push(fin);
    s.into()
}

/// Libère `<exe>.old` : effacé, ou mis de côté sous un autre nom s'il tourne encore.
fn liberer_ancien(exe: &Path) {
    let old = avec(exe, ".old");
    if std::fs::remove_file(&old).is_err() && old.exists() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
        let _ = std::fs::rename(&old, avec(exe, &format!(".old-{t}")));
    }
}

/// Au démarrage : efface les anciens exe mis de côté (ceux qui tournent encore restent).
pub fn nettoyer(exe: &Path) {
    let (Some(dossier), Some(nom)) = (exe.parent(), exe.file_name()) else { return };
    let debut = format!("{}.old-", nom.to_string_lossy());
    for e in std::fs::read_dir(dossier).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().strip_prefix(&debut).is_some_and(|f| !f.is_empty() && f.bytes().all(|c| c.is_ascii_digit())) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

fn installer(r: &socle::update::Release, pct: &AtomicU32, ctx: &egui::Context) -> Result<(), String> {
    if let Ok(exe) = std::env::current_exe() {
        liberer_ancien(&exe);
    }
    let exe = crate::app::UPDATER.install(r, &|f| {
        pct.store((f * 100.0) as u32, Relaxed);
        ctx.request_repaint();
    })?;
    socle::update::relaunch(&exe).map_err(|e| tr!("la nouvelle version est installée, mais n’a pas pu démarrer ({e}). Ferme Files et rouvre-le.", e = e))
}

impl App {
    pub fn maj_installer(&mut self) {
        let Some(r) = self.update.clone() else { return };
        if matches!(self.maj, Some(Maj::EnCours(_))) {
            return;
        }
        let pct = Arc::new(AtomicU32::new(0));
        self.maj = Some(Maj::EnCours(pct.clone()));
        if cfg!(test) {
            return; // (les tests n'installent rien)
        }
        let (tx, ctx) = (self.update_tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(UpdateMsg::Installed(installer(&r, &pct, &ctx)));
            ctx.request_repaint();
        });
    }

    /// Bandeau au-dessus de la barre du bas, sur toute la largeur : le texte passe à la ligne, il
    /// n'est jamais coupé. Reste affiché jusqu'à la fin, ou jusqu'à ce qu'on le ferme.
    pub fn draw_maj(&mut self, ui: &mut Ui) {
        let Some(maj) = &self.maj else { return };
        let p = self.pal;
        let version = self.update.as_ref().map(|r| r.tag.clone()).unwrap_or_default();
        let mut fermer = false;
        let cadre = egui::Frame::new().fill(p.soft).corner_radius(CornerRadius::same(self.coin(10.0) as u8)).inner_margin(Margin::symmetric(14, 10)).outer_margin(Margin::symmetric(10, 4));
        egui::Panel::bottom("maj").show_separator_line(false).resizable(false).frame(cadre).show(ui, |ui| {
            match maj {
                Maj::EnCours(pct) => {
                    let n = pct.load(Relaxed);
                    let etape = match n {
                        0..60 => tr!("Téléchargement de la mise à jour…"),
                        60..90 => tr!("Vérification du fichier reçu…"),
                        _ => tr!("Installation de la mise à jour…"),
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(format!("{version} · {etape} {n} %")).color(p.text));
                    });
                    ui.add(egui::ProgressBar::new(n as f32 / 100.0).desired_height(6.0));
                    ui.label(RichText::new(tr!("Files redémarre tout seul à la fin. Sur une connexion lente, cela peut prendre quelques minutes.")).color(p.muted).size(12.0));
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                }
                Maj::Echec(e) => {
                    ui.label(RichText::new(tr!("La mise à jour {version} n’a pas pu s’installer", version = version)).color(p.del).strong());
                    ui.add(egui::Label::new(RichText::new(e).color(p.text)).wrap().selectable(true));
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        let b = egui::Button::new(RichText::new(tr!("Réessayer")).color(p.on_accent)).fill(p.accent);
                        if ui.add(b).clicked() {
                            self.actions.push(Action::InstallUpdate);
                        }
                        if ui.button(tr!("Télécharger à la main")).on_hover_text(tr!("Ouvre la page de la version dans le navigateur")).clicked() {
                            self.actions.push(Action::PageMaj);
                        }
                        fermer = ui.add(egui::Button::new(tr!("Plus tard")).fill(Color32::TRANSPARENT)).clicked();
                    });
                }
            }
            #[cfg(test)]
            crate::tests::noter(ui, "maj", ui.min_rect());
        });
        if fermer {
            self.maj = None;
        }
    }

    /// Page de la version sur GitHub.
    pub fn maj_page(&mut self) {
        let page = self.update.as_ref().map(|r| r.page.clone()).filter(|p| !p.is_empty()).unwrap_or_else(|| "https://github.com/Desarrh/files/releases/latest".into());
        self.lancer(Lancement::Windows(page.into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Un programme tourne encore depuis `.old` (le serveur des liens d'envoi après une mise à
    /// jour) : le remplacement du socle échouerait ; mis de côté, il n'échoue plus.
    #[test]
    fn maj_ancien_exe_encore_en_cours() {
        use std::os::windows::process::CommandExt;
        let d = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("test-maj-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (exe, old) = (d.join("Appli.exe"), d.join("Appli.exe.old"));
        // un petit programme de Windows, copié sous notre nom, qui attend sans fenêtre
        let cmd = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\cmd.exe");
        std::fs::copy(&cmd, &exe).unwrap();
        let mut serveur = std::process::Command::new(&exe).args(["/c", "set /p x="]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).creation_flags(0x0800_0000).spawn().unwrap();
        // 1re mise à jour : l'exe en cours devient `.old`
        std::fs::rename(&exe, &old).unwrap();
        std::fs::write(&exe, b"v2").unwrap();
        // 2e mise à jour, comme le socle : effacer `.old` puis renommer l'exe → refusé
        assert!(std::fs::remove_file(&old).is_err() && std::fs::rename(&exe, &old).is_err(), "échec reproduit");
        liberer_ancien(&exe);
        assert!(!old.exists());
        std::fs::rename(&exe, &old).unwrap();
        std::fs::write(&exe, b"v3").unwrap();
        // il tourne toujours, son fichier mis de côté reste ; il part une fois arrêté
        assert!(serveur.try_wait().unwrap().is_none());
        std::fs::write(d.join("Appli.exe.old-notes.txt"), b"a garder").unwrap();
        nettoyer(&exe);
        let mis_de_cote = || std::fs::read_dir(&d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".old-")).count();
        assert_eq!(mis_de_cote(), 2);
        serveur.kill().unwrap();
        serveur.wait().unwrap();
        for _ in 0..50 {
            nettoyer(&exe);
            if mis_de_cote() == 1 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(mis_de_cote(), 1, "seul notre fichier est effacé");
        assert_eq!(std::fs::read(&exe).unwrap(), b"v3");
        std::fs::remove_dir_all(d).unwrap();
    }
}
