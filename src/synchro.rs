//! Synchro de dossiers entre PC (« un OneDrive maison »).
//!
//! L'explorateur sert d'interface et **pilote Syncthing** (open source, éprouvé) : chiffrement TLS
//! de bout en bout, identité par clé d'appareil, relais et passage des box, versions, conflits
//! jamais écrasés. Choix et mesures : `docs/SYNCHRO-FAISABILITE.md`.
//!
//! - `syncthing.exe` est téléchargé à la demande depuis les releases GitHub officielles (empreinte
//!   SHA-256 vérifiée) dans `%LOCALAPPDATA%\Explorateur\synchro\`, avec sa propre config
//!   (`home\`) : il ne touche pas à un Syncthing déjà installé.
//! - Il tourne sans fenêtre, se met à jour seul et redémarre seul s'il plante. Une entrée
//!   « Exécuter » de Windows (`Explorateur.exe --synchro`) le relance à chaque ouverture de session :
//!   rien à réactiver à la main.
//! - Dialogue par son API REST locale (127.0.0.1, clé d'API) avec un petit client HTTP/1.0 ;
//!   les changements arrivent par l'API d'événements (attente longue : 0 % CPU au repos).
//! - Règle « chaque appli marche seule » : sans Syncthing (absent, arrêté, en panne), l'explorateur
//!   marche normalement, la synchro est simplement signalée « arrêtée ».

use crossbeam_channel::{Receiver, Sender, unbounded};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use socle::tr;

const NO_WINDOW: u32 = 0x0800_0000;
const NEW_GROUP: u32 = 0x0000_0200;
/// Garde des versions : échelonnée jusqu'à 1 an (choix de l'utilisateur).
pub const MAX_AGE_S: u64 = 365 * 24 * 3600;
/// Durée de validité d'une invitation.
pub const INVITE_SECS: i64 = 24 * 3600;
/// Débit sur Internet : données demandées d'avance par dossier (le PC qui reçoit tire les blocs ;
/// 32 Mo par défaut bride les liaisons lointaines) et connexions TCP en parallèle par appareil.
pub const PULL_PENDING_KIB: u64 = 256 * 1024;
pub const CONNECTIONS: u64 = 4;
/// Préfixe des codes d'invitation.
const INVITE_PREFIX: &str = "EXPLO1-";

// ---------- Emplacements ----------

/// `%LOCALAPPDATA%\Files\synchro` (FilesTest en mode test).
pub fn dir() -> PathBuf {
    socle::paths::cache_dir(crate::app::app_name()).join("synchro")
}
pub fn exe_in(dir: &Path) -> PathBuf {
    dir.join("syncthing.exe")
}
pub fn home_in(dir: &Path) -> PathBuf {
    dir.join("home")
}

fn no_window(c: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(NO_WINDOW);
    }
    let _ = c;
}

/// `curl.exe` de Windows par son chemin complet, HTTPS seulement (comme `socle::update`).
fn curl() -> std::process::Command {
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let mut c = std::process::Command::new(root.join("System32").join("curl.exe"));
    c.args(["--proto", "=https", "--proto-redir", "=https"]);
    no_window(&mut c);
    c
}

// ---------- Installation de Syncthing ----------

/// Dernière release Windows 64 bits de Syncthing : (tag, adresse, sha256).
pub fn parse_release(json: &[u8]) -> Result<(String, String, String), String> {
    let v: Value = serde_json::from_slice(json).map_err(|_| tr!("réponse GitHub illisible").to_string())?;
    let tag = v["tag_name"].as_str().ok_or(tr!("aucune release de Syncthing"))?.to_string();
    let asset = v["assets"]
        .as_array()
        .and_then(|a| {
            a.iter().find(|a| {
                let n = a["name"].as_str().unwrap_or("");
                n.starts_with("syncthing-windows-amd64-") && n.ends_with(".zip")
            })
        })
        .ok_or(tr!("pas de version Windows dans la release de Syncthing"))?;
    let url = asset["browser_download_url"].as_str().unwrap_or("").to_string();
    if !url.starts_with("https://github.com/syncthing/") {
        return Err(tr!("adresse refusée : {url}", url = url));
    }
    let sha = asset["digest"]
        .as_str()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(tr!("release sans empreinte SHA-256 : refusée"))?
        .to_ascii_lowercase();
    Ok((tag, url, sha))
}

fn sha256_file(p: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let mut f = std::fs::File::open(p).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h).map_err(|e| e.to_string())?;
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Sort `syncthing.exe` du zip officiel (taille bornée, en-tête MZ vérifié).
pub fn extract_exe(zip_path: &Path, out: &Path) -> Result<(), String> {
    const MAX: u64 = 300 * 1024 * 1024;
    let f = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| tr!("zip invalide : {e}", e = e))?;
    for i in 0..z.len() {
        let mut e = z.by_index(i).map_err(|e| e.to_string())?;
        let is_exe = e.enclosed_name().and_then(|n| n.file_name().map(|f| f.eq_ignore_ascii_case("syncthing.exe"))).unwrap_or(false);
        if !is_exe {
            continue;
        }
        let tmp = out.with_extension("exe.tmp");
        let mut o = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let n = std::io::copy(&mut (&mut e).take(MAX + 1), &mut o).map_err(|e| e.to_string())?;
        drop(o);
        let mut head = [0u8; 2];
        let mz = std::fs::File::open(&tmp).and_then(|mut f| f.read_exact(&mut head)).is_ok() && &head == b"MZ";
        if n > MAX || !mz {
            let _ = std::fs::remove_file(&tmp);
            return Err(tr!("le zip de Syncthing ne contient pas un exe valide").into());
        }
        let _ = std::fs::remove_file(out);
        return std::fs::rename(&tmp, out).map_err(|e| e.to_string());
    }
    Err(tr!("syncthing.exe absent du zip").into())
}

/// Télécharge Syncthing (bloquant, à appeler sur un thread). Rien si l'exe est déjà là.
pub fn install(dir: &Path) -> Result<(), String> {
    let exe = exe_in(dir);
    if exe.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let out = curl()
        .args(["-sL", "--max-time", "20", "-H", "User-Agent: explorateur-synchro", "-H", "Accept: application/vnd.github+json", "--"])
        .arg("https://api.github.com/repos/syncthing/syncthing/releases/latest")
        .output()
        .map_err(|e| tr!("curl introuvable : {e}", e = e))?;
    if !out.status.success() {
        return Err(tr!("pas de connexion à GitHub").into());
    }
    let (_, url, sha) = parse_release(&out.stdout)?;
    let zip_path = dir.join("telechargement.zip");
    let st = curl()
        .args(["-sL", "--fail", "--max-time", "900", "-H", "User-Agent: explorateur-synchro", "-o"])
        .arg(&zip_path)
        .arg("--")
        .arg(&url)
        .status()
        .map_err(|e| e.to_string())?;
    if !st.success() {
        let _ = std::fs::remove_file(&zip_path);
        return Err(tr!("téléchargement de Syncthing échoué").into());
    }
    let got = sha256_file(&zip_path)?;
    let r = if got != sha {
        Err(tr!("empreinte SHA-256 différente : téléchargement refusé").to_string())
    } else {
        extract_exe(&zip_path, &exe)
    };
    let _ = std::fs::remove_file(&zip_path);
    r
}

// ---------- Configuration ----------

/// Réseau de l'instance : normal (Internet, découverte, relais), ou boucle locale seulement (tests :
/// aucun port ouvert vers l'extérieur, rien qui déclenche le pare-feu).
#[derive(Clone, Copy, Debug)]
pub enum Net {
    Internet,
    #[cfg_attr(not(test), allow(dead_code))]
    Loopback(u16),
}

fn rep(s: &mut String, from: &str, to: &str) {
    if s.contains(from) {
        *s = s.replacen(from, to, 1);
    }
}

