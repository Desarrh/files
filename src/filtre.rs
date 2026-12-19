//! Recherche à filtres : `type:image ext:png,jpg size:>10mb dm:7d rapport*` (voir README).
//! Le reste du texte se cherche comme avant (flou dans le dossier, sous-chaîne ailleurs). Un nom
//! Windows ne contient jamais « : » ni `*` `?` : ces mots ne peuvent pas être des noms.
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Type {
    Dossier,
    Fichier,
    Image,
    Video,
    Audio,
    Doc,
    Archive,
    Code,
    App,
}

/// Noms acceptés (français et anglais) ; le début suffit (`type:im`).
const TYPES: [(&str, Type); 20] = [
    ("dossier", Type::Dossier),
    ("folder", Type::Dossier),
    ("dir", Type::Dossier),
    ("fichier", Type::Fichier),
    ("file", Type::Fichier),
    ("image", Type::Image),
    ("photo", Type::Image),
    ("video", Type::Video),
    ("vidéo", Type::Video),
    ("audio", Type::Audio),
    ("son", Type::Audio),
    ("musique", Type::Audio),
    ("music", Type::Audio),
    ("document", Type::Doc),
    ("archive", Type::Archive),
    ("zip", Type::Archive),
    ("code", Type::Code),
    ("app", Type::App),
    ("programme", Type::App),
    ("program", Type::App),
];

