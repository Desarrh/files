//! « Qui bloque ce fichier ? » : programmes qui utilisent des fichiers, demandés au gestionnaire
//! de redémarrage de Windows (Restart Manager), sans droits admin. Files ne ferme jamais rien.
use std::path::{Path, PathBuf};

/// Opération arrêtée par des fichiers utilisés ailleurs : de quoi l'expliquer et la reprendre.
pub struct Blocage {
    pub fichiers: Vec<PathBuf>,
    /// Vide : utilisé, mais Windows ne dit pas par qui.
    pub programmes: Vec<String>,
    /// Ce qu'il reste à faire.
    pub reprise: crate::ops::Op,
    /// Annulation (Ctrl+Z) arrêtée : ce qui revient dans la pile si on laisse tomber.
    pub annuler: Option<crate::ops::Undo>,
}

/// L'erreur dit-elle que le fichier est utilisé par un autre programme ?
/// (partage refusé, zone verrouillée, fichier projeté en mémoire)
pub fn est_occupe(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(32 | 33 | 1224))
}

/// Fichiers examinés au plus quand un dossier est bloqué.
const MAX: usize = 2000;

/// Noms des programmes qui utilisent ces éléments, sans doublon (bloquant : jamais sur le fil de
/// l'interface). Un dossier : ce qu'il contient (Windows ne sait pas répondre pour un dossier).
pub fn programmes(chemins: &[PathBuf]) -> Vec<String> {
    let mut fichiers: Vec<PathBuf> = Vec::new();
    let mut pile: Vec<PathBuf> = chemins.iter().rev().cloned().collect();
    while let Some(p) = pile.pop() {
        if fichiers.len() >= MAX {
            break;
        }
        match std::fs::symlink_metadata(&p) {
            Ok(m) if m.file_type().is_symlink() => {}
            Ok(m) if m.is_dir() => pile.extend(std::fs::read_dir(&p).into_iter().flatten().flatten().map(|e| e.path())),
            Ok(_) => fichiers.push(p),
            Err(_) => {}
        }
    }
    demander(&fichiers)
}

