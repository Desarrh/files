//! Transfert avec un téléphone sur le même Wi-Fi, sans Internet ni relais.
//!
//! - Un petit serveur HTTP écoute sur l'adresse **locale** du PC (jamais 0.0.0.0) et refuse les
//!   connexions qui ne viennent pas du réseau local (adresses privées, lien local, la machine).
//! - L'adresse contient un jeton aléatoire de 256 bits. Au bout de 15 min, plus aucune nouvelle
//!   demande, mais un transfert commencé va au bout ; fermer la fenêtre arrête tout, tout de suite.
//! - Envoi : seuls les éléments choisis sont servis, **par numéro** (jamais un chemin venu de
//!   l'adresse) ; un dossier part en zip fabriqué à la volée (liens et jonctions ignorés), par
//!   morceaux (« chunked ») : coupé en route, le navigateur sait que le téléchargement a échoué.
//! - Réception : les fichiers arrivent dans le dossier choisi, noms nettoyés comme pour le coffre
//!   (`coffre::nom_sur`), jamais d'écrasement (« nom (2).ext »).
//! - Windows demande lui-même, au premier vrai usage, d'autoriser l'app sur le réseau : on ne
//!   touche pas au pare-feu. Les tests écoutent sur 127.0.0.1 (aucune demande).

use socle::tr;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Durée de vie d'un lien.
pub const DUREE: Duration = Duration::from_secs(15 * 60);
/// Connexions servies en même temps, au plus.
const MAX_CONNEXIONS: usize = 8;

/// Ce que le serveur propose.
#[derive(Clone, Debug)]
pub enum Mode {
    /// Éléments choisis (fichiers ou dossiers), servis par numéro.
    Envoi(Vec<PathBuf>),
    /// Dossier où arrivent les fichiers du téléphone.
    Reception(PathBuf),
}

/// Ce qui se passe, pour la fenêtre.
#[derive(Clone, Debug, PartialEq)]
pub enum Evt {
    /// Un élément a été téléchargé en entier (nom affiché).
    Envoye(String),
    /// Un fichier est arrivé (chemin final).
    Recu(PathBuf),
    Erreur(String),
}

pub struct Serveur {
    pub url: String,
    pub fin: Instant,
    stop: Arc<AtomicBool>,
    transferts: Arc<AtomicUsize>,
    pub evts: crossbeam_channel::Receiver<Evt>,
}

impl Serveur {
    /// Un fichier est-il en train de passer ?
    pub fn en_cours(&self) -> bool {
        self.transferts.load(Ordering::SeqCst) > 0
    }
}

impl Drop for Serveur {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// Adresse IPv4 du PC que le téléphone peut joindre : celle d'une carte Wi-Fi ou Ethernet active
/// avec passerelle (une carte VPN ou virtuelle peut porter la route par défaut), de préférence
/// celle de la route par défaut si c'en est une.
pub fn ip_locale() -> Option<Ipv4Addr> {
    choisir_ip(ip_route(), &ips_cartes())
}

fn choisir_ip(route: Option<Ipv4Addr>, cartes: &[Ipv4Addr]) -> Option<Ipv4Addr> {
    match route {
        Some(r) if cartes.contains(&r) => Some(r),
        _ => cartes.first().copied().or(route),
    }
}

/// Adresse de la route par défaut, si elle est privée. Aucun paquet n'est envoyé : « connecter »
/// un socket UDP choisit seulement la route.
fn ip_route() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    s.connect((Ipv4Addr::new(10, 254, 254, 254), 9)).ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if ip.is_private() || ip.is_link_local() => Some(ip),
        _ => None,
    }
}

/// Adresses IPv4 privées des cartes Ethernet (6) et Wi-Fi (71) actives qui ont une passerelle.
fn ips_cartes() -> Vec<Ipv4Addr> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
    let mut taille = 16 * 1024u32;
    let mut buf: Vec<u64> = Vec::new();
    for _ in 0..3 {
        buf = vec![0u64; taille as usize / 8 + 1];
        let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        match unsafe { GetAdaptersAddresses(AF_INET as u32, flags, std::ptr::null(), buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH, &mut taille) } {
            0 => break,
            111 => continue, // ERROR_BUFFER_OVERFLOW : `taille` donne la bonne taille
            _ => return Vec::new(),
        }
    }
    let mut out = Vec::new();
    let mut a = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    while !a.is_null() {
        let c = unsafe { &*a };
        if matches!(c.IfType, 6 | 71) && c.OperStatus == IfOperStatusUp && !c.FirstGatewayAddress.is_null() {
            let mut u = c.FirstUnicastAddress;
            while !u.is_null() {
                let sa = unsafe { (*u).Address.lpSockaddr };
                if !sa.is_null() && unsafe { (*sa).sa_family } == AF_INET {
                    let v = Ipv4Addr::from(u32::from_be(unsafe { (*(sa as *const SOCKADDR_IN)).sin_addr.S_un.S_addr }));
                    if v.is_private() {
                        out.push(v);
                    }
                }
                u = unsafe { (*u).Next };
            }
        }
        a = c.Next;
    }
    out
}

/// Le pair est-il sur le réseau local (ou la machine elle-même) ?
pub fn pair_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_private() || v.is_link_local() || v.is_loopback(),
        IpAddr::V6(v) => v.is_loopback() || v.to_ipv4_mapped().is_some_and(|m| m.is_private() || m.is_link_local() || m.is_loopback()),
    }
}

