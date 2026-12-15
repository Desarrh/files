//! Envoi de fichiers par lien (façon SwissTransfer). Choix et mesures : `docs/PARTAGE-FAISABILITE.md`.
//!
//! - Les liens sont gardés dans `%LOCALAPPDATA%\Explorateur\partage\liens.json` (écrit par l'interface) ;
//!   les compteurs de téléchargements dans `compteurs.json` (écrit par le serveur seulement).
//! - Il survit à une mise à jour faite depuis Files et tourne alors depuis `Files.exe.old` (le
//!   relancer changerait l'adresse des liens déjà donnés) : le socle laisse ce fichier et prend un
//!   autre nom. Copper, lui, le fermerait : tant qu'un lien marche, le serveur se dit occupé et
//!   Copper remet la mise à jour à plus tard (voir `Share::retient`).
//! - Le serveur est un processus à part, sans fenêtre : `Explorateur.exe --partage`. Il écoute sur
//!   127.0.0.1 seulement (aucune demande du pare-feu) et ouvre un **tunnel Cloudflare rapide**
//!   (`cloudflared`, téléchargé à la demande, connexions sortantes seulement) qui donne une adresse
//!   `https://….trycloudflare.com`. Il survit à la fermeture de l'explorateur, repart à l'ouverture de
//!   session tant qu'il reste des liens valables, puis s'arrête seul.
//! - Ne sert que les fichiers partagés, par numéro (jamais un chemin venu de l'adresse), avec reprise
//!   (`Range`), mot de passe facultatif, expiration.

use serde::{Deserialize, Serialize};
use socle::tr;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::Duration;

const NO_WINDOW: u32 = 0x0800_0000;
const NEW_GROUP: u32 = 0x0000_0200;
/// Réponse de `/sante`, pour reconnaître notre serveur.
const HEALTH: &str = "explorateur-partage";
/// Fichiers listés au plus dans un dossier partagé.
const MAX_FILES: usize = 10_000;

pub fn dir() -> PathBuf {
    socle::paths::cache_dir(crate::app::app_name()).join("partage")
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// Jeton aléatoire (128 bits, alphabet sûr pour une adresse).
pub fn token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::new();
    for i in 0..2u8 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u8(i);
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

// ---------- Liens ----------

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Share {
    pub token: String,
    /// Nom affiché (« 3 fichiers », « rapport.pdf »).
    pub name: String,
    pub paths: Vec<PathBuf>,
    pub created: i64,
    /// Expiration (secondes Unix) ; `None` : jusqu'à ce qu'on l'arrête.
    pub expires: Option<i64>,
    /// SHA-256 de « jeton|mot de passe » ; `None` : pas de mot de passe.
    #[serde(default)]
    pub password: Option<String>,
}

/// 30 jours, comme la plus longue durée proposée.
const RETENUE_MAX: i64 = 30 * 24 * 3600;

impl Share {
    pub fn active(&self) -> bool {
        self.expires.is_none_or(|e| e > now())
    }
    /// Ce lien marche et retient une mise à jour qui changerait son adresse. Un lien sans limite ne
    /// la retient que `RETENUE_MAX` : oublié, il bloquerait Files pour toujours. Un lien dont tous
    /// les fichiers ont disparu n'a plus rien à perdre.
    pub fn retient(&self) -> bool {
        self.active() && (self.expires.is_some() || now() < self.created + RETENUE_MAX) && self.paths.iter().any(|p| p.exists())
    }
    pub fn set_password(&mut self, pw: &str) {
        self.password = (!pw.is_empty()).then(|| sha256_hex(format!("{}|{pw}", self.token).as_bytes()));
    }
    fn check_password(&self, pw: &str) -> bool {
        self.password.as_deref() == Some(sha256_hex(format!("{}|{pw}", self.token).as_bytes()).as_str())
    }
    /// Valeur du témoin qui prouve que le mot de passe a été donné.
    fn cookie(&self) -> String {
        sha256_hex(format!("{}|{}", self.token, self.password.as_deref().unwrap_or("")).as_bytes())
    }
}

fn write_atomic(p: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, p).map_err(|e| e.to_string())
}

