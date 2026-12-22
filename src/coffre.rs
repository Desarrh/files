//! Coffre : notes texte et fichiers privés, chiffrés dans **un seul fichier** (`*.coffre`).
//!
//! Cryptographie (crates RustCrypto auditées, rien de maison) :
//! - une **clé maître** aléatoire de 256 bits chiffre le contenu (XChaCha20-Poly1305, nonce aléatoire
//!   de 192 bits renouvelé à chaque écriture, tout l'en-tête en données associées) ;
//! - elle est **enveloppée deux fois** : par le mot de passe (Argon2id → clé d'enveloppe →
//!   XChaCha20-Poly1305) et, si Windows Hello est activé, par une clé Windows Hello
//!   (`KeyCredentialManager`, clé privée dans le TPM) : elle signe un défi fixe, et la clé
//!   d'enveloppe est le SHA-256 de cette signature. Sans geste Hello, pas de signature, donc pas
//!   de clé : la vérification ne se fait pas « dans l'appli », elle est dans le calcul.
//!
//! Rien n'est écrit en clair : le contenu n'existe déchiffré qu'en mémoire (effacé par `zeroize`
//! à la fermeture), l'écriture passe par un fichier temporaire qui ne contient que du chiffré.
//!
//! Format (petit-boutiste) :
//! `MAGIC(8) | m_kib(4) t(4) p(4) | sel(16) | nonce_mdp(24) | cle_mdp(48) | n_hello(4) | hello(n)
//!  | nonce(24) | contenu chiffré`.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use socle::tr;
use std::path::{Path, PathBuf};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// Extension des fichiers de coffre (exclus de l'index, des miniatures, des Récents et de l'aperçu).
pub const EXT: &str = "coffre";
const MAGIC: &[u8; 8] = b"EXPLCOF1";
const SEL: usize = 16;
const NONCE: usize = 24;
const CLE: usize = 32;
const ENVELOPPE: usize = CLE + 16;
/// Contenu déchiffré au plus (notes + fichiers) : tout est en mémoire.
pub const MAX_CONTENU: usize = 256 << 20;

/// Paramètres Argon2id (enregistrés dans le fichier). 128 Mo, 3 passes, 4 voies : ~0,5 s sur un
/// PC récent, au-dessus des recommandations OWASP (19 Mo / 2 passes) et des défauts de KeePass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Kdf {
    pub m_kib: u32,
    pub t: u32,
    pub p: u32,
}
pub const KDF: Kdf = Kdf { m_kib: 128 * 1024, t: 3, p: 4 };
/// Bornes acceptées à la lecture (un fichier modifié ne doit pas faire allouer 100 Go).
const KDF_MAX_M: u32 = 1024 * 1024; // 1 Go

#[derive(Clone, Default, Zeroize, ZeroizeOnDrop)]
pub struct Note {
    pub titre: String,
    pub texte: String,
}

#[derive(Clone, Default, Zeroize, ZeroizeOnDrop)]
pub struct Fichier {
    pub nom: String,
    pub donnees: Vec<u8>,
}

#[derive(Clone, Default, Zeroize, ZeroizeOnDrop)]
pub struct Contenu {
    pub notes: Vec<Note>,
    pub fichiers: Vec<Fichier>,
}

impl Contenu {
    pub fn taille(&self) -> usize {
        self.notes.iter().map(|n| n.titre.len() + n.texte.len()).sum::<usize>() + self.fichiers.iter().map(|f| f.nom.len() + f.donnees.len()).sum::<usize>()
    }
}

/// Coffre ouvert : la clé maître et le contenu en clair, en mémoire seulement.
pub struct Coffre {
    pub chemin: PathBuf,
    cle: Zeroizing<[u8; CLE]>,
    kdf: Kdf,
    sel: [u8; SEL],
    enveloppe_mdp: [u8; NONCE + ENVELOPPE],
    /// Clé maître protégée par DPAPI (Windows Hello activé), sinon vide.
    hello: Vec<u8>,
    pub contenu: Contenu,
}

/// En-tête lu sans aucun secret (pour savoir si Windows Hello est activé).
pub struct Entete {
    pub kdf: Kdf,
    pub sel: [u8; SEL],
    enveloppe_mdp: [u8; NONCE + ENVELOPPE],
    pub hello: Vec<u8>,
    /// Octets de l'en-tête (données associées du contenu) et reste du fichier.
    brut: Vec<u8>,
    debut_corps: usize,
}

fn alea<const N: usize>() -> Result<[u8; N], String> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|e| e.to_string())?;
    Ok(b)
}

/// Clé d'enveloppe tirée du mot de passe (Argon2id).
fn cle_mdp(mdp: &str, sel: &[u8; SEL], kdf: Kdf) -> Result<Zeroizing<[u8; CLE]>, String> {
    use argon2::{Algorithm, Argon2, Params, Version};
    let params = Params::new(kdf.m_kib, kdf.t, kdf.p, Some(CLE)).map_err(|e| e.to_string())?;
    let mut out = Zeroizing::new([0u8; CLE]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params).hash_password_into(mdp.as_bytes(), sel, out.as_mut()).map_err(|e| e.to_string())?;
    Ok(out)
}

fn chiffre(cle: &[u8; CLE], nonce: &[u8; NONCE], clair: &[u8], aad: &[u8]) -> Result<Vec<u8>, String> {
    XChaCha20Poly1305::new(cle.into()).encrypt(XNonce::from_slice(nonce), Payload { msg: clair, aad }).map_err(|_| tr!("chiffrement impossible").to_string())
}

fn dechiffre(cle: &[u8; CLE], nonce: &[u8], chiffre: &[u8], aad: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    XChaCha20Poly1305::new(cle.into()).decrypt(XNonce::from_slice(nonce), Payload { msg: chiffre, aad }).ok().map(Zeroizing::new)
}

/// Données associées de l'enveloppe du mot de passe : version, paramètres et sel.
fn aad_mdp(kdf: Kdf, sel: &[u8; SEL]) -> Vec<u8> {
    let mut v = MAGIC.to_vec();
    for x in [kdf.m_kib, kdf.t, kdf.p] {
        v.extend_from_slice(&x.to_le_bytes());
    }
    v.extend_from_slice(sel);
    v
}

