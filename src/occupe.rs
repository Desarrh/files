//! Travail en cours (copie, suppression, envoi, commit…). Tant qu'il en reste, Copper ne ferme pas
//! Files pour le mettre à jour, et Files ne se ferme pas tout seul après sa propre mise à jour.

use std::sync::atomic::{AtomicUsize, Ordering};

static EN_COURS: AtomicUsize = AtomicUsize::new(0);

/// À garder pendant le travail, y compris dans une file d'attente.
pub struct Occupe(#[allow(dead_code)] socle::copper::Occupe);

impl Occupe {
    pub fn nouveau() -> Self {
        EN_COURS.fetch_add(1, Ordering::SeqCst);
        Occupe(socle::copper::Occupe::nouveau())
    }
}

impl Drop for Occupe {
    fn drop(&mut self) {
        EN_COURS.fetch_sub(1, Ordering::SeqCst);
    }
}

pub fn en_cours() -> bool {
    EN_COURS.load(Ordering::SeqCst) > 0
}