pub fn load(dir: &Path) -> Vec<Share> {
    std::fs::read(dir.join("liens.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Enregistre les liens (les expirés sont retirés).
pub fn save(dir: &Path, shares: &[Share]) -> Result<(), String> {
    let keep: Vec<&Share> = shares.iter().filter(|s| s.active()).collect();
    write_atomic(&dir.join("liens.json"), &serde_json::to_vec_pretty(&keep).unwrap_or_default())
}

pub fn counts(dir: &Path) -> HashMap<String, u32> {
    std::fs::read(dir.join("compteurs.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn bump(dir: &Path, token: &str) {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _g = LOCK.lock();
    let mut c = counts(dir);
    *c.entry(token.to_string()).or_default() += 1;
    let _ = write_atomic(&dir.join("compteurs.json"), &serde_json::to_vec(&c).unwrap_or_default());
}

/// État du serveur, écrit par lui : port local et adresse publique du tunnel.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct State {
    pub port: u16,
    pub url: String,
}

pub fn state(dir: &Path) -> State {
    std::fs::read(dir.join("etat.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn set_state(dir: &Path, s: &State) {
    let _ = write_atomic(&dir.join("etat.json"), &serde_json::to_vec(s).unwrap_or_default());
}

/// Fichiers d'un lien : (nom relatif affiché, chemin réel, taille). Les liens et jonctions à
/// l'intérieur d'un dossier sont ignorés (pas de boucle, rien hors du dossier choisi).
pub fn files(share: &Share) -> Vec<(String, PathBuf, u64)> {
    let mut out = Vec::new();
    for p in &share.paths {
        let base = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if p.is_file() {
            out.push((base, p.clone(), std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)));
            continue;
        }
        let mut stack = vec![(p.clone(), base)];
        while let Some((d, rel)) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            let mut ents: Vec<_> = rd.flatten().collect();
            ents.sort_by_key(|e| e.file_name());
            for e in ents {
                if out.len() >= MAX_FILES {
                    return out;
                }
                let Ok(ft) = e.file_type() else { continue };
                let (path, r) = (e.path(), format!("{rel}/{}", e.file_name().to_string_lossy()));
                if ft.is_symlink() || crate::synchro::is_link(&path) {
                    continue;
                }
                if ft.is_dir() {
                    stack.push((path, r));
                } else {
                    let n = e.metadata().map(|m| m.len()).unwrap_or(0);
                    out.push((r, path, n));
                }
            }
        }
    }
    out
}

// ---------- Serveur HTTP ----------

struct Req {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn read_req(s: &mut TcpStream) -> Option<Req> {
    let mut r = BufReader::new(s.try_clone().ok()?);
    let mut line = String::new();
    r.read_line(&mut line).ok()?;
    let mut it = line.split_whitespace();
    let (method, path) = (it.next()?.to_string(), it.next()?.to_string());
    let mut headers = HashMap::new();
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).ok()? == 0 || h.trim().is_empty() {
            break;
        }
        if headers.len() > 64 {
            return None;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let len: usize = headers.get("content-length").and_then(|l| l.parse().ok()).unwrap_or(0).min(4096);
    let mut body = vec![0; len];
    r.read_exact(&mut body).ok()?;
    Some(Req { method, path, headers, body })
}

const SECURITY: &str = "Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; form-action 'self'\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\nX-Robots-Tag: noindex\r\n";

fn respond(s: &mut TcpStream, code: &str, ctype: &str, extra: &str, body: &[u8]) {
    let head = format!("HTTP/1.1 {code}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n{SECURITY}{extra}Connection: close\r\n\r\n", body.len());
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(body);
}

fn esc(t: &str) -> String {
    t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn page(title: &str, inner: &str) -> Vec<u8> {
    format!(
        r#"<!DOCTYPE html><html lang="{lang}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="robots" content="noindex"><title>{t}</title>
<style>body{{margin:0;background:#EFE6D3;color:#2A2620;font:15px "Segoe UI",system-ui,sans-serif}}main{{max-width:640px;margin:48px auto;padding:28px;background:#F5EDDC;border:1px solid #D6C8AA;border-radius:12px}}
h1{{font-size:20px;margin:0 0 4px}}p.m{{color:#625846;margin:0 0 20px}}ul{{list-style:none;padding:0;margin:0}}li{{display:flex;gap:12px;align-items:center;padding:10px 0;border-top:1px solid #D6C8AA}}
li span{{flex:1;word-break:break-all}}li small{{color:#625846}}a.b,button{{background:#2E5E9E;color:#fff;border:0;border-radius:6px;padding:8px 14px;text-decoration:none;font:inherit;cursor:pointer}}
input{{font:inherit;padding:8px;border:1px solid #D6C8AA;border-radius:6px;background:#F7F0E1}}.e{{color:#A83434}}@media(prefers-color-scheme:dark){{body{{background:#0F1B2D;color:#E7ECF4}}main{{background:#13223A;border-color:#243756}}li{{border-color:#243756}}p.m,li small{{color:#9FB0C8}}a.b,button{{background:#6FA8FF;color:#0B1525}}input{{background:#0D182A;color:#E7ECF4;border-color:#243756}}}}</style></head>
<body><main>{inner}</main></body></html>"#,
        t = esc(title),
        lang = socle::i18n::current()
    )
    .into_bytes()
}

fn gone(s: &mut TcpStream) {
    let body = format!(
        "<h1>{}</h1><p class=\"m\">{}</p>",
        tr!("Ce lien n’existe plus"),
        tr!("Il a expiré ou a été arrêté. Demande un nouveau lien à la personne qui te l’a envoyé.")
    );
    respond(s, "404 Not Found", "text/html; charset=utf-8", "", &page(tr!("Lien expiré"), &body));
}

fn has_cookie(req: &Req, sh: &Share) -> bool {
    let want = format!("p{}={}", &sh.token[..8], sh.cookie());
    req.headers.get("cookie").is_some_and(|c| c.split(';').any(|kv| kv.trim() == want))
}

fn form_value(body: &[u8], key: &str) -> String {
    let s = String::from_utf8_lossy(body);
    let raw = s.split('&').find_map(|kv| kv.strip_prefix(&format!("{key}="))).unwrap_or("");
    let bytes = raw.replace('+', " ").into_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&String::from_utf8_lossy(&bytes[i + 1..i + 3]), 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `Range: bytes=a-b` → (début, fin incluse), bornés à la taille.
pub fn parse_range(h: &str, size: u64) -> Option<(u64, u64)> {
    let r = h.trim().strip_prefix("bytes=")?;
    let (a, b) = r.split_once('-')?;
    if a.is_empty() {
        // derniers N octets
        let n: u64 = b.parse().ok()?;
        return (n > 0 && size > 0).then(|| (size.saturating_sub(n), size - 1));
    }
    let start: u64 = a.parse().ok()?;
    let end = if b.is_empty() { size.saturating_sub(1) } else { b.parse::<u64>().ok()?.min(size.saturating_sub(1)) };
    (start <= end && start < size).then_some((start, end))
}

/// En-tête `Content-Disposition` avec un nom de fichier sûr (repli ASCII + UTF-8).
pub fn disposition(name: &str) -> String {
    let ascii: String = name.chars().map(|c| if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' { c } else { '_' }).collect();
    format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{}", crate::synchro::enc(name))
}

/// Traite une connexion. `dir` : dossier des liens et compteurs.
pub fn handle(mut s: TcpStream, dir: &Path) {
    let _ = s.set_read_timeout(Some(Duration::from_secs(20)));
    let Some(req) = read_req(&mut s) else { return };
    if req.path == "/sante" {
        return respond(&mut s, "200 OK", "text/plain", "", HEALTH.as_bytes());
    }
    let parts: Vec<&str> = req.path.split('?').next().unwrap_or("").trim_matches('/').split('/').collect();
    let (Some(&"t"), Some(tok)) = (parts.first(), parts.get(1)) else { return gone(&mut s) };
    let shares = load(dir);
    let Some(sh) = shares.iter().find(|x| x.token == *tok && tok.len() >= 16 && x.active()) else {
        // (un mauvais jeton coûte un peu de temps : deviner au hasard ne sert à rien)
        std::thread::sleep(Duration::from_millis(300));
        return gone(&mut s);
    };
    let base = format!("/t/{}", sh.token);
    // Mot de passe
    if sh.password.is_some() && !has_cookie(&req, sh) {
        let mut err = String::new();
        if req.method == "POST" {
            if sh.check_password(&form_value(&req.body, "mdp")) {
                let c = format!("Set-Cookie: p{}={}; Path={base}; HttpOnly; SameSite=Strict\r\nLocation: {base}\r\n", &sh.token[..8], sh.cookie());
                return respond(&mut s, "303 See Other", "text/plain", &c, b"");
            }
            std::thread::sleep(Duration::from_secs(1));
            err = format!("<p class=\"e\">{}</p>", tr!("Mot de passe incorrect."));
        }
        let body = format!(
            "<h1>{}</h1><p class=\"m\">{}</p>{err}<form method=\"post\" action=\"{base}\"><input type=\"password\" name=\"mdp\" autofocus> <button>{}</button></form>",
            esc(&sh.name),
            tr!("Ce lien est protégé par un mot de passe."),
            tr!("Ouvrir")
        );
        return respond(&mut s, if err.is_empty() { "200 OK" } else { "403 Forbidden" }, "text/html; charset=utf-8", "", &page(&sh.name, &body));
    }
    let list = files(sh);
    match parts.get(2) {
        None => {
            let total: u64 = list.iter().map(|f| f.2).sum();
            let until = match sh.expires {
                // (format de date chrono : « 10/12 à 15:30 », en anglais « Dec 10 at 3:30 PM »)
                Some(e) => chrono::DateTime::from_timestamp(e, 0).map(|d| d.with_timezone(&chrono::Local).format(tr!("jusqu’au %d/%m à %H:%M")).to_string()).unwrap_or_default(),
                None => tr!("sans limite de durée").into(),
            };
            let download = tr!("Télécharger");
            let mut items = String::new();
            for (i, (name, _, size)) in list.iter().enumerate() {
                items.push_str(&format!("<li><span>{}<br><small>{}</small></span><a class=\"b\" href=\"{base}/f/{i}\">{download}</a></li>", esc(name), crate::fsx::human_size(*size)));
            }
            // (« fichier(s) » des deux côtés en français : le texte attendu par le test du serveur)
            let size = crate::fsx::human_size(total);
            let summary = tr!("{n} fichier(s), {taille} · lien valable {fin}|{n} fichier(s), {taille} · lien valable {fin}", n = list.len(), taille = size, fin = until);
            let body = format!("<h1>{}</h1><p class=\"m\">{summary}</p><ul>{items}</ul>", esc(&sh.name));
            respond(&mut s, "200 OK", "text/html; charset=utf-8", "", &page(&sh.name, &body));
        }
        Some(&"f") => {
            let Some((name, path, _)) = parts.get(3).and_then(|i| i.parse::<usize>().ok()).and_then(|i| list.get(i)) else { return gone(&mut s) };
            let Ok(mut f) = std::fs::File::open(path) else { return gone(&mut s) };
            let size = f.metadata().map(|m| m.len()).unwrap_or(0);
            let file_name = name.rsplit('/').next().unwrap_or(name);
            let (code, start, end) = match req.headers.get("range") {
                Some(h) => match parse_range(h, size) {
                    Some((a, b)) => ("206 Partial Content", a, b),
                    None => return respond(&mut s, "416 Range Not Satisfiable", "text/plain", &format!("Content-Range: bytes */{size}\r\n"), b""),
                },
                None => ("200 OK", 0, size.saturating_sub(1)),
            };
            let len = if size == 0 { 0 } else { end - start + 1 };
            if start == 0 {
                bump(dir, &sh.token);
            }
            let range = if code.starts_with("206") { format!("Content-Range: bytes {start}-{end}/{size}\r\n") } else { String::new() };
            let head = format!(
                "HTTP/1.1 {code}\r\nContent-Type: application/octet-stream\r\nContent-Length: {len}\r\nAccept-Ranges: bytes\r\nContent-Disposition: {}\r\n{range}{SECURITY}Connection: close\r\n\r\n",
                disposition(file_name)
            );
            if s.write_all(head.as_bytes()).is_err() || f.seek(SeekFrom::Start(start)).is_err() {
                return;
            }
            let _ = s.set_write_timeout(Some(Duration::from_secs(60)));
            let _occupe = crate::occupe::Occupe::nouveau();
            let _ = std::io::copy(&mut f.take(len), &mut s);
        }
        _ => gone(&mut s),
    }
}

/// Accepte les connexions (un thread par téléchargement).
pub fn serve(listener: TcpListener, dir: PathBuf) {
    for s in listener.incoming().flatten() {
        let d = dir.clone();
        std::thread::spawn(move || {
            let keep = s.try_clone();
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handle(s, &d)));
            // Fermeture propre : sans elle, Windows peut couper la connexion (RST) avant que le
            // client ait tout lu.
            if let Ok(mut k) = keep {
                let _ = k.shutdown(std::net::Shutdown::Write);
                let _ = k.set_read_timeout(Some(Duration::from_millis(500)));
                let mut sink = [0u8; 4096];
                while matches!(k.read(&mut sink), Ok(n) if n > 0) {}
            }
        });
    }
}

pub fn is_up(port: u16) -> bool {
    let Ok(mut s) = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(500)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = s.write_all(b"GET /sante HTTP/1.0\r\n\r\n");
    let mut buf = String::new();
    let _ = s.read_to_string(&mut buf);
    buf.ends_with(HEALTH)
}

// ---------- Tunnel Cloudflare ----------

pub fn cloudflared_in(dir: &Path) -> PathBuf {
    dir.join("cloudflared.exe")
}

/// Télécharge `cloudflared.exe` depuis les releases GitHub officielles (SHA-256 vérifié).
pub fn install_cloudflared(dir: &Path) -> Result<(), String> {
    let exe = cloudflared_in(dir);
    if exe.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let curl = || {
        let mut c = std::process::Command::new(root.join("System32").join("curl.exe"));
        c.args(["--proto", "=https", "--proto-redir", "=https", "-sL", "-H", "User-Agent: explorateur-partage"]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(NO_WINDOW);
        }
        c
    };
    let out = curl().args(["--max-time", "20", "--", "https://api.github.com/repos/cloudflare/cloudflared/releases/latest"]).output().map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|_| tr!("pas de connexion à GitHub").to_string())?;
    let (url, sha) = parse_cloudflared_release(&v)?;
    let tmp = dir.join("cloudflared.exe.tmp");
    let st = curl().args(["--fail", "--max-time", "900", "-o"]).arg(&tmp).arg("--").arg(&url).status().map_err(|e| e.to_string())?;
    let got = std::fs::read(&tmp).map(|b| sha256_hex(&b)).unwrap_or_default();
    if !st.success() || got != sha {
        let _ = std::fs::remove_file(&tmp);
        return Err(tr!("téléchargement du tunnel refusé (empreinte SHA-256 différente ou coupure)").into());
    }
    std::fs::rename(&tmp, &exe).map_err(|e| e.to_string())
}

/// (adresse, sha256) de `cloudflared-windows-amd64.exe` dans la réponse de l'API GitHub.
pub fn parse_cloudflared_release(v: &serde_json::Value) -> Result<(String, String), String> {
    let a = v["assets"].as_array().and_then(|a| a.iter().find(|a| a["name"] == "cloudflared-windows-amd64.exe")).ok_or(tr!("pas de version Windows du tunnel"))?;
    let url = a["browser_download_url"].as_str().unwrap_or("").to_string();
    if !url.starts_with("https://github.com/cloudflare/cloudflared/") {
        return Err(tr!("adresse refusée : {url}", url = url));
    }
    let sha = a["digest"]
        .as_str()
        .and_then(|d| d.strip_prefix("sha256:"))
        .filter(|h| h.len() == 64)
        .ok_or(tr!("version sans empreinte SHA-256 : refusée"))?
        .to_ascii_lowercase();
    Ok((url, sha))
}

/// Adresse publique annoncée par cloudflared dans son journal.
pub fn find_tunnel_url(line: &str) -> Option<String> {
    let i = line.find("https://")?;
    let u: String = line[i..].chars().take_while(|c| c.is_ascii_alphanumeric() || ".-:/".contains(*c)).collect();
    (u.ends_with(".trycloudflare.com") && !u.contains("api.trycloudflare")).then_some(u)
}

/// Lance le tunnel vers `port` ; renvoie le processus et son adresse publique (≤ 40 s).
pub fn start_tunnel(dir: &Path, port: u16) -> Result<(std::process::Child, String), String> {
    let mut c = std::process::Command::new(cloudflared_in(dir));
    c.args(["tunnel", "--no-autoupdate", "--url"]).arg(format!("http://127.0.0.1:{port}"));
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(NO_WINDOW);
    }
    let mut child = c.spawn().map_err(|e| tr!("tunnel impossible : {e}", e = e))?;
    let err = child.stderr.take().ok_or(tr!("tunnel muet"))?;
    let (tx, rx) = crossbeam_channel::bounded(1);
    std::thread::spawn(move || {
        // On lit tout le journal (sinon le tuyau se remplit et bloque cloudflared).
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            if let Some(u) = find_tunnel_url(&line) {
                let _ = tx.try_send(u);
            }
        }
    });
    let debut = std::time::Instant::now();
    let url = loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Err(crossbeam_channel::RecvTimeoutError::Timeout) if debut.elapsed() < Duration::from_secs(40) && !ARRET.load(SeqCst) => {}
            r => break r,
        }
    };
    match url {
        Ok(u) => Ok((child, u)),
        Err(_) => {
            let _ = child.kill();
            Err(tr!("le tunnel n'a pas donné d'adresse (connexion ?)").into())
        }
    }
}

// ---------- Processus de fond ----------

/// Copper demande la fermeture du serveur de fond.
static ARRET: AtomicBool = AtomicBool::new(false);

const RUN_NAME: &str = "Explorateur partage";

fn set_autostart(on: bool) {
    let Ok(exe) = std::env::current_exe() else { return };
    use crate::winx::default_explorer as reg;
    if on && !reg::is_dev_build(&exe) {
        reg::set(crate::synchro::RUN_KEY, Some(RUN_NAME), &format!("\"{}\" --partage", exe.display()));
    } else if !on {
        reg::delete_value(crate::synchro::RUN_KEY, Some(RUN_NAME));
    }
}

/// Démarre le serveur de fond s'il ne tourne pas (sans fenêtre). Renvoie son port.
pub fn ensure_server(dir: &Path) -> Result<u16, String> {
    let st = state(dir);
    if st.port != 0 && is_up(st.port) {
        return Ok(st.port);
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut c = std::process::Command::new(exe);
    c.arg("--partage").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    if socle::testmode::enabled() {
        c.env("SOCLE_TEST", "1");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(NO_WINDOW | NEW_GROUP);
    }
    c.spawn().map_err(|e| e.to_string())?;
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(250));
        let st = state(dir);
        if st.port != 0 && is_up(st.port) {
            return Ok(st.port);
        }
    }
    Err(tr!("le serveur de partage ne démarre pas").into())
}

/// Attend l'adresse publique du tunnel (≤ 60 s).
pub fn wait_url(dir: &Path) -> Result<String, String> {
    for _ in 0..120 {
        let st = state(dir);
        if !st.url.is_empty() {
            return Ok(st.url);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err(tr!("le tunnel ne répond pas (connexion Internet ?)").into())
}

/// Se dit occupé tant qu'un lien marche (`tunnel` : l'adresse publique répond ; sans elle, il n'y a
/// aucune adresse à préserver), et se libère dès qu'il n'y en a plus.
pub fn retenir(dir: &Path, tunnel: bool, occupe: &mut Option<crate::occupe::Occupe>) {
    let garde = tunnel && load(dir).iter().any(Share::retient);
    if garde != occupe.is_some() {
        *occupe = garde.then(crate::occupe::Occupe::nouveau);
    }
}

/// Copper demande la fermeture. Faux : refusée, un lien marche ou un envoi vient de commencer.
pub fn demander_arret() -> bool {
    let accepte = !crate::occupe::en_cours();
    if accepte {
        ARRET.store(true, SeqCst);
    }
    accepte
}

/// `Explorateur.exe --partage` : sert les liens tant qu'il en reste de valables, puis s'arrête.
pub fn run_background() {
    let boucle = std::thread::current();
    socle::copper::ecouter(move || {
        if !demander_arret() {
            return; // Copper remet sa mise à jour à plus tard
        }
        boucle.unpark();
        // La boucle ferme le tunnel et sort. Seul le téléchargement du tunnel peut la retenir (il
        // reprendra au prochain lancement).
        std::thread::sleep(Duration::from_secs(10));
        std::process::exit(0);
    });
    let dir = dir();
    if load(&dir).iter().all(|s| !s.active()) {
        set_autostart(false);
        return;
    }
    // Pages et messages dans la langue de l'app (relue à chaque tour de boucle : suit un changement).
    socle::i18n::init(&[("en", include_str!("../lang/en.txt"))], &crate::app::Settings::load().langue);
    let mut st = state(&dir);
    let listener = TcpListener::bind(("127.0.0.1", st.port)).or_else(|_| TcpListener::bind(("127.0.0.1", 0)));
    let Ok(listener) = listener else { return };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    if st.port != port && st.port != 0 && is_up(st.port) {
        return; // un autre serveur tourne déjà
    }
    st = State { port, url: String::new() };
    set_state(&dir, &st);
    set_autostart(true);
    let d2 = dir.clone();
    std::thread::spawn(move || serve(listener, d2));
    let mut tunnel: Option<std::process::Child> = None;
    let mut occupe = None;
    while !ARRET.load(SeqCst) {
        if load(&dir).iter().all(|s| !s.active()) {
            break;
        }
        socle::i18n::set(&crate::app::Settings::load().langue);
        let alive = tunnel.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)));
        if !alive {
            tunnel = None;
            retenir(&dir, false, &mut occupe);
            st.url.clear();
            set_state(&dir, &st);
            if install_cloudflared(&dir).is_ok() {
                if let Ok((c, u)) = start_tunnel(&dir, port) {
                    st.url = u;
                    set_state(&dir, &st);
                    tunnel = Some(c);
                }
            }
        }
        retenir(&dir, tunnel.is_some(), &mut occupe);
        if !ARRET.load(SeqCst) {
            std::thread::park_timeout(Duration::from_secs(15));
        }
    }
    if let Some(mut c) = tunnel {
        let _ = c.kill(); // notre propre processus enfant
    }
    if ARRET.load(SeqCst) {
        // Relancé juste après par Copper : même port, et toujours au démarrage de Windows.
        set_state(&dir, &State { port, url: String::new() });
        return;
    }
    set_state(&dir, &State::default());
    set_autostart(false);
}