/// Réglages appliqués au `config.xml` neuf : port de l'API choisi, pas de navigateur, pas de
/// statistiques ni de rapports de plantage envoyés (données confidentielles), conflits jamais
/// supprimés.
pub fn patch_config(xml: &str, gui_port: u16, net: Net) -> String {
    let mut s = xml.to_string();
    // (l'adresse de l'API est la seule <address> au format hôte:port)
    if let Some(a) = s.find("<gui ").and_then(|g| s[g..].find("<address>").map(|i| g + i + 9)) {
        if let Some(b) = s[a..].find("</address>") {
            s.replace_range(a..a + b, &format!("127.0.0.1:{gui_port}"));
        }
    }
    rep(&mut s, "<startBrowser>true</startBrowser>", "<startBrowser>false</startBrowser>");
    rep(&mut s, "<urAccepted>0</urAccepted>", "<urAccepted>-1</urAccepted>");
    rep(&mut s, "<crashReportingEnabled>true</crashReportingEnabled>", "<crashReportingEnabled>false</crashReportingEnabled>");
    rep(&mut s, "<maxConflicts>10</maxConflicts>", "<maxConflicts>-1</maxConflicts>");
    if let Net::Loopback(p) = net {
        rep(&mut s, "<listenAddress>default</listenAddress>", &format!("<listenAddress>tcp://127.0.0.1:{p}</listenAddress>"));
        for k in ["globalAnnounceEnabled", "localAnnounceEnabled", "relaysEnabled", "natEnabled"] {
            rep(&mut s, &format!("<{k}>true</{k}>"), &format!("<{k}>false</{k}>"));
        }
        rep(&mut s, "<autoUpgradeIntervalH>12</autoUpgradeIntervalH>", "<autoUpgradeIntervalH>0</autoUpgradeIntervalH>");
    }
    s
}

/// Port libre sur 127.0.0.1.
pub fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map(|a| a.port()).unwrap_or(48384)
}

/// Crée la config (clé d'appareil comprise) si elle n'existe pas encore.
pub fn prepare_home(exe: &Path, home: &Path, net: Net) -> Result<(), String> {
    let cfg = home.join("config.xml");
    if cfg.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(home).map_err(|e| e.to_string())?;
    let mut c = std::process::Command::new(exe);
    c.arg("generate").arg(format!("--home={}", home.display())).arg("--no-port-probing");
    c.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    no_window(&mut c);
    let st = c.status().map_err(|e| tr!("Syncthing ne démarre pas : {e}", e = e))?;
    let xml = std::fs::read_to_string(&cfg).map_err(|_| tr!("Syncthing n'a pas créé sa config ({st})", st = st))?;
    std::fs::write(&cfg, patch_config(&xml, free_port(), net)).map_err(|e| e.to_string())
}

// ---------- API REST ----------

#[derive(Clone, Debug, PartialEq)]
pub struct Api {
    pub port: u16,
    pub key: String,
}

fn between<'a>(s: &'a str, a: &str, b: &str) -> Option<&'a str> {
    let i = s.find(a)? + a.len();
    let j = s[i..].find(b)?;
    Some(&s[i..i + j])
}

/// Port et clé de l'API, lus dans le `config.xml`.
pub fn api_from_config(xml: &str) -> Option<Api> {
    let gui = &xml[xml.find("<gui ")?..];
    let gui = &gui[..gui.find("</gui>")?];
    let addr = between(gui, "<address>", "</address>")?;
    let port = addr.rsplit(':').next()?.trim_end_matches('/').parse().ok()?;
    let key = between(gui, "<apikey>", "</apikey>")?.to_string();
    (!key.is_empty()).then_some(Api { port, key })
}

pub fn api_in(home: &Path) -> Option<Api> {
    api_from_config(&std::fs::read_to_string(home.join("config.xml")).ok()?)
}

/// Encodage d'un paramètre d'URL.
pub fn enc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// Réponse HTTP brute → (code, corps).
pub fn parse_response(buf: &[u8]) -> Result<(u16, &[u8]), String> {
    let end = buf.windows(4).position(|w| w == b"\r\n\r\n").ok_or(tr!("réponse de Syncthing coupée"))?;
    let head = String::from_utf8_lossy(&buf[..end]);
    let code = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).ok_or(tr!("réponse de Syncthing illisible"))?;
    Ok((code, &buf[end + 4..]))
}

/// Octets lus à Syncthing (mesures).
#[cfg(test)]
pub static LUS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Réglage refusé parce que `config.xml` n'a pas pu être remplacé ?
pub fn config_pas_enregistree(path: &str, erreur: &str) -> bool {
    path.starts_with("/rest/config") && erreur.contains("config.xml: ")
}

impl Api {
    /// Appel bloquant (127.0.0.1 seulement). Corps vide → `Value::Null`.
    pub fn call(&self, method: &str, path: &str, body: Option<&Value>, timeout: Duration) -> Result<Value, String> {
        // Windows refuse à Syncthing de remplacer son `config.xml` si quelqu'un le lit à cet instant
        // (nous, un antivirus) : le changement est pris mais pas enregistré. Même demande, à refaire.
        for essai in 1..5 {
            match self.call_une_fois(method, path, body, timeout) {
                Err(e) if config_pas_enregistree(path, &e) => std::thread::sleep(Duration::from_millis(100 * essai)),
                r => return r,
            }
        }
        self.call_une_fois(method, path, body, timeout)
    }

    fn call_une_fois(&self, method: &str, path: &str, body: Option<&Value>, timeout: Duration) -> Result<Value, String> {
        let addr = SocketAddr::from(([127, 0, 0, 1], self.port));
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(800)).map_err(|_| tr!("Syncthing ne répond pas").to_string())?;
        let _ = s.set_read_timeout(Some(timeout));
        let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let req = format!(
            "{method} {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nX-API-Key: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            self.key,
            body.len()
        );
        s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).map_err(|e| tr!("Syncthing : {e}", e = e))?;
        #[cfg(test)]
        LUS.fetch_add(buf.len() as u64, Ordering::Relaxed);
        let (code, data) = parse_response(&buf)?;
        if !(200..300).contains(&code) {
            let msg = String::from_utf8_lossy(data).trim().to_string();
            return Err(tr!("Syncthing a refusé ({code}) : {msg}", code = code, msg = msg));
        }
        if data.iter().all(|b| b.is_ascii_whitespace()) {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_slice(data).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(data).into_owned())))
    }
    pub fn get(&self, path: &str) -> Result<Value, String> {
        self.call("GET", path, None, Duration::from_secs(10))
    }
    pub fn send(&self, method: &str, path: &str, body: &Value) -> Result<Value, String> {
        self.call(method, path, Some(body), Duration::from_secs(20))
    }
    pub fn is_up(&self) -> bool {
        self.call("GET", "/rest/system/ping", None, Duration::from_millis(800)).is_ok()
    }
}

// ---------- Processus ----------

/// Lance Syncthing sans fenêtre, détaché (il survit à l'explorateur et redémarre seul s'il plante).
pub fn start(exe: &Path, home: &Path) -> Result<(), String> {
    let mut c = std::process::Command::new(exe);
    c.arg("serve")
        .arg(format!("--home={}", home.display()))
        .arg("--no-browser")
        .arg(format!("--log-file={}", home.join("syncthing.log").display()))
        .args(["--log-max-old-files=1", "--log-max-size=5000000"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(NO_WINDOW | NEW_GROUP);
    }
    c.spawn().map(|_| ()).map_err(|e| tr!("Syncthing ne démarre pas : {e}", e = e))
}

/// Installe si besoin, prépare la config, démarre si arrêté, attend que l'API réponde (≤ 20 s).
pub fn ensure_running(dir: &Path, net: Net) -> Result<Api, String> {
    install(dir)?;
    let (exe, home) = (exe_in(dir), home_in(dir));
    prepare_home(&exe, &home, net)?;
    let api = api_in(&home).ok_or(tr!("config de Syncthing illisible"))?;
    if api.is_up() {
        return Ok(api);
    }
    start(&exe, &home)?;
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(250));
        if let Some(api) = api_in(&home).filter(|a| a.is_up()) {
            return Ok(api);
        }
    }
    Err(tr!("Syncthing ne répond pas après 20 s").into())
}

