//! **Icônes Windows** (réglage « Icônes des fichiers ») : celles de l'Explorateur, lues par le Shell
//! sur un thread et mises en cache. Une icône par **extension** (et une pour les dossiers), sauf
//! pour les fichiers qui ont chacun la leur (`.exe`, `.lnk`, `.ico`, `.url`, `.msc`) : une par
//! fichier. En attendant, l'icône vectorielle de l'app s'affiche : le défilement ne ralentit jamais.
use crate::fsx::Entry;
use crossbeam_channel::{unbounded, Receiver, Sender};
use egui::{Color32, TextureHandle, TextureOptions};
use std::collections::HashMap;
use std::path::PathBuf;

/// Taille lue (px) : nette en liste (16) comme en grille (44), une fois réduite.
const SIZE: u32 = 48;
/// Icônes propres à chaque fichier gardées au plus (les icônes par extension restent).
const MAX_PER_FILE: usize = 1500;

enum Slot {
    Pending,
    Ready(TextureHandle),
    Failed,
}

pub struct SysIcons {
    tx: Sender<(String, PathBuf, Option<Color32>)>,
    rx: Receiver<(String, Option<egui::ColorImage>)>,
    cache: HashMap<String, Slot>,
    per_file: usize,
}

/// Extensions dont chaque fichier a sa propre icône.
fn per_file(ext: &str) -> bool {
    matches!(ext, "exe" | "lnk" | "ico" | "url" | "msc" | "appref-ms")
}

/// Recolore une icône en gardant son relief : les tons moyens deviennent la couleur, les clairs
/// s'éclaircissent, les foncés s'assombrissent un peu (une icône noire prend aussi la couleur). Un dossier jaune devient un dossier vert.
pub fn teinter(mut img: egui::ColorImage, c: Color32) -> egui::ColorImage {
    for p in &mut img.pixels {
        let [r, g, b, a] = p.to_srgba_unmultiplied();
        if a == 0 {
            continue;
        }
        let l = (0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b)) / 255.0;
        let t = |v: u8| if l < 0.72 { f32::from(v) * (0.5 + 0.5 * l / 0.72) } else { f32::from(v) + (255.0 - f32::from(v)) * (l - 0.72) / 0.28 * 0.5 };
        *p = Color32::from_rgba_unmultiplied(t(c.r()) as u8, t(c.g()) as u8, t(c.b()) as u8, a);
    }
    img
}

impl SysIcons {
    pub fn new(ctx: &egui::Context) -> Self {
        let (tx, req_rx) = unbounded::<(String, PathBuf, Option<Color32>)>();
        let (res_tx, rx) = unbounded();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("icones".into())
            .spawn(move || {
                #[cfg(windows)]
                unsafe {
                    let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
                }
                while let Ok((key, path, teinte)) = req_rx.recv() {
                    #[cfg(windows)]
                    let img = crate::thumbs::shell_icon(&path, SIZE);
                    #[cfg(not(windows))]
                    let img = {
                        let _ = path;
                        None
                    };
                    let img = match (img, teinte) {
                        (Some(i), Some(c)) => Some(teinter(i, c)),
                        (i, _) => i,
                    };
                    if res_tx.send((key, img)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            })
            .ok();
        SysIcons { tx, rx, cache: HashMap::new(), per_file: 0 }
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok((key, img)) = self.rx.try_recv() {
            let slot = match img {
                Some(img) => Slot::Ready(ctx.load_texture(format!("icone:{key}"), img, TextureOptions::LINEAR)),
                None => Slot::Failed,
            };
            self.cache.insert(key, slot);
        }
    }

    /// Icône Windows de l'élément si elle est prête ; sinon la demande (et `None`). `teinte` : la
    /// couleur choisie pour cet élément, gardée comme une icône de plus par type et par couleur.
    pub fn get(&mut self, e: &Entry, teinte: Option<Color32>) -> Option<TextureHandle> {
        let (key, path) = if e.is_dir {
            // Icône de dossier ordinaire (celle du Bureau ou de Documents est spéciale).
            ("dossier".to_string(), std::env::temp_dir())
        } else if per_file(&e.ext) {
            (format!("fichier:{}", e.path.to_string_lossy().to_lowercase()), e.path.clone())
        } else {
            (format!("ext:{}", e.ext), e.path.clone())
        };
        let key = match teinte {
            Some(c) => format!("{key}|{}", c.to_hex()),
            None => key,
        };
        match self.cache.get(&key) {
            Some(Slot::Ready(t)) => Some(t.clone()),
            Some(_) => None,
            None => {
                if key.starts_with("fichier:") {
                    self.per_file += 1;
                    if self.per_file > MAX_PER_FILE {
                        self.cache.retain(|k, s| !k.starts_with("fichier:") || matches!(s, Slot::Pending));
                        self.per_file = 0;
                    }
                }
                self.cache.insert(key.clone(), Slot::Pending);
                let _ = self.tx.send((key, path, teinte));
                None
            }
        }
    }

    /// Un fichier a changé : son icône propre (exe, raccourci…) est peut-être différente.
    pub fn invalidate(&mut self, path: &std::path::Path) {
        if self.per_file > 0 {
            let cle = format!("fichier:{}", path.to_string_lossy().to_lowercase());
            self.cache.retain(|k, _| k.strip_prefix(&cle).is_none_or(|reste| !reste.is_empty() && !reste.starts_with('|')));
        }
    }
}