impl Type {
    fn contient(self, ext: &str, dossier: bool) -> bool {
        if dossier || self == Type::Dossier {
            return dossier && self == Type::Dossier;
        }
        match self {
            Type::Dossier | Type::Fichier => self == Type::Fichier,
            Type::Image => crate::fsx::is_image_ext(ext),
            Type::Video => ext != "ts" && crate::fsx::is_video_ext(ext), // (.ts : TypeScript, bien plus courant)
            Type::Audio => matches!(ext, "mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "wma" | "opus" | "aiff" | "mid"),
            Type::Doc => matches!(ext, "pdf" | "doc" | "docx" | "odt" | "rtf" | "txt" | "md" | "xls" | "xlsx" | "ods" | "csv" | "ppt" | "pptx" | "odp" | "epub"),
            Type::Archive => matches!(ext, "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "cab" | "iso"),
            Type::Code => matches!(
                ext,
                "rs" | "py" | "js" | "mjs" | "ts" | "tsx" | "jsx" | "c" | "h" | "cpp" | "hpp" | "cs" | "java" | "go" | "rb" | "php" | "lua" | "kt" | "swift" | "dart"
                    | "sql" | "sh" | "ps1" | "bat" | "html" | "css" | "scss" | "vue" | "svelte" | "json" | "toml" | "yaml" | "yml" | "xml" | "gd" | "glsl" | "hlsl" | "wgsl"
            ),
            Type::App => matches!(ext, "exe" | "msi" | "msix" | "appx" | "lnk"),
        }
    }
}

/// Bornes comprises.
type Plage = (u64, u64);

#[derive(Clone, Default, Debug)]
pub struct Filtre {
    /// Texte libre, en minuscules.
    pub texte: String,
    /// Motifs à jokers (nom entier), en minuscules.
    jokers: Vec<String>,
    types: Vec<Type>,
    exts: Vec<String>,
    taille: Option<Plage>,
    /// Secondes Unix.
    date: Option<Plage>,
    /// Une valeur incompréhensible (`size:abc`) ne trouve rien, plutôt que tout.
    faux: bool,
}

/// Ce qu'on sait d'un élément ; `None` = inconnu, refusé par le filtre qui en a besoin.
pub struct Element<'a> {
    pub nom: &'a str,
    pub dossier: bool,
    pub taille: Option<u64>,
    pub date: Option<u64>,
}

pub fn secondes(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

impl Filtre {
    pub fn lire(saisie: &str) -> Filtre {
        Self::lire_a(saisie, SystemTime::now())
    }

    fn lire_a(saisie: &str, maintenant: SystemTime) -> Filtre {
        let mut f = Filtre::default();
        let mut libres: Vec<&str> = Vec::new();
        let mut filtres = false;
        let bas = saisie.to_lowercase();
        for mot in bas.split_whitespace() {
            let (cle, val) = mot.split_once(':').unwrap_or(("", mot));
            // (valeur pas encore tapée : le filtre attend)
            let vide = val.trim_start_matches(['<', '>', '=']).is_empty();
            let connue = matches!(cle, "type" | "ext" | "size" | "taille" | "dm" | "date");
            filtres |= connue || mot.contains(['*', '?']);
            match cle {
                _ if connue && vide => {}
                "type" => {
                    for v in val.split(',').filter(|v| !v.is_empty()) {
                        match TYPES.iter().find(|t| t.0 == v).or_else(|| TYPES.iter().find(|t| t.0.starts_with(v))) {
                            Some(t) => f.types.push(t.1),
                            None => f.faux = true,
                        }
                    }
                }
                "ext" => f.exts.extend(val.split(',').map(|v| v.trim_start_matches(['*', '.']).to_string()).filter(|v| !v.is_empty())),
                "size" | "taille" => match plage(val, taille) {
                    Some(p) => f.taille = Some(p),
                    None => f.faux = true,
                },
                "dm" | "date" => match dates(val, maintenant) {
                    Some(p) => f.date = Some(p),
                    None => f.faux = true,
                },
                _ if mot.contains(['*', '?']) => f.jokers.push(mot.to_string()),
                _ => libres.push(mot),
            }
        }
        // sans aucun filtre : la saisie telle quelle (espaces compris), comme avant
        f.texte = if filtres { libres.join(" ") } else { bas.trim().to_string() };
        f
    }

    /// Aucun filtre ni joker : une recherche ordinaire.
    pub fn simple(&self) -> bool {
        self.jokers.is_empty() && self.types.is_empty() && self.exts.is_empty() && self.taille.is_none() && self.date.is_none() && !self.faux
    }

    pub fn vide(&self) -> bool {
        self.simple() && self.texte.is_empty()
    }

    pub fn par_taille(&self) -> Option<(u64, u64)> {
        self.taille
    }
    pub fn par_date(&self) -> Option<(u64, u64)> {
        self.date
    }

    #[allow(dead_code)] // (affichage à venir)
    /// Partie du nom à surligner : le texte, sinon le plus long morceau d'un motif.
    pub fn surligne(&self) -> &str {
        if self.texte.is_empty() { self.morceau() } else { &self.texte }
    }

    /// Plus long morceau fixe des motifs (pour chercher vite).
    pub fn morceau(&self) -> &str {
        self.jokers.iter().flat_map(|j| j.split(['*', '?'])).max_by_key(|m| m.len()).unwrap_or_default()
    }

    /// Type, extension et motifs : ce qui se voit dans le nom (en minuscules).
    pub fn nom_convient(&self, nom: &str, dossier: bool) -> bool {
        if self.faux {
            return false;
        }
        if !self.types.is_empty() || !self.exts.is_empty() {
            let ext = if dossier { "" } else { nom.rsplit_once('.').filter(|e| !e.0.is_empty()).map_or("", |e| e.1) };
            if !self.types.is_empty() && !self.types.iter().any(|t| t.contient(ext, dossier)) {
                return false;
            }
            if !self.exts.is_empty() && (dossier || !self.exts.iter().any(|e| e == ext)) {
                return false;
            }
        }
        self.jokers.iter().all(|j| joker(j.as_bytes(), nom.as_bytes()))
    }

    /// Tous les filtres, sauf le texte libre.
    pub fn convient(&self, e: &Element) -> bool {
        let dans = |p: Option<Plage>, v: Option<u64>| p.is_none_or(|(a, b)| v.is_some_and(|v| v >= a && v <= b));
        self.nom_convient(e.nom, e.dossier) && dans(self.taille, e.taille) && dans(self.date, e.date)
    }
}

/// `*` = n'importe quoi, `?` = un caractère ; `*.*` et les motifs portent sur le nom entier.
fn joker(m: &[u8], n: &[u8]) -> bool {
    let (mut i, mut j, mut reprise) = (0, 0, None);
    while j < n.len() {
        match m.get(i) {
            Some(b'*') => {
                reprise = Some((i, j));
                i += 1;
            }
            Some(b'?') => {
                // un caractère entier, pas un octet
                j += 1;
                while j < n.len() && n[j] & 0xC0 == 0x80 {
                    j += 1;
                }
                i += 1;
            }
            Some(c) if *c == n[j] => (i, j) = (i + 1, j + 1),
            _ => match reprise {
                Some((a, b)) => {
                    (i, j) = (a + 1, b + 1);
                    reprise = Some((a, b + 1));
                }
                None => return false,
            },
        }
    }
    m[i.min(m.len())..].iter().all(|c| *c == b'*')
}

/// `>a`, `>=a`, `<a`, `<=a`, `a..b` ou `a` seul (= `>=a`).
fn plage(v: &str, lire: impl Fn(&str) -> Option<u64>) -> Option<Plage> {
    if let Some((a, b)) = v.split_once("..") {
        let (a, b) = (if a.is_empty() { 0 } else { lire(a)? }, if b.is_empty() { u64::MAX } else { lire(b)? });
        return Some((a.min(b), a.max(b)));
    }
    Some(if let Some(x) = v.strip_prefix(">=") {
        (lire(x)?, u64::MAX)
    } else if let Some(x) = v.strip_prefix("<=") {
        (0, lire(x)?)
    } else if let Some(x) = v.strip_prefix('>') {
        (lire(x)?.saturating_add(1), u64::MAX)
    } else if let Some(x) = v.strip_prefix('<') {
        (0, lire(x)?.checked_sub(1)?)
    } else {
        (lire(v.trim_start_matches('='))?, u64::MAX)
    })
}

/// Nombre (point ou virgule) et unité.
fn nombre(v: &str) -> Option<(f64, &str)> {
    let i = v.find(|c: char| !c.is_ascii_digit() && c != '.' && c != ',').unwrap_or(v.len());
    Some((v[..i].replace(',', ".").parse().ok()?, &v[i..]))
}

fn taille(v: &str) -> Option<u64> {
    let (n, unite) = nombre(v)?;
    let k = match unite {
        "" | "o" | "b" => 0,
        "k" | "ko" | "kb" => 1,
        "m" | "mo" | "mb" => 2,
        "g" | "go" | "gb" => 3,
        "t" | "to" | "tb" => 4,
        _ => return None,
    };
    Some((n * 1024f64.powi(k)) as u64)
}

/// `7d` = depuis 7 jours, `>7d` = plus vieux ; `2026-12`, `<2026-12-01`, `2026-11-01..2026-11-30`,
/// `today`, `yesterday`. Jours à l'heure du PC.
fn dates(v: &str, maintenant: SystemTime) -> Option<Plage> {
    use chrono::{DateTime, Datelike, Days, Local, Months, NaiveDate, TimeZone};
    let debut = |j: NaiveDate| Local.from_local_datetime(&j.and_hms_opt(0, 0, 0)?).earliest().map(|d| d.timestamp().max(0) as u64);
    let now: DateTime<Local> = maintenant.into();
    let auj = now.date_naive();
    // période nommée ou date : premier et dernier instant
    let periode = |s: &str| -> Option<Plage> {
        let (a, b) = match s {
            "today" | "aujourdhui" | "aujourd'hui" | "aujourd’hui" => (auj, auj + Days::new(1)),
            "yesterday" | "hier" => (auj - Days::new(1), auj),
            _ => {
                let p: Vec<&str> = s.split('-').collect();
                let an: i32 = p[0].parse().ok().filter(|a| (1970..=9999).contains(a))?;
                match p[1..] {
                    [] => (NaiveDate::from_ymd_opt(an, 1, 1)?, NaiveDate::from_ymd_opt(an + 1, 1, 1)?),
                    [m] => {
                        let a = NaiveDate::from_ymd_opt(an, m.parse().ok()?, 1)?;
                        (a, a + Months::new(1))
                    }
                    [m, j] => {
                        let a = NaiveDate::from_ymd_opt(an, m.parse().ok()?, j.parse().ok()?)?;
                        (a, a + Days::new(1))
                    }
                    _ => return None,
                }
            }
        };
        debug_assert!(a.year() >= 1969);
        Some((debut(a)?, debut(b)? - 1))
    };
    let duree = |s: &str| -> Option<u64> {
        let (n, unite) = nombre(s)?;
        let s = match unite {
            "h" => 3600.0,
            "d" | "j" | "" => 86_400.0,
            "w" | "s" | "sem" => 7.0 * 86_400.0,
            "m" | "mo" | "mois" => 30.0 * 86_400.0,
            "y" | "a" | "an" | "ans" => 365.0 * 86_400.0,
            _ => return None,
        };
        Some(secondes(maintenant.checked_sub(Duration::try_from_secs_f64(n * s).ok()?).unwrap_or(UNIX_EPOCH)))
    };
    if let Some((a, b)) = v.split_once("..") {
        return Some((if a.is_empty() { 0 } else { periode(a)?.0 }, if b.is_empty() { u64::MAX } else { periode(b)?.1 }));
    }
    let (op, x) = match v.find(|c| !matches!(c, '<' | '>' | '=')) {
        Some(i) => v.split_at(i),
        None => return None,
    };
    if let Some((a, b)) = periode(x) {
        return match op {
            "" | "=" => Some((a, b)),
            ">" => Some((b + 1, u64::MAX)),
            ">=" => Some((a, u64::MAX)),
            "<" => Some((0, a.checked_sub(1)?)),
            "<=" => Some((0, b)),
            _ => None,
        };
    }
    let t = duree(x)?;
    match op {
        "" | "=" | "<" | "<=" => Some((t, u64::MAX)),
        ">" | ">=" => Some((0, t)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn va(saisie: &str, nom: &str, dossier: bool, taille: u64, age_h: u64) -> bool {
        let now = SystemTime::now();
        let f = Filtre::lire_a(saisie, now);
        f.convient(&Element { nom, dossier, taille: (!dossier).then_some(taille), date: Some(secondes(now) - age_h * 3600) })
    }

    #[test]
    fn filtres() {
        const MO: u64 = 1 << 20;
        for (saisie, nom, dossier, taille, age, attendu) in [
            ("type:image", "a.png", false, 1, 0, true),
            ("type:im", "a.png", false, 1, 0, true),
            ("type:image", "images", true, 0, 0, false),
            ("type:dossier", "images", true, 0, 0, true),
            ("type:folder,video", "a.mp4", false, 1, 0, true),
            ("type:video", "a.ts", false, 1, 0, false),
            ("type:code", "a.ts", false, 1, 0, true),
            ("type:zzz", "a.ts", false, 1, 0, false),
            ("type:", "a.ts", false, 1, 0, true), // en cours de frappe
            ("ext:.rs,toml", "cargo.toml", false, 1, 0, true),
            ("ext:rs", "rs", false, 1, 0, false),
            ("ext:gitignore", ".gitignore", false, 1, 0, false),
            ("size:>10mb", "a", false, 10 * MO, 0, false),
            ("size:>10mb", "a", false, 10 * MO + 1, 0, true),
            ("taille:<1,5ko", "a", false, 1535, 0, true),
            ("taille:<1.5ko", "a", false, 1536, 0, false),
            ("size:1mb..2mb", "a", false, 2 * MO, 0, true),
            ("size:>1", "dossier", true, 0, 0, false),
            ("size:>", "a", false, 0, 0, true),
            ("size:abc", "a", false, 5, 0, false),
            ("dm:7d", "a", false, 1, 24 * 6, true),
            ("dm:7j", "a", false, 1, 24 * 8, false),
            ("dm:>7d", "a", false, 1, 24 * 8, true),
            ("dm:24h", "a", false, 1, 25, false),
            ("dm:today", "a", false, 1, 0, true),
            ("dm:today", "a", false, 1, 25, false),
            ("dm:<2001", "a", false, 1, 0, false),
            ("dm:>=2001-02", "a", false, 1, 0, true),
            ("dm:2001-01-01..", "a", false, 1, 0, true),
            ("dm:2001-13", "a", false, 1, 0, false),
            ("*.rs", "main.rs", false, 1, 0, true),
            ("*.rs", "main.rst", false, 1, 0, false),
            ("rap*20??.p*", "rapport été 2026.pdf", false, 1, 0, true),
            ("?té", "été", false, 1, 0, true),
            ("*a*b", "xaxxab", false, 1, 0, true),
            ("*a*b", "xaxxa", false, 1, 0, false),
            ("ext:rs size:>1kb dm:1d", "a.rs", false, 2000, 2, true),
        ] {
            assert_eq!(va(saisie, nom, dossier, taille, age), attendu, "{saisie} / {nom}");
        }
    }

    #[test]
    fn texte_libre() {
        let f = Filtre::lire("  Mon Rapport ");
        assert!(f.simple() && f.texte == "mon rapport");
        let f = Filtre::lire("mon ext:pdf rapport");
        assert!(!f.simple() && f.texte == "mon rapport" && f.surligne() == "mon rapport");
        assert_eq!(Filtre::lire("ra*pport?.pdf").surligne(), "pport");
        assert!(Filtre::lire("type:").vide());
        assert_eq!(Filtre::lire("foo:bar").texte, "foo:bar");
    }
}