/// Réglages de débit appliqués aussi aux dossiers et appareils créés avant eux (sans effet s'ils y sont).
pub fn tune(api: &Api) -> Result<(), String> {
    let cfg = api.get("/rest/config")?;
    let me = api.get("/rest/system/status")?["myID"].as_str().unwrap_or("").to_string();
    for f in cfg["folders"].as_array().into_iter().flatten() {
        if f["pullerMaxPendingKiB"].as_u64().unwrap_or(0) < PULL_PENDING_KIB {
            let id = f["id"].as_str().unwrap_or("");
            api.send("PATCH", &format!("/rest/config/folders/{}", enc(id)), &json!({ "pullerMaxPendingKiB": PULL_PENDING_KIB }))?;
        }
    }
    for d in cfg["devices"].as_array().into_iter().flatten() {
        let id = d["deviceID"].as_str().unwrap_or("");
        if id != me && d["numConnections"].as_u64().unwrap_or(0) < CONNECTIONS {
            api.send("PATCH", &format!("/rest/config/devices/{}", enc(id)), &json!({ "numConnections": CONNECTIONS }))?;
        }
    }
    Ok(())
}

pub fn shutdown(api: &Api) {
    let _ = api.call("POST", "/rest/system/shutdown", None, Duration::from_secs(3));
}

// ---------- Démarrage avec Windows ----------

pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "Explorateur synchro";

/// Ajoute ou retire « `"exe" --synchro` » de la clé « Exécuter » (HKCU).
pub fn set_autostart_at(key: &str, exe: &str, on: bool) -> bool {
    use crate::winx::default_explorer as reg;
    if on { reg::set(key, Some(RUN_NAME), &format!("\"{exe}\" --synchro")) } else {
        reg::delete_value(key, Some(RUN_NAME));
        true
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn autostart_at(key: &str) -> Option<String> {
    crate::winx::default_explorer::get_value(key, Some(RUN_NAME))
}

/// Démarrage avec la session : jamais depuis une version de développement ni un conteneur d'app.
pub fn set_autostart(on: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    if on && (crate::winx::default_explorer::is_dev_build(&exe) || crate::winx::virtualized()) {
        return Err(tr!("version de développement : démarrage automatique non inscrit").into());
    }
    if set_autostart_at(RUN_KEY, &exe.to_string_lossy(), on) { Ok(()) } else { Err(tr!("écriture du registre refusée").into()) }
}

// ---------- État ----------

#[derive(Clone, Debug, Default)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub connected: bool,
}

/// Tous les dossiers qui contiennent ces chemins relatifs (« a/b/c » → « a/b », « a »).
pub fn dossiers_de(chemins: &HashSet<String>) -> HashSet<String> {
    let mut d = HashSet::new();
    for c in chemins {
        let mut c = c.as_str();
        while let Some((parent, _)) = c.rsplit_once('/') {
            if !d.insert(parent.to_string()) {
                break; // (ses parents y sont déjà)
            }
            c = parent;
        }
    }
    d
}

#[derive(Clone, Debug, Default)]
pub struct Folder {
    pub id: String,
    pub label: String,
    pub path: PathBuf,
    /// Appareils qui partagent ce dossier (sans nous).
    pub devices: Vec<String>,
    /// « idle », « scanning », « syncing », « error »…
    pub state: String,
    pub need_files: u64,
    pub need_bytes: u64,
    pub error: String,
    /// Chemins relatifs (minuscules, « / ») encore à recevoir ou à envoyer.
    pub busy: HashSet<String>,
    /// Dossiers qui en contiennent (même forme) : une question par ligne affichée, sans tout relire.
    pub busy_dossiers: HashSet<String>,
    /// Motifs d'exclusion (`.stignore`).
    pub ignores: Vec<String>,
    /// Appareils qui n'ont pas encore accepté ce dossier.
    pub waiting: Vec<String>,
    /// Appareils à qui il manque des fichiers.
    pub retards: Vec<Retard>,
    /// `busy` ne dit pas tout (trop de fichiers, ou liste d'il y a un instant) : un fichier qui n'y
    /// est pas n'est pas forcément à jour.
    pub partiel: bool,
}

/// Ce qu'un appareil n'a pas encore d'un dossier.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Retard {
    pub device: String,
    pub connected: bool,
    pub bytes: u64,
}

