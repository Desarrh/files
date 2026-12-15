//! Banc de mesure, **mode test seulement** (`--test-hors-ecran` + `EXPLORATEUR_MESURE=<fichier>`) :
//! temps jusqu'à la 1re image (depuis la création du processus), temps d'affichage du dossier
//! passé en argument, puis, avec `EXPLORATEUR_DEFILER=liste|grille`, temps par image pendant un
//! défilement piloté par des événements egui injectés dans cette instance (aucune souris Windows).
//! Résultats ajoutés au fichier (`clé=valeur`), puis l'instance s'arrête après le défilement.
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Images de défilement mesurées.
const IMAGES: usize = 300;

pub struct Mesure {
    fichier: PathBuf,
    defiler: Option<bool>,
    image1: bool,
    dossier: bool,
    /// Début du défilement (après le chargement et 1 s de calme), temps de chaque image.
    debut_defil: Option<Instant>,
    pret_depuis: Option<Instant>,
    temps: Vec<f64>,
    /// Défilement maximal atteint (vérifie que la liste a bien défilé).
    decalage: f32,
}

impl Mesure {
    pub fn depuis_env() -> Option<Mesure> {
        if !socle::testmode::enabled() {
            return None;
        }
        let fichier = PathBuf::from(std::env::var_os("EXPLORATEUR_MESURE")?);
        let defiler = std::env::var("EXPLORATEUR_DEFILER").ok().map(|v| v == "grille");
        Some(Mesure { fichier, defiler, image1: false, dossier: false, debut_defil: None, pret_depuis: None, temps: Vec::new(), decalage: 0.0 })
    }

    /// Réglages fixes : pas d'index global ni de calcul de tailles (ils occupent le processeur
    /// pendant des secondes et fausseraient le repos), thème clair, vue Bureau.
    pub fn regler(&self, s: &mut crate::app::Settings) {
        s.global_index = false;
        s.folder_sizes = false;
        s.dark = None;
        s.apparence.theme = Some(socle::theme::ModeTheme::Clair);
        s.dev = false;
        s.space_map = false;
        s.preview = true;
        s.grid = self.defiler == Some(true);
        s.window = Some((1280.0, 800.0));
        if let Some(d) = socle::update::arguments().into_iter().find(|a| !a.starts_with("--")) {
            s.tabs = vec![PathBuf::from(d)];
            s.active = 0;
        }
    }

    fn ecrire(&self, ligne: &str) {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&self.fichier) {
            let _ = writeln!(f, "{ligne}");
        }
    }

    /// Avant `take_egui_input` : pendant le défilement, un cran de molette par image.
    pub fn avant(&mut self, input: &mut egui::RawInput, centre: egui::Pos2) {
        if let Some(t) = self.debut_defil {
            if t.elapsed() < Duration::from_secs(60) && self.temps.len() < IMAGES {
                if self.temps.is_empty() {
                    input.events.push(egui::Event::PointerMoved(centre));
                }
                // vers le bas, puis vers le haut à mi-parcours
                let sens = if self.temps.len() < IMAGES / 2 { -1.0 } else { 1.0 };
                input.events.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(0.0, sens),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    modifiers: Default::default(),
                });
            }
        }
    }

    /// Après la présentation de l'image (`debut` = début de `paint`). Vrai : redessiner tout de suite.
    pub fn apres(&mut self, debut: Instant, app: &crate::app::App) -> bool {
        if !self.image1 {
            self.image1 = true;
            self.ecrire(&format!("image1_ms={:.1}", depuis_creation_ms()));
        }
        let t = app.tab();
        if !self.dossier && !t.loading && !t.view.is_empty() {
            self.dossier = true;
            self.ecrire(&format!("dossier_ms={:.1} elements={}", depuis_creation_ms(), t.view.len()));
            self.pret_depuis = Some(Instant::now());
        }
        let Some(grille) = self.defiler else { return false };
        match self.debut_defil {
            None => {
                if self.pret_depuis.is_some_and(|p| p.elapsed() > Duration::from_secs(2)) {
                    self.debut_defil = Some(Instant::now());
                }
                true
            }
            Some(_) => {
                self.temps.push(debut.elapsed().as_secs_f64() * 1e3);
                self.decalage = self.decalage.max(t.scroll_offset);
                if self.temps.len() >= IMAGES {
                    let mut v = self.temps[5..].to_vec(); // (premières images : textures, polices)
                    v.sort_by(|a, b| a.total_cmp(b));
                    let q = |f: f64| v[((v.len() - 1) as f64 * f) as usize];
                    self.ecrire(&format!(
                        "defil_{}: mediane={:.2} p95={:.2} max={:.2} images={} decalage_max={:.0} fond_image={}",
                        if grille { "grille" } else { "liste" },
                        q(0.5),
                        q(0.95),
                        v[v.len() - 1],
                        v.len(),
                        self.decalage,
                        app.hab.avec_image()
                    ));
                    std::process::exit(0);
                }
                true
            }
        }
    }
}

/// Millisecondes écoulées depuis la création du processus (chargement de l'exe compris).
fn depuis_creation_ms() -> f64 {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        let z = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut c, mut e, mut k, mut u) = (z, z, z, z);
        if GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u) != 0 {
            let ft = ((c.dwHighDateTime as u64) << 32 | c.dwLowDateTime as u64) as f64; // 100 ns depuis 1601
            let unix_ms = (ft - 116_444_736_000_000_000.0) / 10_000.0;
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64() * 1e3).unwrap_or(0.0);
            return now - unix_ms;
        }
    }
    0.0
}