fn demander(fichiers: &[PathBuf]) -> Vec<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
    use windows_sys::Win32::System::RestartManager::*;
    if fichiers.is_empty() {
        return vec![];
    }
    let larges: Vec<Vec<u16>> = fichiers.iter().map(|f: &PathBuf| Path::as_os_str(f).encode_wide().chain(Some(0)).collect()).collect();
    let ptrs: Vec<*const u16> = larges.iter().map(|v| v.as_ptr()).collect();
    let mut noms: Vec<String> = Vec::new();
    unsafe {
        let (mut session, mut cle) = (0u32, [0u16; CCH_RM_SESSION_KEY as usize + 1]);
        if RmStartSession(&mut session, 0, cle.as_mut_ptr()) != ERROR_SUCCESS {
            return noms;
        }
        if RmRegisterResources(session, ptrs.len() as u32, ptrs.as_ptr(), 0, std::ptr::null(), 0, std::ptr::null()) == ERROR_SUCCESS {
            let mut liste: Vec<RM_PROCESS_INFO> = vec![std::mem::zeroed(); 16];
            for _ in 0..4 {
                let (mut voulus, mut n, mut raison) = (0u32, liste.len() as u32, 0u32);
                let r = RmGetList(session, &mut voulus, &mut n, liste.as_mut_ptr(), &mut raison);
                if r == ERROR_MORE_DATA {
                    liste.resize(voulus as usize + 8, std::mem::zeroed());
                    continue;
                }
                if r == ERROR_SUCCESS {
                    for p in &liste[..n as usize] {
                        let fin = p.strAppName.iter().position(|&c| c == 0).unwrap_or(p.strAppName.len());
                        let nom = String::from_utf16_lossy(&p.strAppName[..fin]);
                        let nom = if nom.trim().is_empty() { format!("PID {}", p.Process.dwProcessId) } else { nom.trim().to_string() };
                        if !noms.contains(&nom) {
                            noms.push(nom);
                        }
                    }
                }
                break;
            }
        }
        RmEndSession(session);
    }
    noms
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::{Op, OpEvent, Ops};
    use std::os::windows::fs::OpenOptionsExt;

    /// Fin d'une opération : erreurs et blocage.
    fn faire(op: Op) -> (Vec<String>, Option<Box<Blocage>>) {
        let ops = Ops::new(&egui::Context::default());
        ops.submit(op);
        loop {
            if let OpEvent::Finished { errors, blocage, .. } = ops.rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap() {
                return (errors, blocage);
            }
        }
    }

    fn dossier(nom: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("files-bloque-{nom}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("src").join("sous")).unwrap();
        std::fs::create_dir_all(d.join("dst")).unwrap();
        for f in ["libre.txt", "pris.txt"] {
            std::fs::write(d.join("src").join("sous").join(f), b"contenu").unwrap();
        }
        d
    }

    /// Le fichier est tenu par ce processus de test, en partage interdit.
    fn tenir(p: &Path) -> std::fs::File {
        std::fs::OpenOptions::new().read(true).share_mode(0).open(p).unwrap()
    }

    #[test]
    fn copie_bloquee_puis_reprise() {
        let d = dossier("copie");
        let pris = d.join("src").join("sous").join("pris.txt");
        let h = tenir(&pris);
        let (err, b) = faire(Op::Copy { srcs: vec![d.join("src")], dst: d.join("dst") });
        let b = b.expect("blocage signalé");
        assert_eq!((err.len(), &b.fichiers), (1, &vec![pris.clone()]), "{err:?}");
        assert!(!b.programmes.is_empty(), "le processus de test est nommé");
        let copie = d.join("dst").join("src").join("sous");
        assert!(copie.join("libre.txt").exists() && !copie.join("pris.txt").exists(), "le reste est copié");
        drop(h);
        let (err, b) = faire(b.reprise);
        assert!(err.is_empty() && b.is_none(), "{err:?}");
        assert_eq!(std::fs::read(copie.join("pris.txt")).unwrap(), b"contenu");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn deplacement_bloque_sans_double() {
        let d = dossier("deplacement");
        let pris = d.join("src").join("sous").join("pris.txt");
        // lisible mais pas déplaçable : l'ancien code copiait puis laissait les deux
        let h = std::fs::OpenOptions::new().read(true).share_mode(1).open(&pris).unwrap();
        for src in [pris.clone(), d.join("src")] {
            let nom = src.file_name().unwrap().to_owned();
            let (err, b) = faire(Op::Move { srcs: vec![src.clone()], dst: d.join("dst") });
            assert!(b.is_some() && err.len() == 1, "{err:?}");
            assert!(src.exists() && !d.join("dst").join(&nom).exists(), "rien en double");
        }
        let (_, b) = faire(Op::Rename(vec![(pris.clone(), pris.with_file_name("autre.txt"))]));
        let b = b.expect("blocage signalé");
        drop(h);
        let (err, _) = faire(b.reprise);
        assert!(err.is_empty() && pris.with_file_name("autre.txt").exists(), "{err:?}");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn corbeille_et_suppression_bloquees() {
        let d = dossier("corbeille");
        let sous = d.join("src").join("sous");
        let h = tenir(&sous.join("pris.txt"));
        let (err, b) = faire(Op::Trash(vec![sous.join("libre.txt"), sous.join("pris.txt")]));
        let b = b.unwrap_or_else(|| panic!("blocage signalé : {err:?}"));
        assert_eq!(b.fichiers, vec![sous.join("pris.txt")]);
        let (_, b) = faire(Op::Delete(vec![sous.join("pris.txt")]));
        let b = b.expect("blocage signalé");
        drop(h);
        let (err, b) = faire(b.reprise);
        assert!(err.is_empty() && b.is_none() && !sous.join("pris.txt").exists(), "{err:?}");
        // une erreur sans rapport n'accuse personne
        let (err, b) = faire(Op::Delete(vec![d.join("absent.txt")]));
        assert!(!err.is_empty() && b.is_none());
        let _ = std::fs::remove_dir_all(d);
    }
}