impl Folder {
    /// Personne n'a encore accepté : rien ne circule.
    pub fn attend(&self) -> bool {
        !self.devices.is_empty() && self.waiting.len() == self.devices.len()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Pending {
    pub id: String,
    pub name: String,
}

/// Dossier annoncé par un appareil déjà relié, et pas partagé avec lui ici : il veut rejoindre le
/// nôtre (le dossier existe ici), ou nous propose le sien. Syncthing n'en fait pas une demande
/// d'appareil (`Pending`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Offer {
    pub folder: String,
    /// Nom donné par l'autre appareil.
    pub label: String,
    pub device: String,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub my_id: String,
    pub my_name: String,
    pub devices: Vec<Device>,
    pub folders: Vec<Folder>,
    pub pending: Vec<Pending>,
    pub offers: Vec<Offer>,
}

impl Snapshot {
    /// Dossier synchronisé qui contient `p`, et le chemin relatif (minuscules, « / »).
    pub fn folder_of(&self, p: &Path) -> Option<(&Folder, String)> {
        let lp = p.to_string_lossy().to_lowercase().replace('/', "\\");
        self.folders.iter().find_map(|f| {
            let root = f.path.to_string_lossy().to_lowercase().replace('/', "\\");
            let root = root.trim_end_matches('\\');
            if lp == root {
                return Some((f, String::new()));
            }
            lp.strip_prefix(root).and_then(|r| r.strip_prefix('\\')).map(|r| (f, r.replace('\\', "/")))
        })
    }
    pub fn device_name(&self, id_or_short: &str) -> String {
        if !self.my_id.is_empty() && self.my_id.starts_with(id_or_short) {
            return tr!("{nom} (ce PC)", nom = self.my_name);
        }
        self.devices
            .iter()
            .find(|d| d.id.starts_with(id_or_short))
            .map(|d| d.name.clone())
            .unwrap_or_else(|| id_or_short.chars().take(7).collect())
    }
}

/// Fichiers rendus au plus par Syncthing dans une liste.
const LISTE: usize = 2000;

/// Listes de fichiers en attente (`need`, `remoteneed`) déjà lues. Sur un gros dossier, une liste
/// coûte cher (0,1 s et 1,4 Mo pour 50 000 fichiers) et change à chaque événement : relue seulement
/// si elle a changé, et pas plus d'un vingtième du temps.
#[derive(Default)]
pub struct Suivi {
    listes: HashMap<String, Liste>,
    /// Une liste d'il y a un instant a servi : à relire bientôt.
    pub a_relire: bool,
}

struct Liste {
    cle: [u64; 5],
    noms: HashSet<String>,
    /// Elle disait tout.
    entiere: bool,
    lue: Instant,
    cout: Duration,
}

impl Suivi {
    /// Ajoute à `busy` les fichiers de la liste `path`. Faux : elle ne dit pas tout.
    fn ajouter(&mut self, api: &Api, path: String, champs: &[&str], cle: [u64; 5], busy: &mut HashSet<String>) -> bool {
        let connue = self.listes.get(&path);
        if connue.is_none_or(|l| l.cle != cle && l.lue.elapsed() >= l.cout * 20) {
            let lue = Instant::now();
            if let Ok(v) = api.get(&format!("{path}&perpage={LISTE}")) {
                let tous = || champs.iter().flat_map(|k| v[*k].as_array().into_iter().flatten());
                let noms = tous().filter_map(|i| i["name"].as_str()).map(|n| n.replace('\\', "/").to_lowercase()).collect();
                self.listes.insert(path.clone(), Liste { cle, noms, entiere: tous().count() < LISTE, lue, cout: lue.elapsed() });
            }
        }
        let Some(l) = self.listes.get(&path) else { return false };
        busy.extend(l.noms.iter().cloned());
        self.a_relire |= l.cle != cle;
        l.entiere && l.cle == cle
    }
}

/// Demandes de dossier (`/rest/cluster/pending/folders`), la plus ancienne d'abord.
pub fn parse_offers(v: &Value) -> Vec<Offer> {
    let mut l: Vec<(&str, Offer)> = Vec::new();
    for (folder, f) in v.as_object().into_iter().flatten() {
        for (device, o) in f["offeredBy"].as_object().into_iter().flatten() {
            let label = o["label"].as_str().filter(|l| !l.is_empty()).unwrap_or(folder).to_string();
            l.push((o["time"].as_str().unwrap_or(""), Offer { folder: folder.clone(), label, device: device.clone() }));
        }
    }
    l.sort_by(|a, b| (a.0, &a.1.folder, &a.1.device).cmp(&(b.0, &b.1.folder, &b.1.device)));
    l.into_iter().map(|o| o.1).collect()
}

/// `device` a-t-il accepté le dossier ? Relié, il le dit parfois (`remoteState`) ; sinon, Syncthing ne
/// tient une suite de fichiers (`remoteSequence`) que pour qui partage le dossier, même hors ligne.
pub fn a_accepte(etat: &str, db: &Value, device: &str) -> bool {
    match etat {
        "valid" | "paused" => true,
        "notSharing" => false,
        _ => db["remoteSequence"].get(device).is_some() || !db["remoteSequence"].is_object(),
    }
}

/// Lit tout l'état utile (une quinzaine d'appels locaux, quelques ms).
#[cfg_attr(not(test), allow(dead_code))]
pub fn snapshot(api: &Api) -> Result<Snapshot, String> {
    snapshot_suivi(api, &mut Suivi::default())
}

/// Comme `snapshot`, sans relire ce qui n'a pas changé depuis l'appel d'avant.
pub fn snapshot_suivi(api: &Api, suivi: &mut Suivi) -> Result<Snapshot, String> {
    suivi.a_relire = false;
    let st = api.get("/rest/system/status")?;
    let my_id = st["myID"].as_str().unwrap_or("").to_string();
    let cfg = api.get("/rest/config")?;
    let conns = api.get("/rest/system/connections").unwrap_or(Value::Null);
    let connected = |id: &str| conns["connections"][id]["connected"].as_bool().unwrap_or(false);
    let mut s = Snapshot { my_id: my_id.clone(), ..Default::default() };
    for d in cfg["devices"].as_array().into_iter().flatten() {
        let id = d["deviceID"].as_str().unwrap_or("").to_string();
        let name = d["name"].as_str().unwrap_or("").to_string();
        if id == my_id {
            s.my_name = name;
        } else {
            s.devices.push(Device { connected: connected(&id), name: if name.is_empty() { id.chars().take(7).collect() } else { name }, id });
        }
    }
    for f in cfg["folders"].as_array().into_iter().flatten() {
        let id = f["id"].as_str().unwrap_or("").to_string();
        let devices: Vec<String> =
            f["devices"].as_array().into_iter().flatten().filter_map(|d| d["deviceID"].as_str()).filter(|d| *d != my_id).map(String::from).collect();
        let q = enc(&id);
        let db = api.get(&format!("/rest/db/status?folder={q}")).unwrap_or(Value::Null);
        let n = |v: &Value, k: &str| v[k].as_u64().unwrap_or(0);
        let (mut busy, mut partiel) = (HashSet::new(), false);
        if n(&db, "needFiles") > 0 {
            let cle = [n(&db, "needFiles"), n(&db, "needBytes"), n(&db, "sequence"), 0, 0];
            partiel |= !suivi.ajouter(api, format!("/rest/db/need?folder={q}"), &["progress", "queued", "rest"], cle, &mut busy);
        }
        // Une question par appareil, relié ou non : a-t-il accepté, et que lui manque-t-il ?
        let (mut waiting, mut retards) = (Vec::new(), Vec::new());
        for d in &devices {
            let de = format!("folder={q}&device={}", enc(d));
            let c = api.get(&format!("/rest/db/completion?{de}")).unwrap_or(Value::Null);
            if !a_accepte(c["remoteState"].as_str().unwrap_or(""), &db, d) {
                waiting.push(d.clone());
                continue;
            }
            let cle = [n(&c, "needItems"), n(&c, "needDeletes"), n(&c, "needBytes"), n(&c, "sequence"), n(&db, "sequence")];
            if cle[0] + cle[1] > 0 {
                retards.push(Retard { device: d.clone(), connected: connected(d), bytes: cle[2] });
                partiel |= !suivi.ajouter(api, format!("/rest/db/remoteneed?{de}"), &["files"], cle, &mut busy);
            }
        }
        let ignores = api
            .get(&format!("/rest/db/ignores?folder={q}"))
            .ok()
            .and_then(|v| v["ignore"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()))
            .unwrap_or_default();
        s.folders.push(Folder {
            label: f["label"].as_str().filter(|l| !l.is_empty()).unwrap_or(&id).to_string(),
            path: PathBuf::from(f["path"].as_str().unwrap_or("")),
            devices,
            state: db["state"].as_str().unwrap_or(if f["paused"].as_bool() == Some(true) { "paused" } else { "unknown" }).to_string(),
            need_files: db["needFiles"].as_u64().unwrap_or(0),
            need_bytes: db["needBytes"].as_u64().unwrap_or(0),
            error: db["error"].as_str().unwrap_or("").to_string(),
            busy_dossiers: dossiers_de(&busy),
            busy,
            ignores,
            waiting,
            retards,
            partiel,
            id,
        });
    }
    if let Ok(p) = api.get("/rest/cluster/pending/devices") {
        for (id, v) in p.as_object().into_iter().flatten() {
            s.pending.push(Pending { id: id.clone(), name: v["name"].as_str().unwrap_or("").to_string() });
        }
    }
    if let Ok(p) = api.get("/rest/cluster/pending/folders") {
        s.offers = parse_offers(&p);
    }
    Ok(s)
}

// ---------- Actions ----------

fn token(n: usize) -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::new();
    while out.len() < n {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        for c in format!("{:016x}", h.finish()).chars() {
            out.push(c);
        }
    }
    out.truncate(n);
    out
}

fn folder_body(api: &Api, id: &str, label: &str, path: &Path, others: &[String]) -> Result<Value, String> {
    let mut f = api.get("/rest/config/defaults/folder")?;
    f["id"] = json!(id);
    f["label"] = json!(label);
    f["path"] = json!(path.to_string_lossy());
    f["maxConflicts"] = json!(-1);
    f["pullerMaxPendingKiB"] = json!(PULL_PENDING_KIB);
    // Versions échelonnées : toutes les 30 s la 1re heure, 1 par heure le 1er jour, 1 par jour le
    // 1er mois, 1 par semaine jusqu'à 1 an.
    f["versioning"] = json!({"type": "staggered", "params": {"maxAge": MAX_AGE_S.to_string()}, "cleanupIntervalS": 3600});
    let mut devs = f["devices"].as_array().cloned().unwrap_or_default();
    for d in others {
        devs.push(json!({"deviceID": d}));
    }
    f["devices"] = Value::Array(devs);
    Ok(f)
}

/// Synchronise un dossier existant (identifiant neuf). Renvoie l'identifiant. `ignores` : règles
/// posées **avant** le premier parcours (mode dépôt : rien du code ne part, même une seconde).
pub fn add_folder(api: &Api, path: &Path, ignores: &[String]) -> Result<String, String> {
    let label = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Dossier".into());
    let id = format!("{}-{}", &token(10)[..5], &token(10)[5..10]);
    create_folder(api, folder_body(api, &id, &label, path, &[])?, ignores)?;
    Ok(id)
}

/// Crée un dossier ; avec des règles d'exclusion, il naît en pause, reçoit ses règles, puis repart.
fn create_folder(api: &Api, mut body: Value, ignores: &[String]) -> Result<(), String> {
    if ignores.is_empty() {
        return api.send("POST", "/rest/config/folders", &body).map(|_| ());
    }
    let id = body["id"].as_str().unwrap_or("").to_string();
    body["paused"] = json!(true);
    api.send("POST", "/rest/config/folders", &body)?;
    api.send("POST", &format!("/rest/db/ignores?folder={}", enc(&id)), &json!({ "ignore": ignores }))?;
    api.send("PATCH", &format!("/rest/config/folders/{}", enc(&id)), &json!({ "paused": false })).map(|_| ())
}