/// Enveloppe la clé maître avec le mot de passe (nouveau sel aléatoire).
fn envelopper(cle: &[u8; CLE], mdp: &str, kdf: Kdf) -> Result<([u8; SEL], [u8; NONCE + ENVELOPPE]), String> {
    let sel = alea::<SEL>()?;
    let nonce = alea::<NONCE>()?;
    let kek = cle_mdp(mdp, &sel, kdf)?;
    let ct = chiffre(&kek, &nonce, cle, &aad_mdp(kdf, &sel))?;
    let mut env = [0u8; NONCE + ENVELOPPE];
    env[..NONCE].copy_from_slice(&nonce);
    env[NONCE..].copy_from_slice(&ct);
    Ok((sel, env))
}

// ---------- Noms de fichiers (un coffre reçu peut contenir des noms piégés) ----------

/// Nom de fichier sans danger pour l'écrire dans un dossier : dernier élément seulement, sans
/// `\ / :` ni caractères de contrôle, ni points ou espaces finaux (Windows les retire), jamais
/// vide, `.`, `..` ni nom réservé (`CON`, `NUL`, `COM1`…, même avec une extension).
pub fn nom_sur(nom: &str) -> String {
    let dernier = nom.rsplit(['\\', '/']).next().unwrap_or("");
    // (aussi les caractères de mise en forme invisibles : un « inverseur de sens » U+202E ferait
    // passer « photo\u{202E}gpj.exe » pour « photoexe.jpg »)
    let invisible = |c: char| matches!(c, '\u{AD}' | '\u{61C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}');
    let propre: String = dernier.chars().filter(|&c| !c.is_control() && !invisible(c) && !matches!(c, ':' | '<' | '>' | '"' | '|' | '?' | '*')).collect();
    let propre = propre.trim().trim_end_matches(['.', ' ']).to_string();
    let base = propre.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    let reserve = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || ((base.starts_with("COM") || base.starts_with("LPT")) && base.chars().count() == 4 && base.chars().nth(3).is_some_and(|c| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³')));
    if propre.is_empty() || propre == "." || propre == ".." || reserve {
        tr!("fichier").to_string()
    } else {
        propre
    }
}

// ---------- Enveloppe Windows Hello ----------

/// Marque d'une enveloppe Windows Hello (`KeyCredentialManager`). Toute autre enveloppe non vide
/// est l'ancienne (DPAPI, v0.5.0 de développement) : elle n'est plus lue.
const HELLO_V2: &[u8; 4] = b"KCM2";
const ID: usize = 16;

/// Défi signé par la clé Windows Hello : fixe pour un coffre (son identifiant).
pub fn defi_hello(id: &[u8; ID]) -> Vec<u8> {
    [b"Explorateur coffre Windows Hello v2".as_slice(), id].concat()
}

fn kek_hello(signature: &[u8]) -> Zeroizing<[u8; CLE]> {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"Explorateur coffre KEK Hello v2");
    h.update(signature);
    Zeroizing::new(h.finalize().into())
}

fn aad_hello(kdf: Kdf, sel: &[u8; SEL], id: &[u8; ID]) -> Vec<u8> {
    [aad_mdp(kdf, sel).as_slice(), HELLO_V2, id].concat()
}

/// Identifiant de la clé Windows Hello d'une enveloppe v2.
pub fn id_hello(env: &[u8]) -> Option<[u8; ID]> {
    env.strip_prefix(HELLO_V2.as_slice())?.get(..ID)?.try_into().ok()
}

/// Le coffre a l'ancienne enveloppe (DPAPI seule).
pub fn hello_ancien_de(c: &Coffre) -> bool {
    hello_ancien(&c.hello)
}

/// Ancienne enveloppe (DPAPI seule) : à remplacer, jamais lue.
pub fn hello_ancien(env: &[u8]) -> bool {
    !env.is_empty() && id_hello(env).is_none()
}

/// Enveloppe la clé maître avec la signature Windows Hello du défi.
pub fn envelopper_hello(cle: &[u8; CLE], kdf: Kdf, sel: &[u8; SEL], id: &[u8; ID], signature: &[u8]) -> Result<Vec<u8>, String> {
    let nonce = alea::<NONCE>()?;
    let ct = chiffre(&kek_hello(signature), &nonce, cle, &aad_hello(kdf, sel, id))?;
    Ok([HELLO_V2.as_slice(), id, &nonce, &ct].concat())
}

/// Clé maître à partir de la signature (`None` : autre signature ou enveloppe modifiée).
pub fn ouvrir_enveloppe_hello(env: &[u8], kdf: Kdf, sel: &[u8; SEL], signature: &[u8]) -> Option<Zeroizing<[u8; CLE]>> {
    let id = id_hello(env)?;
    let reste = env.get(HELLO_V2.len() + ID..)?;
    if reste.len() != NONCE + ENVELOPPE {
        return None;
    }
    let k = dechiffre(&kek_hello(signature), &reste[..NONCE], &reste[NONCE..], &aad_hello(kdf, sel, &id))?;
    let mut out = Zeroizing::new([0u8; CLE]);
    (k.len() == CLE).then(|| {
        out.copy_from_slice(&k);
        out
    })
}

// ---------- Contenu ↔ octets (longueurs bornées, lecture stricte) ----------

fn pousse(v: &mut Vec<u8>, b: &[u8]) {
    v.extend_from_slice(&(b.len() as u32).to_le_bytes());
    v.extend_from_slice(b);
}

fn serialise(c: &Contenu) -> Zeroizing<Vec<u8>> {
    let mut v = Zeroizing::new(Vec::with_capacity(c.taille() + 64));
    v.extend_from_slice(&(c.notes.len() as u32).to_le_bytes());
    for n in &c.notes {
        pousse(&mut v, n.titre.as_bytes());
        pousse(&mut v, n.texte.as_bytes());
    }
    v.extend_from_slice(&(c.fichiers.len() as u32).to_le_bytes());
    for f in &c.fichiers {
        pousse(&mut v, f.nom.as_bytes());
        pousse(&mut v, &f.donnees);
    }
    v
}

struct Lecteur<'a>(&'a [u8]);
impl<'a> Lecteur<'a> {
    fn n(&mut self, k: usize) -> Option<&'a [u8]> {
        if self.0.len() < k {
            return None;
        }
        let (a, b) = self.0.split_at(k);
        self.0 = b;
        Some(a)
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.n(4)?.try_into().ok()?))
    }
    fn octets(&mut self) -> Option<&'a [u8]> {
        let k = self.u32()? as usize;
        self.n(k)
    }
    fn texte(&mut self) -> Option<String> {
        String::from_utf8(self.octets()?.to_vec()).ok()
    }
}

