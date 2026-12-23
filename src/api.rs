//! Interface pour agents IA : `Files.exe --api '<json>'` (mode d'emploi : `docs/API.md`).
//!
//! La commande part à la fenêtre ouverte par le tube d'instance unique ; la réponse revient par un
//! tube à usage unique créé par le client. Lecture (`state`, `search`) et deux actions sans danger
//! (`open`, `reveal`) : rien ici n'écrit, ne supprime ni ne déplace. Les coffres n'apparaissent
//! jamais : ils sont traités comme s'ils n'existaient pas.
use crate::app::{same_path, Action, App};
use crate::coffre::est_coffre;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Augmente seulement si un champ existant change de sens ou disparaît.
const SCHEMA: u32 = 1;
const TUBE: &str = r"\\.\pipe\Files-api-";
/// Chemins de la sélection donnés en entier (au-delà, `selection_count` dit combien il y en a).
const SELECTION_MAX: usize = 200;

#[derive(Deserialize, Debug, PartialEq)]
#[serde(tag = "cmd", rename_all = "lowercase", deny_unknown_fields)]
pub enum Demande {
    State {},
    Search {
        query: String,
        #[serde(default = "vingt")]
        limit: usize,
    },
    Open {
        path: PathBuf,
        #[serde(default)]
        focus: bool,
    },
    Reveal {
        path: PathBuf,
        #[serde(default)]
        focus: bool,
    },
}

fn vingt() -> usize {
    20
}

/// Réponse prête, ou travail à finir hors du fil de l'interface.
pub enum Reponse {
    Prete(Value),
    Suite(Box<dyn FnOnce() -> Value + Send>),
}

fn erreur(code: &str, message: impl std::fmt::Display) -> Value {
    json!({ "ok": false, "schema": SCHEMA, "error": { "code": code, "message": message.to_string() } })
}

fn ok(mut v: Value) -> Value {
    v["ok"] = true.into();
    v["schema"] = SCHEMA.into();
    v
}

/// Code de sortie d'une réponse (documenté, ne change pas).
fn code_de(v: &Value) -> i32 {
    if v["ok"] == true {
        return 0;
    }
    match v["error"]["code"].as_str() {
        Some("bad_request") => 2,
        Some("not_running") => 3,
        Some("no_answer") => 4,
        _ => 1,
    }
}

/// Lit la demande ; les chemins relatifs le sont au dossier du client.
fn lire(json: &str) -> Result<Demande, Value> {
    let mut d: Demande = serde_json::from_str(json).map_err(|e| erreur("bad_request", e))?;
    if let Demande::Open { path, .. } | Demande::Reveal { path, .. } = &mut d {
        *path = std::path::absolute(&*path).map_err(|e| erreur("bad_request", e))?;
    }
    Ok(d)
}

// ---------------------------------------------------------------------------------------------
// Client : le processus lancé par l'agent
// ---------------------------------------------------------------------------------------------

/// `Files.exe --api <json>` (ou `-` : JSON sur l'entrée standard). Écrit une ligne de JSON et
/// renvoie le code de sortie. N'ouvre jamais de fenêtre.
pub fn client(app: &str, arg: Option<&str>) -> i32 {
    let v = demander(app, arg).unwrap_or_else(|e| e);
    use std::io::Write;
    let _ = writeln!(std::io::stdout(), "{}", ascii(&v.to_string()));
    code_de(&v)
}

/// Lettres accentuées en `\\uXXXX` : le JSON reste juste quelle que soit la page de codes de la
/// console (Windows PowerShell lit la sortie d'un programme dans celle de la machine).
fn ascii(json: &str) -> String {
    let mut s = String::with_capacity(json.len());
    for c in json.chars() {
        if c.is_ascii() {
            s.push(c);
        } else {
            c.encode_utf16(&mut [0; 2]).iter().for_each(|u| s += &format!("\\u{u:04x}"));
        }
    }
    s
}

