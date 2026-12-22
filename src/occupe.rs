//! Travail en cours (copie, suppression, envoi, commit…). Tant qu'il en reste, Copper ne ferme pas
//! Files pour le mettre à jour, Files ne se ferme pas tout seul après sa propre mise à jour, et
//! fermer la dernière fenêtre pose la question (voir `App::fermeture`).

use std::sync::atomic::{AtomicUsize, Ordering};

static EN_COURS: AtomicUsize = AtomicUsize::new(0);
/// Ce que fermer Files couperait : tout, sauf le coffre, écrit de toute façon en fermant.
static A_FINIR: AtomicUsize = AtomicUsize::new(0);

/// À garder pendant le travail, y compris dans une file d'attente.
pub struct Occupe(#[allow(dead_code)] socle::copper::Occupe, bool);

impl Occupe {
    pub fn nouveau() -> Self {
        Self::de(true)
    }

    pub fn du_coffre() -> Self {
        Self::de(false)
    }

    fn de(a_finir: bool) -> Self {
        EN_COURS.fetch_add(1, Ordering::SeqCst);
        A_FINIR.fetch_add(a_finir as usize, Ordering::SeqCst);
        Occupe(socle::copper::Occupe::nouveau(), a_finir)
    }
}

impl Drop for Occupe {
    fn drop(&mut self) {
        EN_COURS.fetch_sub(1, Ordering::SeqCst);
        A_FINIR.fetch_sub(self.1 as usize, Ordering::SeqCst);
    }
}

pub fn en_cours() -> bool {
    EN_COURS.load(Ordering::SeqCst) > 0
}

pub fn a_finir() -> bool {
    A_FINIR.load(Ordering::SeqCst) > 0
}