fn deserialise(b: &[u8]) -> Option<Contenu> {
    let mut r = Lecteur(b);
    let mut c = Contenu::default();
    for _ in 0..r.u32()? {
        let titre = r.texte()?;
        let texte = r.texte()?;
        c.notes.push(Note { titre, texte });
    }
    for _ in 0..r.u32()? {
        let nom = nom_sur(&r.texte()?);
        let donnees = r.octets()?.to_vec();
        c.fichiers.push(Fichier { nom, donnees });
    }
    r.0.is_empty().then_some(c)
}

// ---------- Fichier ----------

/// Emplacement par défaut : `Documents\Coffre.coffre` (facile à retrouver et à sauvegarder).
pub fn chemin_defaut() -> PathBuf {
    dirs::document_dir().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from(".")).join(format!("Coffre.{EXT}"))
}

pub fn est_coffre(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case(EXT))
}

pub fn lire_entete(chemin: &Path) -> Result<Entete, String> {
    let brut = std::fs::read(chemin).map_err(|e| tr!("Coffre illisible : {e}", e = e))?;
    let abime = || tr!("Ce fichier n’est pas un coffre, ou il est abîmé").to_string();
    let mut r = Lecteur(&brut);
    if r.n(8) != Some(MAGIC.as_slice()) {
        return Err(abime());
    }
    let kdf = Kdf { m_kib: r.u32().ok_or_else(abime)?, t: r.u32().ok_or_else(abime)?, p: r.u32().ok_or_else(abime)? };
    if !(8..=KDF_MAX_M).contains(&kdf.m_kib) || !(1..=64).contains(&kdf.t) || !(1..=64).contains(&kdf.p) {
        return Err(abime());
    }
    let sel: [u8; SEL] = r.n(SEL).ok_or_else(abime)?.try_into().map_err(|_| abime())?;
    let enveloppe_mdp: [u8; NONCE + ENVELOPPE] = r.n(NONCE + ENVELOPPE).ok_or_else(abime)?.try_into().map_err(|_| abime())?;
    let hello = r.octets().ok_or_else(abime)?.to_vec();
    let debut_corps = brut.len() - r.0.len();
    if r.0.len() < NONCE + 16 {
        return Err(abime());
    }
    Ok(Entete { kdf, sel, enveloppe_mdp, hello, brut, debut_corps })
}

impl Entete {
    /// Clé maître à partir du mot de passe (`None` : mot de passe incorrect).
    pub fn cle_par_mdp(&self, mdp: &str) -> Result<Option<Zeroizing<[u8; CLE]>>, String> {
        let kek = cle_mdp(mdp, &self.sel, self.kdf)?;
        Ok(dechiffre(&kek, &self.enveloppe_mdp[..NONCE], &self.enveloppe_mdp[NONCE..], &aad_mdp(self.kdf, &self.sel)).and_then(|k| {
            let mut out = Zeroizing::new([0u8; CLE]);
            (k.len() == CLE).then(|| {
                out.copy_from_slice(&k);
                out
            })
        }))
    }

    /// Ouvre le coffre avec la clé maître (`None` : mauvaise clé ou fichier modifié).
    pub fn ouvrir(self, chemin: &Path, cle: Zeroizing<[u8; CLE]>) -> Option<Coffre> {
        let (entete, corps) = self.brut.split_at(self.debut_corps);
        let clair = dechiffre(&cle, &corps[..NONCE], &corps[NONCE..], entete)?;
        let contenu = deserialise(&clair)?;
        Some(Coffre { chemin: chemin.to_path_buf(), cle, kdf: self.kdf, sel: self.sel, enveloppe_mdp: self.enveloppe_mdp, hello: self.hello.clone(), contenu })
    }
}

impl Coffre {
    /// Nouveau coffre vide, protégé par `mdp`, écrit tout de suite.
    pub fn creer(chemin: &Path, mdp: &str) -> Result<Coffre, String> {
        Self::creer_avec(chemin, mdp, KDF)
    }

    pub(crate) fn creer_avec(chemin: &Path, mdp: &str, kdf: Kdf) -> Result<Coffre, String> {
        if chemin.exists() {
            return Err(tr!("Un coffre existe déjà ici : {chemin}", chemin = chemin.display()));
        }
        let cle = Zeroizing::new(alea::<CLE>()?);
        let (sel, enveloppe_mdp) = envelopper(&cle, mdp, kdf)?;
        let c = Coffre { chemin: chemin.to_path_buf(), cle, kdf, sel, enveloppe_mdp, hello: Vec::new(), contenu: Contenu::default() };
        c.enregistrer()?;
        Ok(c)
    }

    /// Ouverture par mot de passe (`Ok(None)` : mot de passe incorrect).
    pub fn ouvrir_mdp(chemin: &Path, mdp: &str) -> Result<Option<Coffre>, String> {
        let e = lire_entete(chemin)?;
        let Some(cle) = e.cle_par_mdp(mdp)? else { return Ok(None) };
        e.ouvrir(chemin, cle).map(Some).ok_or_else(|| tr!("Ce fichier n’est pas un coffre, ou il est abîmé").to_string())
    }