fn demander(app: &str, arg: Option<&str>) -> Result<Value, Value> {
    let json = match arg {
        Some("-") => std::io::read_to_string(std::io::stdin()).map_err(|e| erreur("bad_request", e))?,
        Some(a) => a.to_string(),
        None => return Err(erreur("bad_request", "usage: Files.exe --api '{\"cmd\":\"state\"}'")),
    };
    let d = lire(json.trim_start_matches('\u{feff}'))?;
    // (chemins déjà rendus absolus : la demande est réécrite)
    let envoi = match &d {
        Demande::State {} => json!({ "cmd": "state" }),
        Demande::Search { query, limit } => json!({ "cmd": "search", "query": query, "limit": limit }),
        Demande::Open { path, focus } => json!({ "cmd": "open", "path": path, "focus": focus }),
        Demande::Reveal { path, focus } => json!({ "cmd": "reveal", "path": path, "focus": focus }),
    };
    let absente = || erreur("not_running", "Files is not open. Start it with: Files.exe <folder>");
    if !socle::instance::tourne(app) {
        return Err(absente());
    }
    let mut alea = [0u8; 16];
    getrandom::fill(&mut alea).map_err(|e| erreur("no_answer", e))?;
    let tube = format!("{TUBE}{:032x}", u128::from_le_bytes(alea));
    let attente = tube_de_reponse(&tube).ok_or_else(|| erreur("no_answer", "reply pipe unavailable"))?;
    match socle::instance::start(app, &["--api".into(), tube, envoi.to_string()]) {
        socle::instance::Start::Forwarded => {}
        _ => return Err(absente()), // (fermée entre-temps ; le mutex pris par `start` est rendu)
    }
    let muette = || erreur("no_answer", "Files did not answer in time (busy, or a menu is open)");
    let texte = attente.recv_timeout(Duration::from_secs(10)).map_err(|_| muette())?;
    serde_json::from_str(&texte).map_err(|_| muette())
}

/// Crée le tube de réponse (local, une seule connexion) et le lit sur un fil.
fn tube_de_reponse(nom: &str) -> Option<std::sync::mpsc::Receiver<String>> {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_NO_DATA, ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND};
    use windows_sys::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT};
    let w: Vec<u16> = nom.encode_utf16().chain(Some(0)).collect();
    let h = unsafe {
        CreateNamedPipeW(w.as_ptr(), PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, 1, 0, 65536, 0, std::ptr::null())
    };
    if h == INVALID_HANDLE_VALUE {
        return None;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let h = h as isize;
    std::thread::spawn(move || {
        let f = unsafe {
            let h = h as windows_sys::Win32::Foundation::HANDLE;
            // (déjà connecté, ou même déjà reparti : sa réponse attend dans le tube)
            if ConnectNamedPipe(h, std::ptr::null_mut()) == 0 && !matches!(GetLastError(), ERROR_PIPE_CONNECTED | ERROR_NO_DATA) {
                return;
            }
            std::fs::File::from_raw_handle(h as _)
        };
        if let Ok(s) = std::io::read_to_string(f) {
            let _ = tx.send(s);
        }
    });
    Some(rx)
}

// ---------------------------------------------------------------------------------------------
// Côté fenêtre
// ---------------------------------------------------------------------------------------------

/// Demande reçue par le tube d'instance : (tube de réponse, JSON).
pub fn recue(args: &[String]) -> Option<(String, String)> {
    match args {
        [a, tube, json] if a == "--api" => Some((tube.clone(), json.clone())),
        _ => None,
    }
}

/// Envoie la réponse, sur un fil (recherche, client parti…).
pub fn repondre(tube: String, r: Reponse) {
    // Le nom vient du message : seul un tube de réponse est accepté, jamais un fichier.
    let suffixe = tube.strip_prefix(TUBE).unwrap_or_default();
    if suffixe.len() != 32 || !suffixe.bytes().all(|b| b.is_ascii_hexdigit()) {
        return;
    }
    std::thread::spawn(move || {
        use std::io::Write;
        use std::os::windows::fs::OpenOptionsExt;
        let v = match r {
            Reponse::Prete(v) => v,
            Reponse::Suite(f) => f(),
        };
        // SECURITY_IDENTIFICATION : le client ne peut pas agir au nom de Files
        if let Ok(mut f) = std::fs::OpenOptions::new().write(true).security_qos_flags(1 << 16).open(&tube) {
            let _ = f.write_all(v.to_string().as_bytes());
        }
    });
}