// ---------- Mode dépôt (Git + synchro) ----------

/// Élément ignoré par Git, proposé au partage.
#[derive(Clone, Debug, PartialEq)]
pub struct RepoItem {
    /// Chemin relatif « / », sans « / » final.
    pub rel: String,
    pub is_dir: bool,
    pub size: u64,
    /// Coché d'avance : ressemble à des données (résultats, logs, sorties de tests).
    pub suggested: bool,
    /// Secret (.env, clés) : jamais partagé.
    pub secret: bool,
}

/// Secrets : exclus dans tous les cas, à toute profondeur.
pub const SECRET_PATTERNS: [&str; 7] = [".env*", "*.pem", "*.key", "*.pfx", "id_rsa*", "rclone.conf", "*credentials*"];

/// Liste noire en dur (projet Optiskan, d'après sa session) : données personnelles, dumps de base,
/// sites retirés, clés du bucket. Chemins relatifs ; un nom sans « / » vaut à toute profondeur.
pub const NEVER_SHARE: [&str; 4] = ["tools/prospect/data", "sauvegardes", "exclusions", "deploy/rclone.conf"];

fn never_share(rel: &str) -> bool {
    let r = rel.to_lowercase();
    NEVER_SHARE.iter().any(|n| r == *n || r.ends_with(&format!("/{n}")) || r.starts_with(&format!("{n}/")))
}

fn is_secret(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with(".env") && n != ".env.example" && !n.ends_with(".example")
        || n.ends_with(".pem")
        || n.ends_with(".key")
        || n.ends_with(".pfx")
        || n.starts_with("id_rsa")
        || n == "rclone.conf"
        || n.contains("credentials")
}

/// Données à proposer : résultats, sorties, dossiers de logs. Pas les `.log` isolés, ni les artefacts
/// régénérables (Playwright `e2e-*`, `worker-tmp*`).
fn looks_like_data(rel: &str) -> bool {
    let n = rel.to_lowercase();
    if n.ends_with(".log") || n.contains("e2e") || n.contains("worker-tmp") {
        return false;
    }
    ["resultat", "result", "sortie", "output", "logs"].iter().any(|w| n.contains(w))
}

fn tree_size(p: &Path) -> u64 {
    let Ok(m) = std::fs::symlink_metadata(p) else { return 0 };
    if !m.is_dir() {
        return m.len();
    }
    std::fs::read_dir(p).map(|rd| rd.flatten().map(|e| tree_size(&e.path())).sum()).unwrap_or(0)
}

/// Ce que Git ignore dans un dépôt (sans `.git`, dépendances ni dossiers de build), avec la taille.
/// Lecture seule : `--no-optional-locks` n'écrit pas l'index. À appeler sur un thread.
pub fn git_ignored(root: &Path) -> Result<Vec<RepoItem>, String> {
    let mut c = std::process::Command::new("git");
    c.arg("-C").arg(root).args(["--no-optional-locks", "status", "--ignored", "--porcelain=v1", "-z"]);
    no_window(&mut c);
    let out = c.output().map_err(|_| tr!("git introuvable").to_string())?;
    if !out.status.success() {
        return Err(tr!("ce dossier n'est pas un dépôt Git lisible").into());
    }
    let mut items: Vec<RepoItem> = String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .filter_map(|l| l.strip_prefix("!! "))
        .filter_map(|rel| {
            let is_dir = rel.ends_with('/');
            let rel = rel.trim_end_matches('/').to_string();
            let name = rel.rsplit('/').next().unwrap_or(&rel).to_lowercase();
            if crate::fsx::is_build_dir(&name) || name == "node_modules" || name == ".git" {
                return None;
            }
            let secret = is_secret(&name) || never_share(&rel);
            Some(RepoItem { suggested: !secret && looks_like_data(&rel), secret, size: 0, is_dir, rel })
        })
        .collect();
    for it in &mut items {
        it.size = tree_size(&root.join(it.rel.replace('/', "\\")));
    }
    items.sort_by_key(|a| std::cmp::Reverse(a.size));
    Ok(items)
}

/// Règles `.stignore` du mode dépôt : secrets et dépendances exclus, puis seulement les éléments
/// choisis, tout le reste (le code, suivi par Git) ignoré. La 1re règle qui correspond gagne.
pub fn repo_ignores(includes: &[String]) -> Vec<String> {
    let mut v = vec!["// Mode dépôt (explorateur) : le code passe par Git, seules ces données sont synchronisées".to_string(), "/.git".into(), "node_modules".into()];
    v.extend(SECRET_PATTERNS.iter().map(|s| s.to_string()));
    v.extend(NEVER_SHARE.iter().map(|n| if n.contains('/') { format!("/{n}") } else { n.to_string() }));
    v.extend(includes.iter().map(|i| format!("!{}", ignore_pattern(i))));
    v.push("*".into());
    v
}

/// Mode dépôt (règles finissant par « * ») : `rel` (minuscules, « / ») est-il partagé ?
pub fn shared_in_repo(ignores: &[String], rel: &str) -> bool {
    if ignores.last().map(|l| l.as_str()) != Some("*") {
        return true;
    }
    ignores.iter().filter_map(|l| l.strip_prefix("!/")).any(|inc| {
        let inc = inc.replace('\\', "").to_lowercase();
        rel == inc || rel.starts_with(&format!("{inc}/")) || inc.starts_with(&format!("{rel}/"))
    })
}

// ---------- Déplacer dans la synchro (raccourci laissé sur place) ----------

/// Est-ce une jonction ou un lien symbolique ?
pub fn is_link(p: &Path) -> bool {
    std::fs::symlink_metadata(p).map(|m| m.file_type().is_symlink() || {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
    }).unwrap_or(false)
}