    fn octets(&self, hello: &[u8]) -> Result<Vec<u8>, String> {
        let mut v = aad_mdp(self.kdf, &self.sel);
        v.extend_from_slice(&self.enveloppe_mdp);
        pousse(&mut v, hello);
        let nonce = alea::<NONCE>()?;
        let ct = chiffre(&self.cle, &nonce, &serialise(&self.contenu), &v)?;
        v.extend_from_slice(&nonce);
        v.extend_from_slice(&ct);
        Ok(v)
    }

    /// Chiffre et écrit tout le coffre (écriture atomique : l'ancien fichier reste tant que le
    /// nouveau n'est pas complet ; le fichier temporaire ne contient que du chiffré).
    pub fn enregistrer(&self) -> Result<(), String> {
        if self.contenu.taille() > MAX_CONTENU {
            return Err(tr!("Coffre trop gros (256 Mo au plus)").to_string());
        }
        socle::paths::write_atomic(&self.chemin, &self.octets(&self.hello)?)
    }



    /// Copie chiffrée, ouvrable **par le mot de passe seulement** (Windows Hello est lié à ce PC).
    pub fn exporter(&self, dest: &Path) -> Result<(), String> {
        socle::paths::write_atomic(dest, &self.octets(&[])?)
    }

    pub fn hello_actif(&self) -> bool {
        id_hello(&self.hello).is_some()
    }

    /// Enveloppe Windows Hello à retirer : l'ancienne (DPAPI), ou toute enveloppe quand Hello
    /// n'est pas utilisable sur ce PC.
    pub fn hello_a_retirer(&self, hello_dispo: bool) -> bool {
        hello_ancien(&self.hello) || (!hello_dispo && !self.hello.is_empty())
    }


}

/// Windows Hello par `KeyCredentialManager` : une clé RSA par coffre, dans le TPM (ou protégée
/// par Windows sans TPM), utilisable seulement après un geste (empreinte, visage, PIN).
pub mod hello {
    use super::{ID, defi_hello};
    use windows::Security::Credentials::{KeyCredentialCreationOption, KeyCredentialManager, KeyCredentialStatus};
    use windows::Security::Cryptography::CryptographicBuffer;
    use windows::core::{Array, HSTRING};
    use zeroize::Zeroizing;

    fn nom(id: &[u8; ID]) -> HSTRING {
        HSTRING::from(format!("Explorateur-coffre-{}", id.iter().map(|b| format!("{b:02x}")).collect::<String>()))
    }

    /// Windows Hello (`KeyCredentialManager`) est-il utilisable ici ? (bloquant : hors interface)
    pub fn disponible() -> bool {
        KeyCredentialManager::IsSupportedAsync().and_then(|op| op.join()).unwrap_or(false)
    }

    fn statut(s: KeyCredentialStatus) -> Result<bool, String> {
        match s {
            KeyCredentialStatus::Success => Ok(true),
            KeyCredentialStatus::UserCanceled => Ok(false),
            KeyCredentialStatus::NotFound => Err(socle::tr!("Clé Windows Hello introuvable sur ce PC : utilise le mot de passe").to_string()),
            KeyCredentialStatus::SecurityDeviceLocked => Err(socle::tr!("Windows Hello est bloqué (trop d’essais) : utilise le mot de passe").to_string()),
            _ => Err(socle::tr!("Windows Hello indisponible : utilise le mot de passe").to_string()),
        }
    }

    /// Signature du défi par la clé Windows Hello du coffre (geste demandé par Windows).
    /// `creer` : crée (ou remplace) la clé d'abord. `Ok(None)` : annulé par l'utilisateur.
    pub fn signer(id: &[u8; ID], creer: bool) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        let e = |e: windows::core::Error| e.message();
        let r = if creer {
            KeyCredentialManager::RequestCreateAsync(&nom(id), KeyCredentialCreationOption::ReplaceExisting)
        } else {
            KeyCredentialManager::OpenAsync(&nom(id))
        }
        .and_then(|op| op.join())
        .map_err(e)?;
        if !statut(r.Status().map_err(e)?)? {
            return Ok(None);
        }
        let cred = r.Credential().map_err(e)?;
        let defi = CryptographicBuffer::CreateFromByteArray(&defi_hello(id)).map_err(e)?;
        let s = cred.RequestSignAsync(&defi).and_then(|op| op.join()).map_err(e)?;
        if !statut(s.Status().map_err(e)?)? {
            return Ok(None);
        }
        let mut a = Array::<u8>::new();
        CryptographicBuffer::CopyToByteArray(&s.Result().map_err(e)?, &mut a).map_err(e)?;
        Ok(Some(Zeroizing::new(a.to_vec())))
    }

    /// Supprime la clé Windows Hello d'un coffre (au mieux).
    pub fn supprimer(id: &[u8; ID]) {
        let _ = KeyCredentialManager::DeleteAsync(&nom(id)).and_then(|op| op.join());
    }
}

/// Ouvre par Windows Hello : signature du défi (geste), puis clé maître. `Ok(None)` : annulé.
pub fn ouvrir_hello(chemin: &Path) -> Result<Option<Coffre>, String> {
    let e = lire_entete(chemin)?;
    let Some(id) = id_hello(&e.hello) else {
        return Err(tr!("Windows Hello n’est pas activé pour ce coffre").to_string());
    };
    let Some(sig) = hello::signer(&id, false)? else { return Ok(None) };
    let cle = ouvrir_enveloppe_hello(&e.hello, e.kdf, &e.sel, &sig).ok_or_else(|| tr!("Windows Hello : la clé ne correspond pas à ce coffre — utilise le mot de passe").to_string())?;
    e.ouvrir(chemin, cle).map(Some).ok_or_else(|| tr!("Ce fichier n’est pas un coffre, ou il est abîmé").to_string())
}

// ---------- Coffre ouvert : un seul, partagé avec la fermeture d'urgence ----------

/// Coffre ouvert et état d'écriture. Global pour que la fermeture au verrouillage du PC ou à la
/// mise en veille (procédure de fenêtre) l'efface tout de suite, sans attendre une image.
pub struct Ouvert {
    pub coffre: Coffre,
    /// Modifié depuis la dernière écriture lancée.
    pub modifie: bool,
    generation: u64,
}

