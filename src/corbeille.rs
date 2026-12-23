//! La Corbeille de Windows, en un seul endroit : jeter, restaurer, dire pourquoi elle refuse.
//! Pendant les tests, un dossier temporaire prend sa place : la vraie n'est jamais touchée.
use socle::tr;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Met à la Corbeille. En cas d'erreur, une partie peut y être partie quand même.
pub fn jeter(chemins: &[PathBuf]) -> Result<(), String> {
    #[cfg(test)]
    let r = fausse::jeter(chemins);
    #[cfg(not(test))]
    let r = trash::delete_all(chemins);
    r.map_err(|e| {
        let restes: Vec<&PathBuf> = chemins.iter().filter(|p| p.symlink_metadata().is_ok()).collect();
        match restes[..] {
            [] => raison(&e),
            [p] => tr!("{name} : {e}", name = nom(p), e = raison(&e)),
            _ => tr!("{n} élément : {e}|{n} éléments : {e}", n = restes.len(), e = raison(&e)),
        }
    })
}

/// Tout cela tient-il dans la Corbeille ? Non : disque sans Corbeille (clé, réseau), trop gros…
pub fn possible(elements: &[(PathBuf, u64)]) -> bool {
    // (essais : un chemin qui dit « sans-corbeille » tient lieu de clé USB)
    if cfg!(test) {
        return !elements.iter().any(|e| e.0.to_string_lossy().contains("sans-corbeille"));
    }
    crate::doublons::corbeille_possible(elements.iter().map(|(p, t)| (p.as_path(), *t))).is_ok()
}

/// Remet à leur place les éléments jetés à partir de `depuis`.
pub fn restaurer(chemins: &[PathBuf], depuis: SystemTime) -> Result<(), String> {
    #[cfg(test)]
    return fausse::restaurer(chemins, depuis);
    #[cfg(not(test))]
    {
        let depuis = depuis.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let mut voulus: Vec<_> = trash::os_limited::list().map_err(|e| raison(&e))?.into_iter().filter(|it| it.time_deleted >= depuis && chemins.contains(&it.original_parent.join(&it.name))).collect();
        // (le même nom jeté plusieurs fois depuis : la version de ce moment-là, donc la première)
        voulus.sort_by(|a, b| (&a.original_parent, &a.name, a.time_deleted).cmp(&(&b.original_parent, &b.name, b.time_deleted)));
        voulus.dedup_by(|a, b| (&a.original_parent, &a.name) == (&b.original_parent, &b.name));
        if voulus.is_empty() {
            return Err(tr!("introuvable dans la corbeille").into());
        }
        trash::os_limited::restore_all(voulus).map_err(|e| raison(&e))
    }
}

/// Ce que Windows répond, en peu de mots (codes `COPYENGINE_E_*` de `sherrors.h`).
fn raison(e: &trash::Error) -> String {
    match e {
        trash::Error::RestoreCollision { path, .. } => tr!("{name} existe déjà", name = nom(path)),
        trash::Error::Os { code, .. } => match *code as u32 {
            0x8027_0027 | 0x8027_0028 | 0x8007_0020 | 0x8007_0021 => tr!("utilisé par un autre programme").into(),
            0x8027_0021 | 0x8027_0022 | 0x8007_0005 | 0x8027_0002 => tr!("accès refusé").into(),
            0x8027_0023 | 0x8027_0024 | 0x8007_0002 | 0x8007_0003 => tr!("introuvable").into(),
            // Windows effacerait pour de bon : il refuse, rien n'est perdu
            0x8027_0035..=0x8027_003A => tr!("la Corbeille ne peut pas le prendre").into(),
            c => tr!("erreur Windows {code}", code = format!("{c:#010x}")),
        },
        trash::Error::CouldNotAccess { .. } => tr!("introuvable").into(),
        e => e.to_string(),
    }
}

fn nom(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod fausse {
    use super::*;
    use std::sync::Mutex;

    /// Même disque que l'élément (la vraie est aussi propre à chaque disque).
    fn bac(p: &Path) -> PathBuf {
        let b = std::env::temp_dir().join("FilesTest").join("Corbeille");
        if b.components().next() == p.components().next() { b } else { Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join("corbeille-test") }
    }

    /// (place d'origine, place dans la fausse Corbeille, quand)
    static JETES: Mutex<Vec<(PathBuf, PathBuf, SystemTime)>> = Mutex::new(Vec::new());

    pub fn jeter(chemins: &[PathBuf]) -> Result<(), trash::Error> {
        let moi = std::process::id();
        let mut r = Ok(());
        for p in chemins {
            let mut j = JETES.lock().unwrap();
            let bac = bac(p);
            std::fs::create_dir_all(&bac).unwrap();
            let la = bac.join(format!("{moi}-{}", j.len()));
            match std::fs::rename(p, &la) {
                Ok(()) => j.push((p.clone(), la, SystemTime::now())),
                // (mêmes codes que la vraie, vus dans l'audit)
                Err(e) => {
                    let code = match e.raw_os_error() {
                        Some(32 | 33) => 0x8027_0027u32,
                        Some(2 | 3) => 0x8027_0023,
                        _ => 0x8027_0021,
                    };
                    r = Err(trash::Error::Os { code: code as i32, description: e.to_string() });
                }
            }
        }
        r
    }

    pub fn restaurer(chemins: &[PathBuf], depuis: SystemTime) -> Result<(), String> {
        let mut j = JETES.lock().unwrap();
        let la = |i: usize| j[i].2 >= depuis && j[i].1.exists();
        let voulus: Vec<usize> = (0..j.len()).filter(|&i| la(i) && chemins.contains(&j[i].0) && !(0..i).any(|k| la(k) && j[k].0 == j[i].0)).collect();
        if voulus.is_empty() {
            return Err(tr!("introuvable dans la corbeille").into());
        }
        if let Some(i) = voulus.iter().find(|&&i| j[i].0.exists()) {
            return Err(raison(&trash::Error::RestoreCollision { path: j[*i].0.clone(), remaining_items: vec![] }));
        }
        for i in voulus {
            std::fs::rename(&j[i].1, &j[i].0).map_err(|e| e.to_string())?;
            j[i].2 = SystemTime::UNIX_EPOCH;
        }
        Ok(())
    }
}