/// Jeton de 256 bits, base64 adresse (43 caractères).
fn jeton() -> std::io::Result<String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| std::io::Error::other(e.to_string()))?;
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(43);
    let mut acc = 0u32;
    let mut bits = 0;
    for x in b {
        acc = (acc << 8) | x as u32;
        bits += 8;
        while bits >= 6 {
            bits -= 6;
            out.push(A[((acc >> bits) & 63) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(A[((acc << (6 - bits)) & 63) as usize] as char);
    }
    Ok(out)
}

/// Comparaison en temps constant (le jeton ne se devine pas octet par octet).
fn egal(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// Démarre le serveur sur `ip` (adresse locale du PC ; 127.0.0.1 dans les tests).
pub fn demarrer(mode: Mode, ip: Ipv4Addr, ctx: Option<egui::Context>) -> std::io::Result<Serveur> {
    demarrer_pour(mode, ip, ctx, DUREE)
}

fn demarrer_pour(mode: Mode, ip: Ipv4Addr, ctx: Option<egui::Context>, duree: Duration) -> std::io::Result<Serveur> {
    let listener = TcpListener::bind((ip, 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let jeton = jeton()?;
    let url = format!("http://{ip}:{port}/{jeton}/");
    let fin = Instant::now() + duree;
    let stop = Arc::new(AtomicBool::new(false));
    let transferts = Arc::new(AtomicUsize::new(0));
    let (tx, evts) = crossbeam_channel::unbounded();
    let st = Arc::new(Etat { mode, jeton, fin, stop: stop.clone(), tx, ctx, actives: AtomicUsize::new(0), transferts: transferts.clone() });
    std::thread::Builder::new().name("telephone".into()).spawn(move || boucle(listener, st))?;
    Ok(Serveur { url, fin, stop, transferts, evts })
}

struct Etat {
    mode: Mode,
    jeton: String,
    fin: Instant,
    stop: Arc<AtomicBool>,
    tx: crossbeam_channel::Sender<Evt>,
    ctx: Option<egui::Context>,
    actives: AtomicUsize,
    transferts: Arc<AtomicUsize>,
}

impl Etat {
    /// Fenêtre fermée : tout s'arrête.
    fn arrete(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
    /// Plus de nouvelle demande (ce qui a commencé va au bout).
    fn fini(&self) -> bool {
        self.arrete() || Instant::now() >= self.fin
    }
    fn evt(&self, e: Evt) {
        let _ = self.tx.send(e);
        if let Some(c) = &self.ctx {
            c.request_repaint();
        }
    }
}

fn boucle(listener: TcpListener, st: Arc<Etat>) {
    while !st.fini() {
        match listener.accept() {
            Ok((s, peer)) => {
                if !pair_local(peer.ip()) || st.actives.load(Ordering::SeqCst) >= MAX_CONNEXIONS {
                    continue; // (fermée en sortant de portée)
                }
                st.actives.fetch_add(1, Ordering::SeqCst);
                let ok = std::thread::Builder::new().name("telephone-cnx".into()).spawn({
                    let st = st.clone();
                    move || {
                        let _occupe = crate::occupe::Occupe::nouveau();
                        traiter(s, &st);
                        st.actives.fetch_sub(1, Ordering::SeqCst);
                    }
                });
                if ok.is_err() {
                    st.actives.fetch_sub(1, Ordering::SeqCst);
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)), // (rien en attente)
        }
    }
}

// ---------- HTTP ----------

/// Un transfert compté tant qu'il dure.
struct Transfert<'a>(&'a Etat);

impl<'a> Transfert<'a> {
    fn neuf(st: &'a Etat) -> Self {
        st.transferts.fetch_add(1, Ordering::SeqCst);
        Transfert(st)
    }
}

impl Drop for Transfert<'_> {
    fn drop(&mut self) {
        self.0.transferts.fetch_sub(1, Ordering::SeqCst);
        if let Some(c) = &self.0.ctx {
            c.request_repaint();
        }
    }
}

struct Req {
    methode: String,
    /// HTTP/1.1 (sinon, le client ne comprend pas l'envoi par morceaux).
    v11: bool,
    chemin: String,
    longueur: Option<u64>,
}

/// Ligne de requête et en-têtes (16 Kio au plus). Le corps reste dans `r`.
fn lire_entete(r: &mut BufReader<TcpStream>) -> Option<Req> {
    let mut total = 0usize;
    let mut ligne = String::new();
    total += r.by_ref().take(8192).read_line(&mut ligne).ok()?;
    let mut it = ligne.split_whitespace();
    let (methode, chemin) = (it.next()?.to_string(), it.next()?.to_string());
    let v11 = it.next() == Some("HTTP/1.1");
    let mut longueur = None;
    loop {
        let mut h = String::new();
        let n = r.by_ref().take(8192).read_line(&mut h).ok()?;
        total += n;
        if n == 0 || total > 16 * 1024 {
            return None;
        }
        if h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                longueur = Some(v.trim().parse().ok()?);
            } else if k.trim().eq_ignore_ascii_case("transfer-encoding") {
                return None; // (corps « chunked » refusé : une longueur est exigée)
            }
        }
    }
    Some(Req { methode, v11, chemin, longueur })
}

const SECURITE: &str = "X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\nX-Robots-Tag: noindex\r\nX-Frame-Options: DENY\r\n";
const CSP: &str = "Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'; form-action 'none'\r\n";

fn repondre(s: &mut TcpStream, code: &str, ctype: &str, corps: &[u8]) {
    let tete = format!("HTTP/1.1 {code}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n{SECURITE}{CSP}Connection: close\r\n\r\n", corps.len());
    let _ = s.write_all(tete.as_bytes());
    let _ = s.write_all(corps);
}

fn esc(t: &str) -> String {
    t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

fn page(titre: &str, dedans: &str) -> Vec<u8> {
    format!(
        r#"<!DOCTYPE html><html lang="{lang}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="robots" content="noindex"><title>{t}</title>
<style>body{{margin:0;background:#F4F1EA;color:#222;font:17px system-ui,sans-serif}}main{{max-width:560px;margin:0 auto;padding:20px}}h1{{font-size:22px;margin:8px 0 4px}}p{{color:#555;margin:0 0 16px}}
ul{{list-style:none;padding:0;margin:0}}li{{display:flex;gap:12px;align-items:center;padding:12px 0;border-top:1px solid #ddd}}li span{{flex:1;min-width:0;overflow-wrap:anywhere}}small{{color:#666}}
a.b,button,label.b{{display:inline-block;background:#2E5E9E;color:#fff;border:0;border-radius:10px;padding:12px 18px;text-decoration:none;font:inherit;cursor:pointer}}input[type=file]{{display:none}}
.e{{color:#A83434}}.ok{{color:#2E7D32}}progress{{flex:0 0 38%;height:10px}}@media(prefers-color-scheme:dark){{body{{background:#101820;color:#E7ECF4}}p,small{{color:#9FB0C8}}li{{border-color:#2A3A50}}}}</style></head>
<body><main>{dedans}</main></body></html>"#,
        t = esc(titre),
        lang = socle::i18n::current()
    )
    .into_bytes()
}

fn introuvable(s: &mut TcpStream) {
    let c = format!("<h1>{}</h1><p>{}</p>", esc(tr!("Lien expiré")), esc(tr!("Ce lien n’est plus valable. Demande un nouveau code QR sur le PC.")));
    repondre(s, "404 Not Found", "text/html; charset=utf-8", &page(tr!("Lien expiré"), &c));
}

/// Nom affiché d'un élément envoyé (un dossier part en .zip).
fn nom_envoi(p: &Path) -> String {
    let n = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| tr!("disque").to_string());
    if p.is_dir() { format!("{n}.zip") } else { n }
}

fn traiter(s: TcpStream, st: &Etat) {
    let _ = s.set_nonblocking(false); // (Windows : hérité de l'écoute)
    let _ = s.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(30)));
    let Ok(clone) = s.try_clone() else { return };
    let mut r = BufReader::new(clone);
    let mut s = s;
    let Some(req) = lire_entete(&mut r) else { return };
    // /<jeton>/…  (rien d'autre n'existe)
    let chemin = req.chemin.split('#').next().unwrap_or("");
    let (avant, requete) = chemin.split_once('?').unwrap_or((chemin, ""));
    let mut parts = avant.strip_prefix('/').unwrap_or("").splitn(2, '/');
    let tok = parts.next().unwrap_or("");
    let reste = parts.next();
    if !egal(tok.as_bytes(), st.jeton.as_bytes()) || st.fini() {
        std::thread::sleep(Duration::from_millis(300)); // (deviner au hasard ne sert à rien)
        return introuvable(&mut s);
    }
    let Some(reste) = reste else {
        // « /jeton » sans barre : la page, pour que les adresses relatives tombent juste
        let tete = format!("HTTP/1.1 301 Moved Permanently\r\nLocation: /{}/\r\nContent-Length: 0\r\n{SECURITE}Connection: close\r\n\r\n", st.jeton);
        let _ = s.write_all(tete.as_bytes());
        return;
    };
    match (&st.mode, req.methode.as_str(), reste) {
        (Mode::Envoi(items), "GET" | "HEAD", "") => {
            let mut li = String::new();
            for (i, p) in items.iter().enumerate() {
                let taille = if p.is_file() { std::fs::metadata(p).map(|m| crate::fsx::human_size(m.len())).unwrap_or_default() } else { tr!("dossier").to_string() };
                li.push_str(&format!("<li><span>{}<br><small>{}</small></span><a class=\"b\" href=\"f/{i}\">{}</a></li>", esc(&nom_envoi(p)), esc(&taille), esc(tr!("Télécharger"))));
            }
            let c = format!("<h1>{}</h1><p>{}</p><ul>{li}</ul>", esc(tr!("Fichiers du PC")), esc(tr!("Touche « Télécharger » pour enregistrer sur ce téléphone.")));
            repondre(&mut s, "200 OK", "text/html; charset=utf-8", &page(tr!("Fichiers du PC"), &c));
        }
        (Mode::Envoi(items), "GET", f) if f.starts_with("f/") => {
            let Some(p) = f[2..].parse::<usize>().ok().and_then(|i| items.get(i)) else { return introuvable(&mut s) };
            let r = {
                let _t = Transfert::neuf(st);
                envoyer(&mut s, p, req.v11, st)
            };
            match r {
                Ok(true) => st.evt(Evt::Envoye(nom_envoi(p))),
                Ok(false) => {}
                Err(e) => st.evt(Evt::Erreur(format!("{} : {e}", nom_envoi(p)))),
            }
        }
        (Mode::Reception(_), "GET" | "HEAD", "") => {
            repondre(&mut s, "200 OK", "text/html; charset=utf-8", &page(tr!("Envoyer au PC"), &page_reception()));
        }
        (Mode::Reception(dossier), "POST", "r") => {
            let nom = requete.split('&').find_map(|kv| kv.strip_prefix("n=")).map(decoder).unwrap_or_default();
            let Some(n) = req.longueur else {
                return repondre(&mut s, "411 Length Required", "text/plain; charset=utf-8", b"");
            };
            let recu = {
                let _t = Transfert::neuf(st);
                recevoir(&mut r, dossier, &nom, n, st)
            };
            match recu {
                Ok(p) => {
                    let n = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    repondre(&mut s, "200 OK", "text/plain; charset=utf-8", n.as_bytes());
                    st.evt(Evt::Recu(p));
                }
                Err(e) => {
                    repondre(&mut s, "500 Internal Server Error", "text/plain; charset=utf-8", e.to_string().as_bytes());
                    st.evt(Evt::Erreur(format!("{} : {e}", crate::coffre::nom_sur(&nom))));
                }
            }
        }
        _ => introuvable(&mut s),
    }
}

/// `%XX` et `+` → texte.
fn decoder(t: &str) -> String {
    let b = t.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| b.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        match (hex, b[i]) {
            (Some(x), _) => {
                out.push(x);
                i += 3;
                continue;
            }
            (None, b'+') => out.push(b' '),
            (None, c) => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Copie `de` vers `vers` en s'arrêtant si la fenêtre est fermée (pas si le lien expire).
fn copier(de: &mut impl Read, vers: &mut impl Write, st: &Etat, max: Option<u64>) -> std::io::Result<u64> {
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        if st.arrete() {
            return Err(std::io::Error::other(tr!("lien fermé")));
        }
        let voulu = max.map_or(buf.len(), |m| (m - total).min(buf.len() as u64) as usize);
        if voulu == 0 {
            return Ok(total);
        }
        let n = de.read(&mut buf[..voulu])?;
        if n == 0 {
            return Ok(total);
        }
        vers.write_all(&buf[..n])?;
        total += n as u64;
    }
}

/// Corps envoyé par morceaux (`Transfer-Encoding: chunked`) : sans le morceau de fin, le navigateur
/// sait que le téléchargement est coupé. `par_morceaux` faux : tel quel (vieux client).
struct Morceaux<W: Write> {
    vers: W,
    par_morceaux: bool,
}

impl<W: Write> Write for Morceaux<W> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.par_morceaux && !b.is_empty() {
            write!(self.vers, "{:x}\r\n", b.len())?;
            self.vers.write_all(b)?;
            self.vers.write_all(b"\r\n")?;
        } else {
            self.vers.write_all(b)?;
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.vers.flush()
    }
}

/// Envoie un fichier, ou un dossier en zip (sans compression : photos et vidéos le sont déjà).
/// `Ok(true)` : envoyé en entier.
fn envoyer(s: &mut TcpStream, p: &Path, v11: bool, st: &Etat) -> std::io::Result<bool> {
    let nom = nom_envoi(p);
    if p.is_file() {
        let mut f = std::fs::File::open(p)?;
        let n = f.metadata()?.len();
        let tete = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {n}\r\nContent-Disposition: {}\r\n{SECURITE}Connection: close\r\n\r\n",
            crate::partage::disposition(&nom)
        );
        s.write_all(tete.as_bytes())?;
        return Ok(copier(&mut f, s, st, Some(n))? == n);
    }
    // Dossier : zip fabriqué pendant l'envoi, longueur inconnue.
    let tete = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\n{}Content-Disposition: {}\r\n{SECURITE}Connection: close\r\n\r\n",
        if v11 { "Transfer-Encoding: chunked\r\n" } else { "" },
        crate::partage::disposition(&nom)
    );
    s.write_all(tete.as_bytes())?;
    let share = crate::partage::Share { paths: vec![p.to_path_buf()], ..Default::default() };
    let mut sortie = std::io::BufWriter::with_capacity(256 * 1024, Morceaux { vers: s.try_clone()?, par_morceaux: v11 });
    let mut z = zip::ZipWriter::new_stream(&mut sortie);
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored).large_file(true);
    for (rel, chemin, _) in crate::partage::files(&share) {
        let Ok(mut f) = std::fs::File::open(&chemin) else { continue };
        z.start_file(rel, opts).map_err(std::io::Error::other)?;
        copier(&mut f, &mut z, st, None)?;
    }
    z.finish().map_err(std::io::Error::other)?;
    sortie.flush()?;
    if v11 {
        s.write_all(b"0\r\n\r\n")?; // (le morceau de fin : tout est parti)
    }
    Ok(true)
}

/// Reçoit `n` octets dans `dossier` sous un nom nettoyé, sans jamais écraser.
fn recevoir(r: &mut impl Read, dossier: &Path, nom: &str, n: u64, st: &Etat) -> std::io::Result<PathBuf> {
    let propre = crate::coffre::nom_sur(nom);
    let (base, ext) = match propre.rsplit_once('.') {
        Some((b, e)) if !b.is_empty() && e.chars().count() <= 16 => (b.to_string(), format!(".{e}")),
        _ => (propre.clone(), String::new()),
    };
    // 150 caractères au plus : on coupe le nom, jamais l'extension
    let base: String = base.chars().take(150 - ext.chars().count()).collect::<String>().trim_end_matches(['.', ' ']).to_string();
    let base = if base.is_empty() { tr!("fichier").to_string() } else { base };
    let propre = format!("{base}{ext}");
    let mut i = 1;
    let (chemin, mut f) = loop {
        let c = dossier.join(if i == 1 { propre.clone() } else { format!("{base} ({i}){ext}") });
        // (le nom nettoyé n'a ni séparateur ni « .. » : on reste dans le dossier)
        if c.parent() != Some(dossier) {
            return Err(std::io::Error::other(tr!("nom refusé")));
        }
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&c) {
            Ok(f) => break (c, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && i < 1000 => i += 1,
            Err(e) => return Err(e),
        }
    };
    let ok = copier(r, &mut f, st, Some(n)).and_then(|k| if k == n { f.flush() } else { Err(std::io::Error::other(tr!("transfert interrompu"))) });
    drop(f);
    match ok {
        Ok(()) => Ok(chemin),
        Err(e) => {
            let _ = std::fs::remove_file(&chemin);
            Err(e)
        }
    }
}

/// Page d'envoi du téléphone vers le PC : un fichier après l'autre, avec une barre de progression.
fn page_reception() -> String {
    format!(
        r#"<h1>{titre}</h1><p>{aide}</p><label class="b" for="f">{choisir}</label><input id="f" type="file" multiple><ul id="l"></ul>
<script>
const f=document.getElementById('f'),l=document.getElementById('l');
f.onchange=async()=>{{for(const x of f.files){{const li=document.createElement('li'),s=document.createElement('span'),p=document.createElement('progress');
s.textContent=x.name;li.append(s,p);l.append(li);
const ok=await new Promise(r=>{{const q=new XMLHttpRequest();q.open('POST','r?n='+encodeURIComponent(x.name));
q.upload.onprogress=e=>{{if(e.lengthComputable){{p.max=e.total;p.value=e.loaded}}}};q.onload=()=>r(q.status==200);q.onerror=()=>r(false);q.send(x)}});
const m=document.createElement('small');m.className=ok?'ok':'e';m.textContent=ok?'{recu}':'{echec}';p.replaceWith(m)}}f.value=''}};
</script>"#,
        titre = esc(tr!("Envoyer au PC")),
        aide = esc(tr!("Choisis des photos ou des fichiers : ils arrivent dans le dossier ouvert sur le PC.")),
        choisir = esc(tr!("Choisir des fichiers")),
        recu = js(tr!("reçu")),
        echec = js(tr!("échec")),
    )
}

/// Texte sûr dans une chaîne JavaScript entre apostrophes (dans du HTML).
fn js(t: &str) -> String {
    t.chars().map(|c| if c.is_alphanumeric() || c == ' ' { c.to_string() } else { format!("\\u{:04x}", c as u32) }).collect()
}

#[cfg(test)]
mod tests {
    //! Sur 127.0.0.1 seulement (aucune demande du pare-feu), données fictives.
    use super::*;

    fn dossier(nom: &str) -> PathBuf {
        let d = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("test-telephone-{nom}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Requête brute ; rend (code, en-têtes, corps).
    fn http(url: &str, methode: &str, chemin: &str, corps: &[u8]) -> (u16, String, Vec<u8>) {
        let hote = url.trim_start_matches("http://").split('/').next().unwrap();
        let mut s = TcpStream::connect(hote).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let tete = format!("{methode} {chemin} HTTP/1.1\r\nHost: {hote}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", corps.len());
        s.write_all(tete.as_bytes()).unwrap();
        s.write_all(corps).unwrap();
        let mut tout = Vec::new();
        let _ = s.read_to_end(&mut tout);
        let (tete, corps, entier) = lire_reponse(&tout);
        assert!(entier, "réponse coupée");
        let code = tete.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        (code, tete, corps)
    }

    /// Réponse complète d'un navigateur : (en-têtes, corps, reçu en entier ?).
    fn lire_reponse(tout: &[u8]) -> (String, Vec<u8>, bool) {
        let i = tout.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(tout.len());
        let tete = String::from_utf8_lossy(&tout[..i]).into_owned();
        let mut reste = tout.get(i + 4..).unwrap_or_default();
        if !tete.contains("Transfer-Encoding: chunked") {
            let n = tete.lines().find_map(|l| l.strip_prefix("Content-Length: ")).map(|n| n.parse::<usize>().unwrap());
            return (tete, reste.to_vec(), n.is_none_or(|n| n == reste.len()));
        }
        let mut corps = Vec::new();
        loop {
            let Some(j) = reste.windows(2).position(|w| w == b"\r\n") else { return (tete, corps, false) };
            let n = usize::from_str_radix(std::str::from_utf8(&reste[..j]).unwrap(), 16).unwrap();
            reste = &reste[j + 2..];
            if n == 0 {
                return (tete, corps, reste == b"\r\n");
            }
            if reste.len() < n + 2 {
                return (tete, corps, false);
            }
            corps.extend_from_slice(&reste[..n]);
            assert_eq!(&reste[n..n + 2], b"\r\n");
            reste = &reste[n + 2..];
        }
    }

    /// Demande `f/<i>` et lit le début, comme un téléphone lent ; la suite est à lire plus tard.
    pub fn commencer(url: &str, i: usize) -> (TcpStream, Vec<u8>) {
        let mut s = TcpStream::connect(url.trim_start_matches("http://").split('/').next().unwrap()).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        s.write_all(format!("GET {}f/{i} HTTP/1.1\r\nHost: x\r\n\r\n", chemin_de(url)).as_bytes()).unwrap();
        let mut debut = vec![0; 100_000];
        s.read_exact(&mut debut).unwrap();
        (s, debut)
    }

    fn finir((mut s, mut v): (TcpStream, Vec<u8>)) -> (String, Vec<u8>, bool) {
        let _ = s.read_to_end(&mut v);
        lire_reponse(&v)
    }

    /// Un fichier et un dossier de 60 Mo : bien plus que ce que Windows garde en route.
    pub fn gros(nom: &str) -> (PathBuf, Vec<PathBuf>) {
        let d = dossier(nom);
        std::fs::create_dir_all(d.join("Film")).unwrap();
        let contenu: Vec<u8> = (0..60u32 << 20).map(|i| (i / 4096) as u8).collect();
        std::fs::write(d.join("film.mkv"), &contenu).unwrap();
        std::fs::write(d.join("Film").join("film.mkv"), &contenu).unwrap();
        (d.clone(), vec![d.join("film.mkv"), d.join("Film")])
    }

    /// Le lien expire pendant un transfert : il va au bout, les nouvelles demandes sont refusées.
    #[test]
    fn telephone_expire_sans_couper_un_transfert() {
        let (d, items) = gros("expire");
        let srv = demarrer_pour(Mode::Envoi(items.clone()), Ipv4Addr::LOCALHOST, None, Duration::from_millis(1500)).unwrap();
        let (a, b) = (commencer(&srv.url, 0), commencer(&srv.url, 1));
        assert!(srv.en_cours());
        std::thread::sleep(srv.fin.saturating_duration_since(Instant::now()) + Duration::from_millis(400));
        // nouvelle demande : refusée
        let hote = srv.url.trim_start_matches("http://").split('/').next().unwrap().to_string();
        let refuse = TcpStream::connect(&hote).map(|mut s| {
            let _ = s.write_all(format!("GET {}f/0 HTTP/1.1\r\n\r\n", chemin_de(&srv.url)).as_bytes());
            let mut v = Vec::new();
            let _ = s.read_to_end(&mut v);
            !v.starts_with(b"HTTP/1.1 200")
        });
        assert!(refuse.unwrap_or(true) && srv.en_cours());
        let film = std::fs::read(&items[0]).unwrap();
        let (_, corps, entier) = finir(a);
        assert!(entier && corps == film, "fichier coupé à {} sur {}", corps.len(), film.len());
        let (tete, zip, entier) = finir(b);
        assert!(entier && tete.contains("Transfer-Encoding: chunked"), "zip coupé à {}", zip.len());
        let mut lu = Vec::new();
        zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap().by_name("Film/film.mkv").unwrap().read_to_end(&mut lu).unwrap();
        assert!(lu == film);
        let mut dits: Vec<Evt> = (0..2).map(|_| srv.evts.recv_timeout(Duration::from_secs(5)).unwrap()).collect();
        dits.sort_by_key(|e| format!("{e:?}"));
        assert_eq!(dits, [Evt::Envoye("Film.zip".into()), Evt::Envoye("film.mkv".into())]);
        assert!(!srv.en_cours());
        let _ = std::fs::remove_dir_all(d);
    }

    /// Réception commencée avant l'expiration : gardée aussi.
    #[test]
    fn telephone_expire_sans_couper_une_reception() {
        let d = dossier("expire-recu");
        let srv = demarrer_pour(Mode::Reception(d.clone()), Ipv4Addr::LOCALHOST, None, Duration::from_millis(900)).unwrap();
        let mut s = TcpStream::connect(srv.url.trim_start_matches("http://").split('/').next().unwrap()).unwrap();
        s.write_all(format!("POST {}r?n=photo.jpg HTTP/1.1\r\nContent-Length: 6\r\n\r\nabc", chemin_de(&srv.url)).as_bytes()).unwrap();
        std::thread::sleep(Duration::from_millis(1300));
        assert!(srv.en_cours());
        s.write_all(b"def").unwrap();
        assert_eq!(srv.evts.recv_timeout(Duration::from_secs(5)).unwrap(), Evt::Recu(d.join("photo.jpg")));
        assert_eq!(std::fs::read(d.join("photo.jpg")).unwrap(), b"abcdef");
        let _ = std::fs::remove_dir_all(d);
    }

    /// « Arrêter » coupe tout de suite, et le navigateur le voit : ni la longueur annoncée, ni le
    /// morceau de fin.
    #[test]
    fn telephone_arreter_coupe_et_se_voit() {
        let (d, items) = gros("arreter");
        let srv = demarrer(Mode::Envoi(items), Ipv4Addr::LOCALHOST, None).unwrap();
        let (a, b) = (commencer(&srv.url, 0), commencer(&srv.url, 1));
        let (evts, transferts) = (srv.evts.clone(), srv.transferts.clone());
        drop(srv);
        for (quoi, t) in [("fichier", a), ("zip", b)] {
            let (_, corps, entier) = finir(t);
            assert!(!entier && corps.len() < 60 << 20, "{quoi} : coupé, et ça se voit");
        }
        assert!(evts.iter().all(|e| matches!(e, Evt::Erreur(_))));
        assert_eq!(transferts.load(Ordering::SeqCst), 0);
        let _ = std::fs::remove_dir_all(d);
    }

    /// Vieux client (HTTP/1.0) : le zip part tel quel.
    #[test]
    fn telephone_zip_sans_morceaux_pour_http_1_0() {
        let d = dossier("http10");
        std::fs::create_dir_all(d.join("Doc")).unwrap();
        std::fs::write(d.join("Doc").join("a.txt"), b"bonjour").unwrap();
        let srv = demarrer(Mode::Envoi(vec![d.join("Doc")]), Ipv4Addr::LOCALHOST, None).unwrap();
        let mut s = TcpStream::connect(srv.url.trim_start_matches("http://").split('/').next().unwrap()).unwrap();
        s.write_all(format!("GET {}f/0 HTTP/1.0\r\n\r\n", chemin_de(&srv.url)).as_bytes()).unwrap();
        let (tete, zip, _) = finir((s, vec![]));
        assert!(!tete.contains("chunked"));
        assert_eq!(zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    /// `CAPTURE_DIR=… cargo test capture_telephone_expire -- --ignored`
    #[test]
    #[ignore]
    fn capture_telephone_expire() {
        let sortie = PathBuf::from(std::env::var("CAPTURE_DIR").unwrap());
        let (d, items) = gros("capture");
        for sombre in [false, true] {
            let mut s = crate::app::Settings { tabs: vec![d.join("Film")], dark: Some(sombre), global_index: false, quick_custom: Some(vec![]), ..Default::default() };
            s.apparence.fond = Some(socle::theme::fond::Fond { source: socle::theme::fond::Source::Uni, ..Default::default() });
            let mut t = None;
            let vu = std::cell::Cell::new(0);
            crate::tests::capture_png(&sortie.join(format!("Files-telephone-expire-{}.png", if sombre { "sombre" } else { "clair" })), s, 1000, 640, |app, n| {
                vu.set(n);
                if n == 3 {
                    app.telephone_ouvrir(Mode::Envoi(items.clone()));
                    let w = app.telephone.as_mut().unwrap();
                    t = Some(commencer(&w.url_mut().unwrap().clone(), 0));
                    w.expirer();
                }
            }, |app| !app.tab().loading && vu.get() > 30);
        }
        let _ = std::fs::remove_dir_all(d);
    }

    /// Lien expiré : « Nouveau lien » n'est proposé qu'une fois le transfert fini.
    #[test]
    fn telephone_nouveau_lien_apres_le_transfert() {
        let (d, items) = gros("nouveau");
        let mut e = crate::tests_synchro::Ecran::neuf(&d);
        e.app.telephone_ouvrir(Mode::Envoi(items));
        let url = e.app.telephone.as_mut().unwrap().url_mut().unwrap().clone();
        let t = commencer(&url, 0);
        e.app.telephone.as_mut().unwrap().expirer();
        assert!(e.voit("Lien expiré") && e.voit("Transfert en cours") && !e.voit("Nouveau lien"));
        assert!(finir(t).2, "la fenêtre ne l'a pas coupé");
        let t0 = Instant::now();
        while !e.voit("Nouveau lien") {
            assert!(t0.elapsed().as_secs() < 10);
        }
        assert!(e.voit("film.mkv envoyé") && !e.voit("Transfert en cours"));
        let _ = std::fs::remove_dir_all(d);
    }

    fn chemin_de(url: &str) -> String {
        format!("/{}", url.trim_start_matches("http://").split_once('/').unwrap().1)
    }

    #[test]
    fn telephone_jeton_et_adresse() {
        let a = jeton().unwrap();
        let b = jeton().unwrap();
        assert_eq!(a.len(), 43);
        assert_ne!(a, b);
        assert!(a.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'));
        assert!(egal(b"abc", b"abc") && !egal(b"abc", b"abd") && !egal(b"abc", b"ab"));
        assert!(pair_local("192.168.1.20".parse().unwrap()) && pair_local("10.0.0.2".parse().unwrap()) && pair_local("127.0.0.1".parse().unwrap()));
        assert!(!pair_local("8.8.8.8".parse().unwrap()) && !pair_local("2001:db8::1".parse().unwrap()));
        assert_eq!(decoder("a%20b+c%C3%A9%2F..%5C"), "a b cé/..\\");
        assert_eq!(decoder("100%"), "100%");
        // IP : la carte Wi-Fi/Ethernet l'emporte sur une route par défaut tenue par un VPN
        let (wifi, vpn): (Ipv4Addr, Ipv4Addr) = ("192.168.1.20".parse().unwrap(), "10.8.0.2".parse().unwrap());
        assert_eq!(choisir_ip(Some(vpn), &[wifi]), Some(wifi));
        assert_eq!(choisir_ip(Some(wifi), &["192.168.56.1".parse().unwrap(), wifi]), Some(wifi));
        assert_eq!(choisir_ip(Some(wifi), &[]), Some(wifi));
        assert_eq!(choisir_ip(None, &[]), None);
        eprintln!("cartes {:?}, route {:?} → {:?}", ips_cartes(), ip_route(), ip_locale()); // (lecture seule)
    }

    #[test]
    fn telephone_envoi_par_numero_seulement() {
        let d = dossier("envoi");
        let f = d.join("photo été.jpg");
        std::fs::write(&f, vec![7u8; 200_000]).unwrap();
        let sous = d.join("Vacances");
        std::fs::create_dir_all(sous.join("jour 1")).unwrap();
        std::fs::write(sous.join("jour 1").join("a.txt"), b"bonjour").unwrap();
        std::fs::write(d.join("secret.txt"), b"ne pas servir").unwrap();
        let srv = demarrer(Mode::Envoi(vec![f.clone(), sous.clone()]), Ipv4Addr::LOCALHOST, None).unwrap();
        assert!(srv.url.starts_with("http://127.0.0.1:"));
        let base = chemin_de(&srv.url);
        let (c, _, page) = http(&srv.url, "GET", &base, b"");
        let page = String::from_utf8_lossy(&page).into_owned();
        assert_eq!(c, 200);
        assert!(page.contains("photo été.jpg") && page.contains("Vacances.zip") && !page.contains("secret"));
        let (c, tete, corps) = http(&srv.url, "GET", &format!("{base}f/0"), b"");
        assert_eq!(c, 200);
        assert!(tete.contains("filename*=UTF-8''photo%20%C3%A9t%C3%A9.jpg"), "{tete}");
        assert_eq!(corps, std::fs::read(&f).unwrap());
        assert_eq!(srv.evts.recv_timeout(Duration::from_secs(5)).unwrap(), Evt::Envoye("photo été.jpg".into()));
        // Dossier → zip lisible
        let (c, _, z) = http(&srv.url, "GET", &format!("{base}f/1"), b"");
        assert_eq!(c, 200);
        let mut a = zip::ZipArchive::new(std::io::Cursor::new(z)).unwrap();
        let mut t = String::new();
        a.by_name("Vacances/jour 1/a.txt").unwrap().read_to_string(&mut t).unwrap();
        assert_eq!(t, "bonjour");
        // Rien d'autre : numéro hors liste, chemins, traversée, mauvais jeton, autre méthode
        for p in [format!("{base}f/2"), format!("{base}f/-1"), format!("{base}../secret.txt"), format!("{base}f/0/../../secret.txt"), format!("{base}secret.txt"), "/secret.txt".into(), "/".into()] {
            let (c, _, corps) = http(&srv.url, "GET", &p, b"");
            assert_eq!(c, 404, "{p}");
            assert!(!String::from_utf8_lossy(&corps).contains("ne pas servir"));
        }
        let faux = format!("/{}/", "A".repeat(43));
        assert_eq!(http(&srv.url, "GET", &faux, b"").0, 404);
        assert_eq!(http(&srv.url, "POST", &format!("{base}r?n=x.txt"), b"x").0, 404, "pas de réception en mode envoi");
        drop(srv);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Page d'envoi pendant un transfert : la barre de progression ne doit pas écraser le nom du
    /// fichier (avec `progress{width:100%}` dans une ligne flex, le nom tombait à une lettre par
    /// ligne jusqu'à « reçu »). Rendu vérifié dans un navigateur à 390 px : nom sur 205 px.
    #[test]
    fn telephone_nom_lisible_pendant_l_envoi() {
        let d = dossier("page");
        let srv = demarrer(Mode::Reception(d.clone()), Ipv4Addr::LOCALHOST, None).unwrap();
        let (c, _, page) = http(&srv.url, "GET", &chemin_de(&srv.url), b"");
        assert_eq!(c, 200);
        let page = String::from_utf8_lossy(&page);
        let regle = |sel: &str| page.split(&format!("{sel}{{")).nth(1).and_then(|r| r.split('}').next()).unwrap_or_default().to_string();
        let barre = regle("progress");
        assert!(barre.contains("flex:0 0") && !barre.contains("width:100%"), "barre à part fixe, sans rétrécir : {barre}");
        let nom = regle("li span");
        assert!(nom.contains("min-width:0") && !nom.contains("break-all"), "nom : {nom}");
        // le script met bien le nom puis la barre dans la même ligne
        assert!(page.contains("s.textContent=x.name;li.append(s,p)"));
        drop(srv);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn telephone_reception_noms_nettoyes() {
        let d = dossier("reception");
        let srv = demarrer(Mode::Reception(d.clone()), Ipv4Addr::LOCALHOST, None).unwrap();
        let base = chemin_de(&srv.url);
        let (c, tete, page) = http(&srv.url, "GET", &base, b"");
        assert_eq!(c, 200);
        assert!(tete.contains("Content-Security-Policy") && String::from_utf8_lossy(&page).contains("<input id=\"f\" type=\"file\" multiple>"));
        // Nom normal, puis le même (pas d'écrasement), puis des noms piégés
        assert_eq!(http(&srv.url, "POST", &format!("{base}r?n=IMG_0001.jpg"), b"photo 1").0, 200);
        assert_eq!(http(&srv.url, "POST", &format!("{base}r?n=IMG_0001.jpg"), b"photo 2").0, 200);
        assert_eq!(std::fs::read(d.join("IMG_0001.jpg")).unwrap(), b"photo 1");
        assert_eq!(std::fs::read(d.join("IMG_0001 (2).jpg")).unwrap(), b"photo 2");
        // Nom très long : coupé, extension gardée
        let long = format!("{}.jpg", "a".repeat(300));
        assert_eq!(http(&srv.url, "POST", &format!("{base}r?n={long}"), b"x").0, 200);
        assert!(d.join(format!("{}.jpg", "a".repeat(146))).exists());
        for piege in ["..%5C..%5Cevil.txt", "..%2F..%2Fevil.txt", "C%3A%5CWindows%5Cevil.txt", "CON", "%2E%2E", "a%00b.txt"] {
            assert_eq!(http(&srv.url, "POST", &format!("{base}r?n={piege}"), b"x").0, 200, "{piege}");
        }
        let parent = d.parent().unwrap();
        assert!(!parent.join("evil.txt").exists() && !Path::new(r"C:\Windows\evil.txt").exists());
        let noms: Vec<String> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(noms.iter().all(|n| !n.contains("..") && !n.contains('\0') && n != "CON"), "{noms:?}");
        let recus: Vec<Evt> = srv.evts.try_iter().collect();
        assert_eq!(recus.len(), 9);
        // Corps plus court que annoncé : fichier partiel supprimé
        let hote = srv.url.trim_start_matches("http://").split('/').next().unwrap().to_string();
        {
            let mut s = TcpStream::connect(&hote).unwrap();
            s.write_all(format!("POST {base}r?n=coupe.bin HTTP/1.1\r\nContent-Length: 1000\r\n\r\nabc").as_bytes()).unwrap();
        }
        std::thread::sleep(Duration::from_millis(500));
        assert!(!d.join("coupe.bin").exists());
        // Fermé : plus rien
        let url = srv.url.clone();
        drop(srv);
        std::thread::sleep(Duration::from_millis(200));
        assert!(TcpStream::connect(url.trim_start_matches("http://").split('/').next().unwrap()).map(|mut s| {
            let _ = s.write_all(b"GET / HTTP/1.1\r\n\r\n");
            let mut v = Vec::new();
            let _ = s.read_to_end(&mut v);
            v.is_empty()
        }).unwrap_or(true));
        let _ = std::fs::remove_dir_all(&d);
    }
}