pub static OUVERT: std::sync::Mutex<Option<Ouvert>> = std::sync::Mutex::new(None);
/// Tests qui utilisent le coffre ouvert global : un à la fois.
#[cfg(test)]
pub static TEST_OUVERT: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// Écritures en arrière-plan, l'une après l'autre ; la plus récente gagne.
static ECRITURE: std::sync::Mutex<u64> = std::sync::Mutex::new(0);
/// Numéro de la dernière version à écrire. Ne repart jamais de zéro : un coffre refermé puis
/// rouvert verrait ses écritures prises pour de vieilles versions, et ignorées sans un mot.
static VERSION: AtomicU64 = AtomicU64::new(0);

fn version_suivante() -> u64 {
    VERSION.fetch_add(1, Ordering::SeqCst) + 1
}
/// Dernière erreur d'écriture (affichée par l'interface).
pub static ERREUR: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub fn ouvert() -> std::sync::MutexGuard<'static, Option<Ouvert>> {
    OUVERT.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn est_ouvert() -> bool {
    ouvert().is_some()
}

pub fn installer(c: Coffre) {
    *ouvert() = Some(Ouvert { coffre: c, modifie: false, generation: 0 });
    toucher();
    lancer_veilleur();
}

// ---------- Fermeture après inactivité : un fil à part, même fenêtre réduite ----------

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
static DEBUT: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
/// Dernière activité, en ms depuis `DEBUT`.
static ACTIVITE: AtomicU64 = AtomicU64::new(0);
/// Délai d'inactivité avant fermeture, en secondes (réglage de l'utilisateur).
pub static LIMITE_S: AtomicU64 = AtomicU64::new(300);
static VEILLEUR: AtomicBool = AtomicBool::new(false);
/// Le coffre vient d'être refermé pour inactivité (message à afficher).
pub static FERME_INACTIF: AtomicBool = AtomicBool::new(false);

fn maintenant_ms() -> u64 {
    DEBUT.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

/// L'utilisateur a fait quelque chose (clavier, souris) : le délai repart de zéro.
pub fn toucher() {
    ACTIVITE.store(maintenant_ms(), Ordering::Relaxed);
}

/// Un seul fil, qui vit tant qu'un coffre est ouvert : il le referme après `LIMITE_S` sans
/// activité. Indépendant des images (une fenêtre réduite n'est plus redessinée).
fn lancer_veilleur() {
    if VEILLEUR.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| loop {
        std::thread::sleep(std::time::Duration::from_secs(2));
        if est_ouvert() {
            let inactif = maintenant_ms().saturating_sub(ACTIVITE.load(Ordering::Relaxed));
            if inactif >= LIMITE_S.load(Ordering::Relaxed) * 1000 {
                fermer();
                FERME_INACTIF.store(true, Ordering::SeqCst);
                FERMER.store(true, Ordering::SeqCst);
            }
            continue;
        }
        VEILLEUR.store(false, Ordering::SeqCst);
        // (un coffre rouvert juste à cet instant reprend ce fil plutôt que d'en attendre un autre)
        if !est_ouvert() || VEILLEUR.swap(true, Ordering::SeqCst) {
            return;
        }
    });
}

impl Coffre {
    /// Copie pour une écriture en arrière-plan (effacée à la fin, comme l'original).
    fn copie(&self) -> Coffre {
        Coffre {
            chemin: self.chemin.clone(),
            cle: self.cle.clone(),
            kdf: self.kdf,
            sel: self.sel,
            enveloppe_mdp: self.enveloppe_mdp,
            hello: self.hello.clone(),
            contenu: self.contenu.clone(),
        }
    }
}

/// Change le mot de passe du coffre ouvert. Argon2id (~0,5 s) tourne **hors** du verrou, pour ne
/// jamais bloquer l'interface. Windows Hello est désactivé (son enveloppe dépend du sel).
pub fn changer_mdp_ouvert(nouveau: &str) -> Result<(), String> {
    let (cle, kdf) = {
        let g = ouvert();
        let o = g.as_ref().ok_or_else(|| tr!("Coffre fermé").to_string())?;
        (o.coffre.cle.clone(), o.coffre.kdf)
    };
    let (sel, env) = envelopper(&cle, nouveau, kdf)?;
    let mut g = ouvert();
    let o = g.as_mut().ok_or_else(|| tr!("Coffre fermé").to_string())?;
    if *o.coffre.cle != *cle {
        return Err(tr!("Coffre fermé").to_string());
    }
    let ancien = (o.coffre.sel, o.coffre.enveloppe_mdp, std::mem::take(&mut o.coffre.hello));
    (o.coffre.sel, o.coffre.enveloppe_mdp) = (sel, env);
    if let Err(e) = ecrire_maintenant(o) {
        (o.coffre.sel, o.coffre.enveloppe_mdp, o.coffre.hello) = ancien;
        return Err(e);
    }
    drop(g);
    if let Some(id) = id_hello(&ancien.2) {
        hello::supprimer(&id);
    }
    Ok(())
}

/// Écrit tout de suite (fil appelant), en passant devant les écritures en arrière-plan plus
/// anciennes : elles ne peuvent plus remettre une version périmée (ancien mot de passe…).
fn ecrire_maintenant(o: &mut Ouvert) -> Result<(), String> {
    let mut fait = ECRITURE.lock().unwrap_or_else(|e| e.into_inner());
    o.generation = version_suivante();
    o.coffre.enregistrer()?;
    o.modifie = false;
    *fait = o.generation;
    Ok(())
}

/// Lance l'écriture des modifications sur un thread (chiffrement compris).
pub fn enregistrer_plus_tard() {
    let mut g = ouvert();
    let Some(o) = g.as_mut().filter(|o| o.modifie) else { return };
    o.modifie = false;
    o.generation = version_suivante();
    let (copie, numero) = (o.coffre.copie(), o.generation);
    drop(g);
    let occupe = crate::occupe::Occupe::du_coffre();
    std::thread::spawn(move || {
        let _occupe = occupe;
        let mut fait = ECRITURE.lock().unwrap_or_else(|e| e.into_inner());
        if *fait >= numero {
            return; // une version plus récente est déjà écrite
        }
        match copie.enregistrer() {
            Ok(()) => *fait = numero,
            Err(e) => {
                drop(fait);
                // à réécrire plus tard (ou à la fermeture)
                if let Some(o) = ouvert().as_mut().filter(|o| o.generation == numero) {
                    o.modifie = true;
                }
                *ERREUR.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
            }
        }
    });
}