fn secondes(t: SystemTime) -> Option<u64> {
    t.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

/// Répond à une demande (fil de l'interface, fenêtres réduites comprises). `active` : la dernière
/// fenêtre utilisée.
pub fn repondre_a(apps: &mut [&mut App], active: usize, json: &str) -> Reponse {
    let d = match lire(json) {
        Ok(d) => d,
        Err(e) => return Reponse::Prete(e),
    };
    match d {
        Demande::State {} => {
            let windows: Vec<Value> = apps.iter_mut().enumerate().map(|(i, a)| a.api_fenetre(i == active)).collect();
            Reponse::Prete(ok(json!({ "app": "Files", "version": env!("CARGO_PKG_VERSION"), "index": apps[0].api_index(), "windows": windows })))
        }
        Demande::Search { query, limit } => apps[0].api_chercher(query, limit.clamp(1, 200)),
        Demande::Open { path, focus } => Reponse::Prete(ouvrir(apps, active, path, focus, false)),
        Demande::Reveal { path, focus } => Reponse::Prete(ouvrir(apps, active, path, focus, true)),
    }
}

/// Ouvre un dossier, ou montre un élément dans le sien : l'onglet qui l'affiche déjà (fenêtre
/// utilisée en dernier d'abord), sinon un nouvel onglet, ou une nouvelle fenêtre sans onglets. Le
/// premier plan n'est pris que si on le demande.
fn ouvrir(apps: &mut [&mut App], active: usize, path: PathBuf, focus: bool, montrer: bool) -> Value {
    if est_coffre(&path) || !path.exists() {
        return erreur("not_found", format!("not found: {}", path.display()));
    }
    let dossier = if montrer { path.parent().map(Path::to_path_buf) } else { Some(path.clone()) };
    let Some(dossier) = dossier.filter(|d| d.is_dir()) else {
        return erreur("not_a_folder", "open takes a folder; use reveal for a file");
    };
    let affiche = |a: &App| if same_path(&a.tab().path, &dossier) { Some(a.active) } else { a.tabs.iter().position(|t| same_path(&t.path, &dossier)) };
    let deja = std::iter::once(active).chain(0..apps.len()).find_map(|i| Some((i, affiche(&*apps[i])?)));
    let (i, onglet) = deja.unwrap_or((active, usize::MAX));
    let app = &mut *apps[i];
    let revele = montrer.then_some(path);
    if deja.is_none() && !app.s.onglets {
        let id = app.fenetre_pour(dossier.clone(), revele.clone(), focus);
        return ok(json!({ "window": id, "tab": 0, "folder": dossier, "revealed": revele }));
    }
    if deja.is_none() {
        app.apply(Action::NewTab(dossier.clone()));
    } else if onglet != app.active {
        app.apply(Action::ActivateTab(onglet));
    }
    if let Some(p) = &revele {
        app.apply(Action::ShowInFolder(p.clone()));
    }
    app.bring_front |= focus;
    ok(json!({ "window": app.id, "tab": app.active, "folder": dossier, "revealed": revele }))
}

impl App {
    fn api_index(&self) -> Option<Value> {
        self.index.as_ref().map(|i| {
            let (n, date) = i.data.read().map(|d| (d.len(), d.built)).unwrap_or((0, None));
            json!({ "files": n, "built_at": date.and_then(secondes), "scanning": i.scanning.load(std::sync::atomic::Ordering::Relaxed) })
        })
    }

    fn api_fenetre(&mut self, active: bool) -> Value {
        self.rattraper(); // fenêtre réduite : rien n'a été traité depuis sa dernière image
        let tabs: Vec<Value> = self
            .tabs
            .iter()
            .map(|t| {
                let recents = crate::recents::is_recents(&t.path);
                let sel: Vec<PathBuf> = t.selection().into_iter().filter(|p| !est_coffre(p)).collect();
                json!({
                    "path": (!recents).then_some(&t.path),
                    "kind": if recents { "recent" } else { "folder" },
                    "loading": t.loading,
                    "filter": t.filter,
                    "selection": &sel[..sel.len().min(SELECTION_MAX)],
                    "selection_count": sel.len(),
                })
            })
            .collect();
        let view = if self.s.space_map { "map" } else if self.grille() { "grid" } else { "list" };
        json!({
            "id": self.id,
            "active": active,
            "mode": if self.s.dev { "dev" } else { "desktop" },
            "view": view,
            "active_tab": self.active,
            "tabs": tabs,
        })
    }

    fn api_chercher(&self, query: String, limit: usize) -> Reponse {
        if query.trim().chars().count() < 2 {
            return Reponse::Prete(erreur("bad_request", "query: at least 2 characters"));
        }
        let Some(ix) = &self.index else {
            return Reponse::Prete(erreur("index_off", "global search is turned off in Files"));
        };
        let data = ix.data.clone();
        Reponse::Suite(Box::new(move || {
            // (marge : certains résultats ont disparu du disque depuis le dernier parcours)
            let (hits, total) = match data.read() {
                Ok(d) => (d.search(&query, limit * 2), d.len()),
                Err(_) => (vec![], 0),
            };
            if total == 0 {
                return erreur("index_not_ready", "the index is still being built, try again later");
            }
            let results: Vec<Value> = hits
                .into_iter()
                .filter(|h| !est_coffre(&h.path))
                .filter_map(|h| {
                    let m = std::fs::metadata(&h.path).ok()?;
                    let path = crate::index::real_case(&h.path);
                    Some(json!({
                        "path": path,
                        "name": path.file_name().map_or_else(|| h.name.clone(), |n| n.to_string_lossy().into_owned()),
                        "is_dir": m.is_dir(),
                        "size": (!m.is_dir()).then_some(m.len()),
                        "modified": m.modified().ok().and_then(secondes),
                    }))
                })
                .take(limit)
                .collect();
            ok(json!({ "query": query, "results": results }))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prete(r: Reponse) -> Value {
        match r {
            Reponse::Prete(v) => v,
            Reponse::Suite(f) => f(),
        }
    }

    fn seule(app: &mut App, json: &str) -> Reponse {
        repondre_a(&mut [app], 0, json)
    }

    fn appli(d: &Path) -> App {
        let s = crate::app::Settings { tabs: vec![d.to_path_buf()], global_index: false, folder_sizes: false, ..Default::default() };
        App::new(&egui::Context::default(), s)
    }

    fn attendre(app: &mut App) {
        for _ in 0..500 {
            app.rattraper();
            if app.tabs.iter().all(|t| !t.loading) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("dossier jamais chargé");
    }

    #[test]
    fn lecture_et_actions() {
        let d = std::env::temp_dir().join(format!("files-api-{}", std::process::id()));
        let sous = d.join("sous");
        std::fs::create_dir_all(&sous).unwrap();
        std::fs::write(sous.join("été.txt"), b"x").unwrap();
        std::fs::write(sous.join("prive.coffre"), b"x").unwrap();
        let mut app = appli(&d);
        attendre(&mut app);
        let dem = |v: Value| v.to_string();

        let v = prete(seule(&mut app, r#"{"cmd":"state"}"#));
        assert_eq!((code_de(&v), &v["schema"]), (0, &json!(1)), "{v}");
        assert_eq!(v["windows"][0]["tabs"][0]["path"], json!(d));
        assert!(v["index"].is_null());

        // ouvrir deux fois : un seul onglet de plus
        for _ in 0..2 {
            let v = prete(seule(&mut app, &dem(json!({ "cmd": "open", "path": sous }))));
            assert_eq!((code_de(&v), &v["tab"]), (0, &json!(1)), "{v}");
        }
        assert_eq!(app.tabs.len(), 2);
        assert!(!app.bring_front, "le premier plan n'est pas pris sans qu'on le demande");

        let v = prete(seule(&mut app, &dem(json!({ "cmd": "reveal", "path": sous.join("été.txt") }))));
        assert_eq!(code_de(&v), 0, "{v}");
        attendre(&mut app);
        let v = prete(seule(&mut app, r#"{"cmd":"state"}"#));
        assert_eq!(v["windows"][0]["tabs"][1]["selection"], json!([sous.join("été.txt")]), "{v}");

        // le coffre : introuvable, jamais dans la sélection
        for cmd in ["open", "reveal"] {
            let v = prete(seule(&mut app, &dem(json!({ "cmd": cmd, "path": sous.join("prive.coffre") }))));
            assert_eq!(v["error"]["code"], "not_found");
        }
        app.apply(Action::SelectAll);
        let v = prete(seule(&mut app, r#"{"cmd":"state"}"#));
        assert_eq!(v["windows"][0]["tabs"][1]["selection_count"], 1, "{v}");
        assert!(!v.to_string().contains("coffre"), "{v}");

        // erreurs : codes stables
        for (j, code, sortie) in [
            (dem(json!({ "cmd": "open", "path": sous.join("été.txt") })), "not_a_folder", 1),
            (dem(json!({ "cmd": "open", "path": d.join("rien") })), "not_found", 1),
            (r#"{"cmd":"delete","path":"C:\\x"}"#.into(), "bad_request", 2),
            (r#"{"cmd":"open","path":"C:\\","force":true}"#.into(), "bad_request", 2),
            ("pas du json".into(), "bad_request", 2),
            (r#"{"cmd":"search","query":"x"}"#.into(), "bad_request", 2),
            (r#"{"cmd":"search","query":"xyz"}"#.into(), "index_off", 1),
        ] {
            let v = prete(seule(&mut app, &j));
            assert_eq!((v["error"]["code"].as_str(), code_de(&v)), (Some(code), sortie), "{j} → {v}");
        }
        let _ = std::fs::remove_dir_all(d);
    }

    /// La réponse ne part que vers un tube de réponse, et y arrive entière.
    #[test]
    fn tube_de_reponse_seulement() {
        let f = std::env::temp_dir().join(format!("files-api-{}.txt", std::process::id()));
        std::fs::write(&f, b"intact").unwrap();
        repondre(f.display().to_string(), Reponse::Prete(json!(1)));
        let nom = format!("{TUBE}{:032x}", std::process::id());
        let rx = tube_de_reponse(&nom).unwrap();
        let gros = "é".repeat(100_000);
        repondre(nom, Reponse::Prete(json!(gros)));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), json!(gros).to_string());
        assert_eq!(std::fs::read(&f).unwrap(), b"intact");
        // réponse plus rapide que l'écoute du client : jamais perdue
        for i in 0..300 {
            let nom = format!("{TUBE}{:032x}", (u128::from(std::process::id()) << 32) + i);
            let rx = tube_de_reponse(&nom).unwrap();
            repondre(nom, Reponse::Prete(json!(i)));
            assert_eq!(rx.recv_timeout(Duration::from_secs(5)).as_deref(), Ok(i.to_string().as_str()));
        }
        assert_eq!(demander(&format!("FilesAbsent{}", std::process::id()), Some(r#"{"cmd":"state"}"#)).map_err(|e| code_de(&e)), Err(3));
        let _ = std::fs::remove_file(f);
        let v = json!("été 🎉 \\ \"");
        assert!(ascii(&v.to_string()).is_ascii());
        assert_eq!(serde_json::from_str::<Value>(&ascii(&v.to_string())).unwrap(), v);
    }

    /// Deux fenêtres : celle qui montre déjà le dossier sert ; sans onglets, une nouvelle est demandée.
    #[test]
    fn plusieurs_fenetres() {
        let d = std::env::temp_dir().join(format!("files-api-fen-{}", std::process::id()));
        for n in ["a", "b", "c"] {
            std::fs::create_dir_all(d.join(n)).unwrap();
        }
        let mut un = appli(&d.join("a"));
        let mut deux = App::seconde(&egui::Context::default(), &un, crate::app::AutreFenetre { tabs: vec![d.join("b")], ..Default::default() });
        let dem = |un: &mut App, deux: &mut App, v: Value| prete(repondre_a(&mut [un, deux], 0, &v.to_string()));
        let v = dem(&mut un, &mut deux, json!({ "cmd": "state" }));
        assert_eq!((v["windows"].as_array().unwrap().len(), &v["windows"][0]["active"], &v["windows"][1]["active"]), (2, &json!(true), &json!(false)));
        let v = dem(&mut un, &mut deux, json!({ "cmd": "open", "path": d.join("b") }));
        assert_eq!((v["window"].as_u64(), un.tabs.len(), deux.tabs.len()), (Some(deux.id), 1, 1), "{v}");
        un.s.onglets = false;
        let v = dem(&mut un, &mut deux, json!({ "cmd": "open", "path": d.join("c"), "focus": true }));
        let f = un.demandes_fenetres.pop().expect("fenêtre demandée");
        assert_eq!((v["window"].as_u64(), f.devant, &f.dossier, un.tabs.len()), (Some(f.id), true, &d.join("c"), 1));
        let _ = std::fs::remove_dir_all(d);
    }
}