fn drive(p: &Path) -> String {
    p.components().next().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Déplace le contenu de `src` dans `dest` ; un nom déjà pris garde les deux (« nom (de ce PC).ext »).
/// Renvoie le nombre d'éléments renommés.
fn merge_into(src: &Path, dest: &Path) -> Result<usize, String> {
    let mut renamed = 0;
    for e in std::fs::read_dir(src).map_err(|e| e.to_string())?.flatten() {
        let (from, to) = (e.path(), dest.join(e.file_name()));
        let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if !to.exists() {
            std::fs::rename(&from, &to).map_err(|e| tr!("{chemin} : {e}", chemin = from.display(), e = e))?;
        } else if is_dir && to.is_dir() {
            renamed += merge_into(&from, &to)?;
            let _ = std::fs::remove_dir(&from);
        } else {
            let stem = to.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let ext = to.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
            let mut n = 1;
            // (nom montré à l'utilisateur : dans sa langue)
            let mut alt = dest.join(tr!("{stem} (de ce PC){ext}", stem = stem, ext = ext));
            while alt.exists() {
                n += 1;
                alt = dest.join(tr!("{stem} (de ce PC) {n}{ext}", stem = stem, n = n, ext = ext));
            }
            std::fs::rename(&from, &alt).map_err(|e| tr!("{chemin} : {e}", chemin = from.display(), e = e))?;
            renamed += 1;
        }
    }
    Ok(renamed)
}

/// Crée une jonction (`mklink /J`, sans droits admin) : `link` → `target`.
pub fn junction(link: &Path, target: &Path) -> Result<(), String> {
    let mut c = std::process::Command::new("cmd");
    c.arg("/c").arg("mklink").arg("/J").arg(link).arg(target);
    c.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    no_window(&mut c);
    match c.status() {
        Ok(st) if st.success() && is_link(link) => Ok(()),
        _ => Err(tr!("raccourci (jonction) impossible à créer").into()),
    }
}

/// Déplace le dossier `src` dans `dest` (même disque : instantané) et laisse à sa place une jonction :
/// les programmes qui écrivent dans `src` continuent sans rien changer. Si `dest` existe déjà
/// (données reçues de l'autre PC), les contenus sont fusionnés sans rien écraser.
pub fn move_into_sync(src: &Path, dest: &Path) -> Result<usize, String> {
    if !src.is_dir() || is_link(src) {
        return Err(tr!("ce n'est pas un dossier ordinaire (déjà un raccourci ?)").into());
    }
    if drive(src) != drive(dest) {
        return Err(tr!("le dossier synchronisé doit être sur le même disque").into());
    }
    let (ls, ld) = (src.to_string_lossy().to_lowercase(), dest.to_string_lossy().to_lowercase());
    if ld.starts_with(&format!("{ls}\\")) || ls.starts_with(&format!("{ld}\\")) || ls == ld {
        return Err(tr!("l'un des dossiers contient l'autre").into());
    }
    let renamed = if dest.exists() {
        let n = merge_into(src, dest)?;
        std::fs::remove_dir(src).map_err(|e| tr!("{chemin} n'a pas pu être vidé : {e}", chemin = src.display(), e = e))?;
        n
    } else {
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::rename(src, dest).map_err(|e| tr!("déplacement impossible (un fichier est ouvert ?) : {e}", e = e))?;
        0
    };
    if let Err(e) = junction(src, dest) {
        // Rien n'est perdu : tout est dans `dest`. Sans fusion, on remet le dossier à sa place.
        if renamed == 0 && !src.exists() && std::fs::rename(dest, src).is_ok() {
            return Err(tr!("{e} : dossier remis à sa place", e = e));
        }
        return Err(tr!("{e} : les fichiers sont dans {chemin}", e = e, chemin = dest.display()));
    }
    Ok(renamed)
}

/// Demande ce fichier avant les autres.
pub fn prioritize(api: &Api, folder: &str, rel: &str) -> Result<(), String> {
    api.call("POST", &format!("/rest/db/prio?folder={}&file={}", enc(folder), enc(rel)), None, Duration::from_secs(10)).map(|_| ())
}

/// Arrête la synchro d'un dossier (les fichiers restent sur le disque).
pub fn remove_folder(api: &Api, id: &str) -> Result<(), String> {
    api.call("DELETE", &format!("/rest/config/folders/{}", enc(id)), None, Duration::from_secs(10)).map(|_| ())
}

fn add_device(api: &Api, id: &str, name: &str, addresses: &[String]) -> Result<(), String> {
    if api.get(&format!("/rest/config/devices/{}", enc(id))).is_ok() {
        return Ok(());
    }
    let mut d = api.get("/rest/config/defaults/device")?;
    d["deviceID"] = json!(id);
    d["name"] = json!(name);
    d["numConnections"] = json!(CONNECTIONS);
    if !addresses.is_empty() {
        d["addresses"] = json!(addresses);
    }
    api.send("POST", "/rest/config/devices", &d).map(|_| ())
}

/// Donne l'accès à un dossier à un appareil (ajouté au besoin).
pub fn share(api: &Api, folder: &str, device: &str, name: &str) -> Result<(), String> {
    add_device(api, device, name, &[])?;
    let path = format!("/rest/config/folders/{}", enc(folder));
    let mut f = api.get(&path)?;
    let devs = f["devices"].as_array_mut().ok_or(tr!("dossier inconnu"))?;
    if !devs.iter().any(|d| d["deviceID"] == device) {
        devs.push(json!({"deviceID": device}));
    }
    api.send("PUT", &path, &f).map(|_| ())
}

/// Retire l'accès d'un appareil à un dossier ; l'appareil est oublié s'il ne partage plus rien.
pub fn revoke(api: &Api, folder: &str, device: &str) -> Result<(), String> {
    let path = format!("/rest/config/folders/{}", enc(folder));
    let mut f = api.get(&path)?;
    if let Some(devs) = f["devices"].as_array_mut() {
        devs.retain(|d| d["deviceID"] != device);
    }
    api.send("PUT", &path, &f)?;
    let cfg = api.get("/rest/config")?;
    let used = cfg["folders"].as_array().into_iter().flatten().any(|f| f["devices"].as_array().into_iter().flatten().any(|d| d["deviceID"] == device));
    if !used {
        let _ = api.call("DELETE", &format!("/rest/config/devices/{}", enc(device)), None, Duration::from_secs(10));
    }
    Ok(())
}

/// Ignore une demande de connexion.
pub fn refuse(api: &Api, device: &str) -> Result<(), String> {
    api.call("DELETE", &format!("/rest/cluster/pending/devices?device={}", enc(device)), None, Duration::from_secs(10)).map(|_| ())
}

/// Ignore une demande de dossier d'un appareil déjà relié (elle peut revenir à sa prochaine connexion).
pub fn refuse_folder(api: &Api, folder: &str, device: &str) -> Result<(), String> {
    api.call("DELETE", &format!("/rest/cluster/pending/folders?folder={}&device={}", enc(folder), enc(device)), None, Duration::from_secs(10)).map(|_| ())
}

/// Vérifie et normalise un code d'appareil Syncthing.
pub fn check_device_id(api: &Api, id: &str) -> Result<String, String> {
    let v = api.get(&format!("/rest/svc/deviceid?id={}", enc(id.trim())))?;
    v["id"].as_str().map(String::from).ok_or_else(|| tr!("code d'appareil invalide").into())
}

/// Rejoint un dossier partagé à partir d'une invitation, dans `path`.
pub fn join(api: &Api, inv: &Invite, path: &Path, addresses: &[String]) -> Result<(), String> {
    add_device(api, &inv.d, &inv.n, addresses)?;
    std::fs::create_dir_all(path).map_err(|e| tr!("dossier impossible à créer : {e}", e = e))?;
    if api.get(&format!("/rest/config/folders/{}", enc(&inv.f))).is_ok() {
        return Err(tr!("ce dossier est déjà synchronisé sur ce PC").into());
    }
    create_folder(api, folder_body(api, &inv.f, &inv.l, path, std::slice::from_ref(&inv.d))?, &inv.i)
}

/// Ajoute ou retire un motif d'exclusion (« Ne pas synchroniser »). `rel` : chemin relatif « / ».
pub fn set_ignored(api: &Api, folder: &str, rel: &str, ignored: bool) -> Result<(), String> {
    let q = format!("/rest/db/ignores?folder={}", enc(folder));
    let v = api.get(&q)?;
    let mut lines: Vec<String> = v["ignore"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
    let pat = ignore_pattern(rel);
    lines.retain(|l| !l.eq_ignore_ascii_case(&pat));
    if ignored {
        // En tête (après les commentaires) : la 1re règle qui correspond gagne, même en mode dépôt.
        let at = lines.iter().take_while(|l| l.starts_with("//")).count();
        lines.insert(at, pat);
    }
    api.send("POST", &q, &json!({ "ignore": lines })).map(|_| ())
}

/// Motif `.stignore` d'un chemin relatif : ancré à la racine, caractères spéciaux échappés.
pub fn ignore_pattern(rel: &str) -> String {
    let mut s = String::from("/");
    for c in rel.trim_matches('/').chars() {
        if "*?[]{}".contains(c) {
            s.push('\\');
        }
        s.push(c);
    }
    s
}

/// Auteur et date de la dernière version connue d'un fichier.
pub fn file_author(api: &Api, folder: &str, rel: &str) -> Result<(String, String), String> {
    let v = api.get(&format!("/rest/db/file?folder={}&file={}", enc(folder), enc(rel)))?;
    let g = &v["global"];
    Ok((g["modifiedBy"].as_str().unwrap_or("").to_string(), g["modified"].as_str().unwrap_or("").to_string()))
}

// ---------- Invitations ----------

/// Contenu d'une invitation : appareil qui invite, dossier, date d'expiration.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Invite {
    /// Code de l'appareil qui invite.
    pub d: String,
    /// Son nom.
    pub n: String,
    /// Identifiant du dossier.
    pub f: String,
    /// Nom du dossier.
    pub l: String,
    /// Expiration (secondes Unix).
    pub e: i64,
    /// Règles d'exclusion du dossier (mode dépôt), reprises à l'identique chez l'invité.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub i: Vec<String>,
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn b64(data: &[u8]) -> String {
    let mut s = String::new();
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..=c.len() {
            s.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    s
}

fn unb64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for b in s.bytes() {
        acc = acc << 6 | B64.iter().position(|&x| x == b)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

impl Invite {
    pub fn encode(&self) -> String {
        format!("{INVITE_PREFIX}{}", b64(serde_json::to_string(self).unwrap_or_default().as_bytes()))
    }
    /// Lit un code, même collé au milieu d'un message.
    pub fn decode(text: &str) -> Result<Invite, String> {
        let i = text.find(INVITE_PREFIX).ok_or(tr!("ce n'est pas un code d'invitation de l'explorateur"))?;
        let body: String = text[i + INVITE_PREFIX.len()..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
        let inv: Invite = unb64(&body).and_then(|b| serde_json::from_slice(&b).ok()).ok_or(tr!("code d'invitation abîmé (copié en entier ?)"))?;
        if inv.e < now() {
            return Err(tr!("cette invitation a expiré : demande-en une nouvelle").into());
        }
        Ok(inv)
    }
}

/// Invitation ouverte, gardée dans les réglages pour accepter celui qui l'utilise.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct OpenInvite {
    pub folder: String,
    pub label: String,
    pub expires: i64,
}

// ---------- Versions (« remonter le temps ») ----------

#[derive(Clone, Debug, PartialEq)]
pub struct Version {
    /// Moment où cette version a été remplacée.
    pub version_time: String,
    /// Date de modification du contenu gardé.
    pub mod_time: String,
    pub size: u64,
}

pub type Versions = HashMap<String, Vec<Version>>;

pub fn versions(api: &Api, folder: &str) -> Result<Versions, String> {
    let v = api.get(&format!("/rest/folder/versions?folder={}", enc(folder)))?;
    let mut out = Versions::new();
    for (file, list) in v.as_object().into_iter().flatten() {
        let vs = list
            .as_array()
            .into_iter()
            .flatten()
            .map(|x| Version {
                version_time: x["versionTime"].as_str().unwrap_or("").to_string(),
                mod_time: x["modTime"].as_str().unwrap_or("").to_string(),
                size: x["size"].as_u64().unwrap_or(0),
            })
            .collect();
        out.insert(file.clone(), vs);
    }
    Ok(out)
}

pub fn ts(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|d| d.timestamp())
}

/// Fichiers à remettre pour retrouver le dossier tel qu'il était à `t` : pour chaque fichier modifié
/// ou supprimé depuis, la version remplacée en premier après `t`, si son contenu existait déjà à `t`.
/// Les fichiers créés après `t` ne sont pas touchés (on ne perd jamais rien).
pub fn plan_restore(vs: &Versions, t: i64) -> Vec<(String, Version)> {
    let mut out: Vec<(String, Version)> = vs
        .iter()
        .filter_map(|(f, list)| {
            let v = list.iter().filter(|v| ts(&v.version_time).is_some_and(|x| x > t)).min_by_key(|v| ts(&v.version_time))?;
            ts(&v.mod_time).is_some_and(|m| m <= t).then(|| (f.clone(), v.clone()))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Remet ces versions (Syncthing garde d'abord la version actuelle). Renvoie les erreurs par fichier.
pub fn restore(api: &Api, folder: &str, files: &[(String, Version)]) -> Result<Vec<String>, String> {
    let body: serde_json::Map<String, Value> = files.iter().map(|(f, v)| (f.clone(), json!(v.version_time))).collect();
    let r = api.send("POST", &format!("/rest/folder/versions?folder={}", enc(folder)), &Value::Object(body))?;
    Ok(r.as_object().into_iter().flatten().map(|(f, e)| tr!("{chemin} : {e}", chemin = f, e = e.as_str().unwrap_or(tr!("erreur")))).collect())
}

// ---------- Conflits ----------

#[derive(Clone, Debug, PartialEq)]
pub struct Conflict {
    /// Copie créée par Syncthing (`nom.sync-conflict-AAAAMMJJ-HHMMSS-APPAREIL.ext`).
    pub copy: PathBuf,
    /// Fichier d'origine.
    pub original: PathBuf,
    /// Code court de l'appareil dont vient la copie.
    pub device: String,
    /// « 2026-12-03 14:15 ».
    pub when: String,
}

/// Reconnaît une copie de conflit et retrouve son original.
pub fn parse_conflict(p: &Path) -> Option<Conflict> {
    let name = p.file_name()?.to_string_lossy().into_owned();
    let i = name.find(".sync-conflict-")?;
    let rest = &name[i + ".sync-conflict-".len()..];
    let (date, rest) = rest.split_at_checked(8)?;
    let rest = rest.strip_prefix('-')?;
    let (time, rest) = rest.split_at_checked(6)?;
    let rest = rest.strip_prefix('-')?;
    let (device, ext) = match rest.find('.') {
        Some(j) => (&rest[..j], &rest[j..]),
        None => (rest, ""),
    };
    if !date.bytes().chain(time.bytes()).all(|b| b.is_ascii_digit()) || device.is_empty() {
        return None;
    }
    Some(Conflict {
        copy: p.to_path_buf(),
        original: p.with_file_name(format!("{}{ext}", &name[..i])),
        device: device.to_string(),
        when: format!("{}-{}-{} {}:{}", &date[..4], &date[4..6], &date[6..], &time[..2], &time[2..4]),
    })
}

/// Cherche les copies de conflit d'un dossier (200 000 entrées au plus ; `.stversions` ignoré).
pub fn find_conflicts(root: &Path) -> Vec<Conflict> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    let mut seen = 0usize;
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > 200_000 {
                return out;
            }
            let Ok(ft) = e.file_type() else { continue };
            let p = e.path();
            if ft.is_dir() {
                if e.file_name() != ".stversions" {
                    stack.push(p);
                }
            } else if let Some(c) = parse_conflict(&p) {
                out.push(c);
            }
        }
    }
    out.sort_by(|a, b| a.copy.cmp(&b.copy));
    out
}

/// Règle un conflit : `keep_copy` = garder la version de l'autre PC (l'actuelle part à la corbeille),
/// sinon garder l'actuelle (la copie part à la corbeille). `both` : la copie est renommée
/// « nom (de APPAREIL).ext » et tout est gardé.
pub fn resolve(c: &Conflict, choice: Resolve, device_name: &str) -> Result<(), String> {
    match choice {
        Resolve::KeepMine => crate::corbeille::jeter(std::slice::from_ref(&c.copy)),
        Resolve::KeepTheirs => {
            if c.original.exists() {
                crate::corbeille::jeter(std::slice::from_ref(&c.original))?;
            }
            std::fs::rename(&c.copy, &c.original).map_err(|e| e.to_string())
        }
        Resolve::KeepBoth => {
            let stem = c.original.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let ext = c.original.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
            let clean: String = device_name.chars().filter(|c| !r#"\/:*?"<>|"#.contains(*c)).collect();
            // (nom montré à l'utilisateur : dans sa langue)
            let mut target = c.original.with_file_name(tr!("{stem} (de {appareil}){ext}", stem = stem, appareil = clean, ext = ext));
            let mut n = 2;
            while target.exists() {
                target = c.original.with_file_name(tr!("{stem} (de {appareil}) {n}{ext}", stem = stem, appareil = clean, n = n, ext = ext));
                n += 1;
            }
            std::fs::rename(&c.copy, &target).map_err(|e| e.to_string())
        }
    }
}

/// Un côté d'un conflit, lu sur un thread : taille, date, début du texte (fichiers texte < 2 Mo).
#[derive(Clone, Debug, Default)]
pub struct Side {
    pub size: u64,
    pub modified: Option<std::time::SystemTime>,
    pub text: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ConflictInfo {
    pub c: Conflict,
    pub mine: Side,
    pub theirs: Side,
}

fn side(p: &Path) -> Side {
    let Ok(m) = std::fs::metadata(p) else { return Side::default() };
    let text = (m.len() < 2 * 1024 * 1024)
        .then(|| std::fs::File::open(p).ok())
        .flatten()
        .and_then(|f| {
            let mut buf = Vec::new();
            f.take(3000).read_to_end(&mut buf).ok()?;
            if buf.contains(&0) {
                return None;
            }
            Some(String::from_utf8_lossy(&buf).into_owned())
        });
    Side { size: m.len(), modified: m.modified().ok(), text }
}

/// Conflits d'un dossier avec les deux côtés (à appeler sur un thread).
pub fn conflict_infos(root: &Path) -> Vec<ConflictInfo> {
    find_conflicts(root).into_iter().map(|c| ConflictInfo { mine: side(&c.original), theirs: side(&c.copy), c }).collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Resolve {
    KeepMine,
    KeepTheirs,
    KeepBoth,
}

// ---------- Fil de suivi ----------

pub enum Msg {
    /// Nouvel état.
    Snap(Box<Snapshot>),
    /// Syncthing injoignable.
    Down(String),
    /// Résultat d'une action, pour un toast (message, erreur ?).
    Done(String, bool),
    /// Synchro prête (après installation et démarrage).
    Ready,
    /// Auteur d'un fichier (chemin, « Bob-PC · 3 déc. 14:15 »).
    Author(PathBuf, String),
    Versions(String, Result<Versions, String>),
    Conflicts(String, Vec<ConflictInfo>),
    RepoItems(PathBuf, Result<Vec<RepoItem>, String>),
    /// Fichiers reçus d'un autre PC : (nombre, octets, appareil, exemple de nom).
    Arrived(usize, u64, String, String),
}

/// Suivi de Syncthing sur un thread : relit l'état à chaque événement (attente longue, 0 % CPU au
/// repos) et l'envoie à l'interface.
pub struct Hub {
    pub tx: Sender<Msg>,
    pub rx: Receiver<Msg>,
    stop: Arc<AtomicBool>,
    pub dir: PathBuf,
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

const EVENTS: &str = "StateChanged,FolderSummary,FolderCompletion,FolderErrors,DeviceConnected,DeviceDisconnected,DevicePaused,DeviceResumed,PendingDevicesChanged,PendingFoldersChanged,ClusterConfigReceived,ConfigSaved,LocalIndexUpdated,RemoteIndexUpdated,ItemFinished";

impl Hub {
    /// Démarre Syncthing si besoin (installation comprise) puis le suit.
    pub fn start(dir: PathBuf, net: Net, ctx: egui::Context) -> Hub {
        let (tx, rx) = unbounded();
        let stop = Arc::new(AtomicBool::new(false));
        let (t2, s2, d2) = (tx.clone(), stop.clone(), dir.clone());
        std::thread::spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| watch(&d2, net, &t2, &s2, &ctx)));
            if r.is_err() {
                let _ = t2.send(Msg::Down(tr!("le suivi de la synchro s'est arrêté").into()));
            }
        });
        Hub { tx, rx, stop, dir }
    }

    /// Pour une fenêtre de plus : mêmes actions, sans second suivi (la première s'en charge et
    /// donne son état, voir `App::suivre_synchro`).
    pub fn passif(&self) -> Hub {
        let (tx, rx) = unbounded();
        Hub { tx, rx, stop: Default::default(), dir: self.dir.clone() }
    }

    pub fn api(&self) -> Option<Api> {
        api_in(&home_in(&self.dir))
    }

    /// Lance une action sur un thread ; son résultat revient en toast.
    pub fn run(&self, ctx: &egui::Context, f: impl FnOnce(&Api) -> Result<String, String> + Send + 'static) {
        let (tx, ctx, api) = (self.tx.clone(), ctx.clone(), self.api());
        std::thread::spawn(move || {
            let msg = match api {
                Some(api) => match f(&api) {
                    Ok(m) => Msg::Done(m, false),
                    Err(e) => Msg::Done(e, true),
                },
                None => Msg::Done(tr!("la synchro n'est pas prête").into(), true),
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    /// Comme `run`, mais le résultat est un message choisi par l'appelant.
    pub fn ask(&self, ctx: &egui::Context, f: impl FnOnce(&Api) -> Option<Msg> + Send + 'static) {
        let (tx, ctx, api) = (self.tx.clone(), ctx.clone(), self.api());
        std::thread::spawn(move || {
            if let Some(m) = api.and_then(|a| f(&a)) {
                let _ = tx.send(m);
                ctx.request_repaint();
            }
        });
    }
}

/// Seuil au-delà duquel des arrivées sont signalées.
pub const ARRIVAL_MIN_BYTES: u64 = 10 * 1024 * 1024;

fn arrivals(api: &Api, folders: &HashMap<String, PathBuf>, got: &[(String, String)]) -> Option<Msg> {
    let mut bytes = 0u64;
    let mut biggest = (0u64, String::new(), String::new(), String::new());
    for (f, item) in got {
        let Some(root) = folders.get(f) else { continue };
        let n = std::fs::metadata(root.join(item.replace('/', "\\"))).map(|m| m.len()).unwrap_or(0);
        bytes += n;
        if n >= biggest.0 {
            biggest = (n, f.clone(), item.clone(), String::new());
        }
    }
    if bytes < ARRIVAL_MIN_BYTES {
        return None;
    }
    let by = file_author(api, &biggest.1, &biggest.2).map(|a| a.0).unwrap_or_default();
    let name = biggest.2.rsplit(['/', '\\']).next().unwrap_or("").to_string();
    Some(Msg::Arrived(got.len(), bytes, by, name))
}

fn watch(dir: &Path, net: Net, tx: &Sender<Msg>, stop: &AtomicBool, ctx: &egui::Context) {
    let send = |m: Msg| {
        let _ = tx.send(m);
        ctx.request_repaint();
    };
    let mut api = match ensure_running(dir, net) {
        Ok(a) => a,
        Err(e) => {
            send(Msg::Down(e));
            return;
        }
    };
    let _ = tune(&api);
    send(Msg::Ready);
    let mut since = 0u64;
    let mut fails = 0u32;
    let mut suivi = Suivi::default();
    while !stop.load(Ordering::Relaxed) {
        let debut = Instant::now();
        let folders: HashMap<String, PathBuf> = match snapshot_suivi(&api, &mut suivi) {
            Ok(s) => {
                fails = 0;
                let f = s.folders.iter().map(|f| (f.id.clone(), f.path.clone())).collect();
                send(Msg::Snap(Box::new(s)));
                f
            }
            Err(e) => {
                fails += 1;
                send(Msg::Down(e));
                std::thread::sleep(Duration::from_secs(if fails < 3 { 2 } else { 10 }));
                // Arrêté entre-temps (fermé, plantage hors du moniteur) : on le relance.
                if fails.is_multiple_of(3) {
                    if let Ok(a) = ensure_running(dir, net) {
                        api = a;
                    }
                }
                continue;
            }
        };
        // Attente longue du prochain événement utile (55 s au plus), puis petite pause pour grouper.
        // (au plus un cinquième du temps à relire l'état, même pendant un gros envoi)
        let pause = (debut.elapsed() * 4).clamp(Duration::from_millis(300), Duration::from_secs(3));
        let path = format!("/rest/events?since={since}&timeout={}&events={EVENTS}", if suivi.a_relire { 5 } else { 55 });
        match api.call("GET", &path, None, Duration::from_secs(70)) {
            Ok(v) => {
                let first = since == 0;
                let mut got: Vec<(String, String)> = Vec::new();
                for e in v.as_array().into_iter().flatten() {
                    since = since.max(e["id"].as_u64().unwrap_or(0));
                    // Fichier reçu (le puller n'émet ItemFinished que pour ce qui vient d'ailleurs).
                    let d = &e["data"];
                    if e["type"] == "ItemFinished" && d["error"].is_null() && d["action"] == "update" && d["type"] == "file" {
                        got.push((d["folder"].as_str().unwrap_or("").into(), d["item"].as_str().unwrap_or("").into()));
                    }
                }
                // (au 1er appel, l'API rend l'historique : ce n'est pas une arrivée)
                if !first && !got.is_empty() {
                    if let Some(m) = arrivals(&api, &folders, &got) {
                        send(m);
                    }
                }
                std::thread::sleep(pause);
            }
            Err(_) => {
                std::thread::sleep(Duration::from_secs(2));
                // (port ou clé changés ? relu seulement ici : le lire gêne Syncthing quand il l'écrit)
                if let Some(a) = api_in(&home_in(dir)) {
                    api = a;
                }
            }
        }
    }
}