/// Active Windows Hello pour le coffre ouvert : crée la clé Hello, signe le défi (gestes demandés
/// par Windows, **hors** du verrou), puis enveloppe la clé maître. `Ok(false)` : annulé.
pub fn activer_hello_ouvert() -> Result<bool, String> {
    let (cle, kdf, sel) = {
        let g = ouvert();
        let o = g.as_ref().ok_or_else(|| tr!("Coffre fermé").to_string())?;
        (o.coffre.cle.clone(), o.coffre.kdf, o.coffre.sel)
    };
    let id = alea::<ID>()?;
    let Some(sig) = hello::signer(&id, true)? else { return Ok(false) };
    let env = envelopper_hello(&cle, kdf, &sel, &id, &sig)?;
    let mut g = ouvert();
    let o = g.as_mut().filter(|o| *o.coffre.cle == *cle && o.coffre.sel == sel).ok_or_else(|| tr!("Coffre fermé").to_string())?;
    let ancien = std::mem::replace(&mut o.coffre.hello, env);
    if let Err(e) = ecrire_maintenant(o) {
        o.coffre.hello = ancien;
        drop(g);
        hello::supprimer(&id);
        return Err(e);
    }
    drop(g);
    if let Some(vieux) = id_hello(&ancien) {
        hello::supprimer(&vieux);
    }
    Ok(true)
}

/// Retire Windows Hello du coffre ouvert (et sa clé Hello) : seul le mot de passe ouvre.
pub fn desactiver_hello_ouvert() -> Result<(), String> {
    let mut g = ouvert();
    let o = g.as_mut().ok_or_else(|| tr!("Coffre fermé").to_string())?;
    let ancien = std::mem::take(&mut o.coffre.hello);
    if let Err(e) = ecrire_maintenant(o) {
        o.coffre.hello = ancien;
        return Err(e);
    }
    drop(g);
    if let Some(id) = id_hello(&ancien) {
        hello::supprimer(&id);
    }
    Ok(())
}

/// Ferme le coffre : écrit ce qui reste (sur ce fil), puis efface la clé et le contenu.
/// Depuis la procédure de fenêtre (veille), `try` : si le verrou est pris, l'interface fermera.
pub fn fermer() {
    let mut g = ouvert();
    if let Some(mut o) = g.take() {
        if o.modifie {
            if let Err(e) = ecrire_maintenant(&mut o) {
                *ERREUR.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
            }
        }
    } // ← `Zeroizing` et `ZeroizeOnDrop` effacent la clé et le texte ici
}

/// Demande de fermeture venue de la veille ou du verrouillage, si le verrou était pris.
pub static FERMER: AtomicBool = AtomicBool::new(false);

/// Fermeture automatique au verrouillage de la session et à la mise en veille : messages
/// `WM_WTSSESSION_CHANGE` et `WM_POWERBROADCAST` de la fenêtre principale.
pub mod veille {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::RemoteDesktop::{NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{PBT_APMSUSPEND, WM_POWERBROADCAST, WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK};

    unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, _: usize) -> LRESULT {
        if (msg == WM_WTSSESSION_CHANGE && wp as u32 == WTS_SESSION_LOCK) || (msg == WM_POWERBROADCAST && wp as u32 == PBT_APMSUSPEND) {
            // même fil que l'interface : si le coffre est en cours d'usage, l'image suivante ferme
            if super::OUVERT.try_lock().is_ok() {
                super::fermer();
            } else {
                super::FERMER.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
        unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
    }

    pub fn surveiller(hwnd: isize) {
        let h = hwnd as HWND;
        // SAFETY : fenêtre principale vivante jusqu'à la fin du programme.
        unsafe {
            WTSRegisterSessionNotification(h, NOTIFY_FOR_THIS_SESSION);
            SetWindowSubclass(h, Some(proc_), 0xC0FF, 0);
        }
    }
}

/// Copie un secret : exclu de l'historique du presse-papiers, du nuage et des gestionnaires de
/// presse-papiers (Mémoire), puis effacé après `secondes` s'il est toujours là.
pub fn copier_secret(texte: &str, secondes: u64) -> bool {
    use std::ptr::{copy_nonoverlapping, null_mut};
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
    use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
    unsafe fn mettre(fmt: u32, b: &[u8]) {
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, b.len().max(1));
            if h.is_null() {
                return;
            }
            let p = GlobalLock(h) as *mut u8;
            if !p.is_null() {
                copy_nonoverlapping(b.as_ptr(), p, b.len());
                GlobalUnlock(h);
                SetClipboardData(fmt, h);
            }
        }
    }
    let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let utf16 = Zeroizing::new(texte.encode_utf16().chain(Some(0)).flat_map(|u| u.to_le_bytes()).collect::<Vec<u8>>());
    // SAFETY : presse-papiers ouvert et refermé ici ; mémoire globale cédée à Windows.
    let seq = unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return false;
        }
        EmptyClipboard();
        mettre(RegisterClipboardFormatW(w("ExcludeClipboardContentFromMonitorProcessing").as_ptr()), &[0]);
        mettre(RegisterClipboardFormatW(w("CanIncludeInClipboardHistory").as_ptr()), &0u32.to_le_bytes());
        mettre(RegisterClipboardFormatW(w("CanUploadToCloudClipboard").as_ptr()), &0u32.to_le_bytes());
        mettre(CF_UNICODETEXT as u32, &utf16);
        CloseClipboard();
        GetClipboardSequenceNumber()
    };
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(secondes));
        // SAFETY : idem ; on ne vide que si personne n'a copié autre chose entre-temps.
        unsafe {
            if GetClipboardSequenceNumber() == seq && OpenClipboard(null_mut()) != 0 {
                if GetClipboardSequenceNumber() == seq {
                    EmptyClipboard();
                }
                CloseClipboard();
            }
        }
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Accès réservés aux tests (l'appli passe par `changer_mdp_ouvert` et `hello_ouvert`).
    impl Coffre {
    /// Nouveau mot de passe (nouveau sel ; la clé maître et le contenu ne changent pas).
    pub fn changer_mdp(&mut self, nouveau: &str) -> Result<(), String> {
        let (sel, env) = envelopper(&self.cle, nouveau, self.kdf)?;
        self.remplacer_enveloppe(sel, env)
    }
    fn remplacer_enveloppe(&mut self, sel: [u8; SEL], env: [u8; NONCE + ENVELOPPE]) -> Result<(), String> {
        let (ancien_sel, ancienne_env, ancien_hello) = (self.sel, self.enveloppe_mdp, self.hello.clone());
        self.sel = sel;
        self.enveloppe_mdp = env;
        // (l'enveloppe Windows Hello dépend du sel : elle est refaite par l'appelant)
        self.hello.clear();
        if let Err(e) = self.enregistrer() {
            (self.sel, self.enveloppe_mdp, self.hello) = (ancien_sel, ancienne_env, ancien_hello);
            return Err(e);
        }
        Ok(())
    }
    /// Windows Hello avec une **signature factice** (le vrai geste ouvrirait une fenêtre).
    pub fn activer_hello(&mut self, signature: &[u8]) -> Result<(), String> {
        self.hello = envelopper_hello(&self.cle, self.kdf, &self.sel, &[7u8; ID], signature)?;
        self.enregistrer()
    }
    pub fn kdf(&self) -> Kdf {
        self.kdf
    }
    }

    /// Paramètres Argon2id réduits pour les tests (le format et les appels sont les mêmes).
    const RAPIDE: Kdf = Kdf { m_kib: 64, t: 1, p: 1 };

    fn dossier(nom: &str) -> PathBuf {
        let d = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("test-coffre-{nom}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn factice() -> Contenu {
        Contenu {
            notes: vec![Note { titre: "Banque".into(), texte: "identifiant : jean.dupont\nmot de passe : Factice-1234!".into() }],
            fichiers: vec![Fichier { nom: "scan.pdf".into(), donnees: vec![0x25, 0x50, 0x44, 0x46, 0, 255] }],
        }
    }

    #[test]
    fn coffre_aller_retour_et_rien_en_clair() {
        let d = dossier("aller");
        let p = d.join("a.coffre");
        let mut c = Coffre::creer_avec(&p, "correct horse", RAPIDE).unwrap();
        c.contenu = factice();
        c.enregistrer().unwrap();
        let brut = std::fs::read(&p).unwrap();
        for secret in ["Factice-1234", "jean.dupont", "Banque", "scan.pdf"] {
            assert!(!brut.windows(secret.len()).any(|w| w == secret.as_bytes()), "{secret} en clair");
        }
        assert!(Coffre::ouvrir_mdp(&p, "mauvais").unwrap().is_none());
        let o = Coffre::ouvrir_mdp(&p, "correct horse").unwrap().unwrap();
        assert_eq!(o.contenu.notes[0].texte, factice().notes[0].texte);
        assert_eq!(o.contenu.fichiers[0].donnees, factice().fichiers[0].donnees);
        assert_eq!(o.kdf(), RAPIDE);
        // pas de fichier temporaire laissé à côté
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn coffre_nonce_neuf_et_falsification_refusee() {
        let d = dossier("falsif");
        let p = d.join("a.coffre");
        let mut c = Coffre::creer_avec(&p, "pw", RAPIDE).unwrap();
        c.contenu = factice();
        c.enregistrer().unwrap();
        let un = std::fs::read(&p).unwrap();
        c.enregistrer().unwrap();
        let deux = std::fs::read(&p).unwrap();
        assert_ne!(un, deux, "nonce réutilisé");
        // un octet changé, n'importe où (en-tête, enveloppe, corps) : refus
        for i in [9, 20, 40, 90, deux.len() - 1] {
            let mut f = deux.clone();
            f[i] ^= 1;
            std::fs::write(&p, &f).unwrap();
            assert!(!matches!(Coffre::ouvrir_mdp(&p, "pw"), Ok(Some(_))), "octet {i} modifié accepté");
        }
        // fichier tronqué ou étranger : erreur propre, pas de panique
        std::fs::write(&p, &deux[..50]).unwrap();
        assert!(Coffre::ouvrir_mdp(&p, "pw").is_err());
        std::fs::write(&p, b"pas un coffre").unwrap();
        assert!(Coffre::ouvrir_mdp(&p, "pw").is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn coffre_changer_mdp_export_et_hello() {
        let d = dossier("mdp");
        let p = d.join("a.coffre");
        let mut c = Coffre::creer_avec(&p, "ancien", RAPIDE).unwrap();
        c.contenu = factice();
        let sig = vec![0xA5u8; 256]; // une signature RSA 2048 fait 256 octets
        c.activer_hello(&sig).unwrap();
        assert!(c.hello_actif() && !c.hello_a_retirer(true));
        // la bonne signature ouvre ; une autre, non (la clé est dans le calcul, pas dans l'appli)
        let e = lire_entete(&p).unwrap();
        let cle = ouvrir_enveloppe_hello(&e.hello, e.kdf, &e.sel, &sig).unwrap();
        assert!(e.ouvrir(&p, cle).is_some());
        let e = lire_entete(&p).unwrap();
        assert!(ouvrir_enveloppe_hello(&e.hello, e.kdf, &e.sel, &[0xA4u8; 256]).is_none());
        // l'enveloppe est liée au sel du coffre
        assert!(ouvrir_enveloppe_hello(&e.hello, e.kdf, &[0u8; SEL], &sig).is_none());
        // Hello inutilisable sur ce PC, ou ancienne enveloppe DPAPI : à retirer
        assert!(c.hello_a_retirer(false));
        c.hello = vec![1, 0, 0, 0, 0xD0, 0x8C, 0x9D, 0xDF]; // début d'un blob DPAPI
        assert!(!c.hello_actif() && c.hello_a_retirer(true) && hello_ancien(&c.hello));
        c.activer_hello(&sig).unwrap();

        c.changer_mdp("nouveau").unwrap();
        assert!(!c.hello_actif(), "l'enveloppe Hello doit être refaite après un changement");
        assert!(Coffre::ouvrir_mdp(&p, "ancien").unwrap().is_none());
        assert!(Coffre::ouvrir_mdp(&p, "nouveau").unwrap().is_some());

        c.activer_hello(&sig).unwrap();
        let x = d.join("export.coffre");
        c.exporter(&x).unwrap();
        assert!(lire_entete(&x).unwrap().hello.is_empty(), "l'export ne garde pas Windows Hello");
        assert_eq!(Coffre::ouvrir_mdp(&x, "nouveau").unwrap().unwrap().contenu.notes.len(), 1);
        assert!(Coffre::creer_avec(&p, "x", RAPIDE).is_err(), "jamais d'écrasement");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn coffre_noms_pieges() {
        for (piege, attendu) in [
            (r"..\..\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup\maj.bat", "maj.bat"),
            (r"C:\Windows\System32\x.dll", "x.dll"),
            ("../../etc/passwd", "passwd"),
            ("facture.pdf\n\n\n..\\x.bat", "x.bat"),
            ("C:x.exe", "Cx.exe"),
            ("rapport.txt:flux", "rapport.txtflux"),
            ("note.txt. . ", "note.txt"),
            ("..", "fichier"),
            (".", "fichier"),
            ("", "fichier"),
            ("dossier\\", "fichier"),
            ("CON", "fichier"),
            ("nul.txt", "fichier"),
            ("COM1.log", "fichier"),
            ("lpt9", "fichier"),
            ("COM10.txt", "COM10.txt"),
            ("com¹.txt", "fichier"),
            ("LPT³", "fichier"),
            ("photo\u{202E}gpj.exe", "photogpj.exe"),
            ("a\u{200B}b\u{FEFF}.txt", "ab.txt"),
            ("console.txt", "console.txt"),
            ("photo de vacances.jpg", "photo de vacances.jpg"),
        ] {
            let n = nom_sur(piege);
            assert_eq!(n, attendu, "{piege:?}");
            assert_eq!(Path::new(&n).file_name().map(|f| f.to_string_lossy().into_owned()), Some(n.clone()), "{piege:?} → {n:?} n'est pas un simple nom");
        }
        // un coffre reçu avec un nom piégé : nettoyé dès la lecture
        let d = dossier("pieges");
        let p = d.join("a.coffre");
        let mut c = Coffre::creer_avec(&p, "pw", RAPIDE).unwrap();
        c.contenu.fichiers.push(Fichier { nom: r"..\..\Startup\maj.bat".into(), donnees: b"echo".to_vec() });
        c.enregistrer().unwrap();
        let o = Coffre::ouvrir_mdp(&p, "pw").unwrap().unwrap();
        assert_eq!(o.contenu.fichiers[0].nom, "maj.bat");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn coffre_parametres_reels() {
        // les vrais paramètres Argon2id sont acceptés par la crate (sans les calculer ici)
        assert!(argon2::Params::new(KDF.m_kib, KDF.t, KDF.p, Some(CLE)).is_ok());
        const { assert!(KDF.m_kib >= 64 * 1024 && KDF.t >= 3) };
    }

    /// Une écriture en arrière-plan plus ancienne ne remet jamais l'ancien mot de passe, quel que
    /// soit l'ordre réel des fils (seul test qui utilise le coffre ouvert global).
    #[test]
    fn coffre_ordre_des_ecritures() {
        let _seul = TEST_OUVERT.lock().unwrap_or_else(|e| e.into_inner());
        let d = dossier("ordre");
        let p = d.join("a.coffre");
        for _ in 0..20 {
            let _ = std::fs::remove_file(&p);
            let c = Coffre::creer_avec(&p, "ancien", RAPIDE).unwrap();
            installer(c);
            {
                let mut g = ouvert();
                let o = g.as_mut().unwrap();
                o.coffre.contenu = factice();
                o.modifie = true;
            }
            enregistrer_plus_tard(); // copie avec l'ancienne enveloppe, écrite par un fil
            changer_mdp_ouvert("nouveau").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(30));
            fermer();
            let _e = ECRITURE.lock().unwrap(); // attend le fil d'écriture
            assert!(Coffre::ouvrir_mdp(&p, "ancien").unwrap().is_none(), "ancien mot de passe remis par une écriture périmée");
            assert_eq!(Coffre::ouvrir_mdp(&p, "nouveau").unwrap().unwrap().contenu.notes.len(), 1);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Coffre refermé puis rouvert : ses enregistrements suivants arrivent aussi sur le disque.
    #[test]
    fn coffre_rouvert_enregistre_encore() {
        let _seul = TEST_OUVERT.lock().unwrap_or_else(|e| e.into_inner());
        let d = dossier("rouvert");
        let p = d.join("a.coffre");
        installer(Coffre::creer_avec(&p, "pw", RAPIDE).unwrap());
        let ajouter = || {
            let mut g = ouvert();
            let o = g.as_mut().unwrap();
            o.coffre.contenu.notes.push(factice().notes.remove(0));
            o.modifie = true;
            drop(g);
            enregistrer_plus_tard();
            // (laisse au fil d'écriture le temps de passer)
            let t = std::time::Instant::now();
            let n = ouvert().as_ref().unwrap().coffre.contenu.notes.len();
            while Coffre::ouvrir_mdp(&p, "pw").unwrap().unwrap().contenu.notes.len() < n && t.elapsed().as_secs() < 5 {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        (0..3).for_each(|_| ajouter());
        fermer();
        installer(Coffre::ouvrir_mdp(&p, "pw").unwrap().unwrap());
        for n in 4..=6 {
            ajouter();
            // lu sur le disque, coffre encore ouvert : c'est ce qu'un plantage laisserait
            assert_eq!(Coffre::ouvrir_mdp(&p, "pw").unwrap().unwrap().contenu.notes.len(), n);
        }
        fermer();
        let _ = std::fs::remove_dir_all(&d);
    }
}
