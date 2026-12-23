//! Miniatures décodées en tâche de fond : l'interface ne bloque jamais.
//! Images (PNG, JPEG, WebP, AVIF, TIFF, SVG, PSD, HEIC via WIC…) : décodeurs du socle, avec
//! cache disque QOI (%LOCALAPPDATA%\Explorateur\miniatures). Le reste (vidéos, PDF, Office, PSD, HEIC, pochettes MP3…) :
//! le fournisseur de miniatures de Windows, exactement comme l'Explorateur.
use crossbeam_channel::{unbounded, Receiver};
use egui::{ColorImage, TextureHandle, TextureOptions};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

type Key = (PathBuf, u32);

enum Slot {
    Pending,
    /// (texture, octets, dernière image où elle a servi)
    Ready(TextureHandle, usize, u64),
    Failed,
}

/// Les textures vivent en RAM (rendu CPU) : au-delà, celles qui n'ont pas servi depuis le plus
/// longtemps partent. (Une page de grille en plein écran : 40 à 90 Mo.)
const MAX_OCTETS: usize = 128 << 20;
/// Fichiers sans miniature retenus au plus.
const MAX_CASES: usize = 20_000;
/// Côtés demandés par l'interface (liste et grille, grande grille et aperçu, plein écran).
const COTES: [u32; 3] = [320, 640, 1600];
/// Demandes en attente au plus : au-delà (défilement rapide), les plus anciennes sont oubliées
/// et seront redemandées si elles reviennent à l'écran.
const MAX_QUEUE: usize = 200;

/// Pile de demandes : les workers prennent **la plus récente** (ce qui est à l'écran maintenant).
type Queue = Arc<(Mutex<VecDeque<Key>>, Condvar)>;

pub struct Thumbs {
    queue: Queue,
    rx: Receiver<(Key, Option<ColorImage>)>,
    cache: HashMap<Key, Slot>,
    octets: usize,
    image: u64,
}

impl Thumbs {
    pub fn new(ctx: &egui::Context) -> Self {
        let queue: Queue = Arc::new((Mutex::new(VecDeque::new()), Condvar::new()));
        let (res_tx, rx) = unbounded();
        let disk = socle::images::DiskCache::for_app(crate::app::app_name());
        // Ménage du cache disque (500 Mo max), sans retarder le démarrage.
        let d2 = disk.clone();
        std::thread::spawn(move || {
            let _ = d2.prune(500 * 1024 * 1024);
        });
        let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 4);
        for _ in 0..workers {
            let queue = queue.clone();
            let res_tx = res_tx.clone();
            let ctx = ctx.clone();
            let disk = disk.clone();
            std::thread::spawn(move || {
                #[cfg(windows)]
                unsafe {
                    let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
                }
                loop {
                    let key = {
                        let (lock, cv) = &*queue;
                        let Ok(mut q) = lock.lock() else { break };
                        loop {
                            if let Some(k) = q.pop_back() {
                                break k;
                            }
                            q = match cv.wait(q) {
                                Ok(q) => q,
                                Err(_) => return,
                            };
                        }
                    };
                    let img = decode(&key.0, key.1, &disk);
                    if res_tx.send((key, img)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            });
        }
        Thumbs { queue, rx, cache: HashMap::new(), octets: 0, image: 0 }
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        self.image += 1;
        while let Ok((key, img)) = self.rx.try_recv() {
            // Demande abandonnée entre-temps (cache vidé) : on jette.
            if !matches!(self.cache.get(&key), Some(Slot::Pending)) {
                continue;
            }
            let slot = match img {
                Some(img) => {
                    let name = format!("thumb:{}:{}", key.0.display(), key.1);
                    // Petites images (pixel art) : agrandies sans flou
                    let opts = if img.size[0].max(img.size[1]) <= 128 { TextureOptions::NEAREST } else { TextureOptions::LINEAR };
                    let octets = img.size[0] * img.size[1] * 4;
                    self.octets += octets;
                    Slot::Ready(ctx.load_texture(name, img, opts), octets, self.image)
                }
                None => Slot::Failed,
            };
            self.cache.insert(key, slot);
        }
        self.alleger();
    }

    /// Garde les plus récentes sous le plafond (jamais celles de l'image en cours ou d'avant).
    fn alleger(&mut self) {
        if self.cache.len() > MAX_CASES {
            self.cache.retain(|_, s| !matches!(s, Slot::Failed));
        }
        if self.octets <= MAX_OCTETS {
            return;
        }
        let mut vieilles: Vec<(u64, usize, Key)> = self.cache.iter().filter_map(|(k, s)| if let Slot::Ready(_, o, vu) = s { (*vu + 1 < self.image).then(|| (*vu, *o, k.clone())) } else { None }).collect();
        vieilles.sort_unstable_by_key(|v| v.0);
        for (_, octets, k) in vieilles {
            // (un peu de marge : pas un tri à chaque image)
            if self.octets <= MAX_OCTETS / 8 * 7 {
                break;
            }
            self.cache.remove(&k);
            self.octets -= octets;
        }
    }

    /// Renvoie la miniature si prête, sinon la demande.
    pub fn get(&mut self, path: &Path, size: u32) -> Option<TextureHandle> {
        let key = (path.to_path_buf(), size);
        match self.cache.get_mut(&key) {
            Some(Slot::Ready(t, _, vu)) => {
                *vu = self.image;
                Some(t.clone())
            }
            Some(_) => None,
            None => {
                self.cache.insert(key.clone(), Slot::Pending);
                let (lock, cv) = &*self.queue;
                if let Ok(mut q) = lock.lock() {
                    q.push_back(key);
                    while q.len() > MAX_QUEUE {
                        if let Some(old) = q.pop_front() {
                            self.cache.remove(&old); // plus « en attente » : redemandée si revue
                        }
                    }
                }
                cv.notify_one();
                None
            }
        }
    }

    pub fn invalidate(&mut self, path: &Path) {
        for c in COTES {
            if let Some(Slot::Ready(_, octets, _)) = self.cache.remove(&(path.to_path_buf(), c)) {
                self.octets -= octets;
            }
        }
    }
}

pub(crate) fn decode(path: &Path, size: u32, disk: &socle::images::DiskCache) -> Option<ColorImage> {
    if socle::images::is_supported(path) {
        if let Ok(img) = socle::images::thumbnail_cached(disk, path, size, &socle::Cancel::new()) {
            return Some(socle::images::to_color_image(&img));
        }
    }
    #[cfg(windows)]
    {
        shell_thumb(path, size)
    }
    #[cfg(not(windows))]
    None
}

/// Miniature fournie par Windows (IShellItemImageFactory). Pas d'icône générique :
/// seulement une vraie miniature, sinon `None`.
#[cfg(windows)]
fn shell_thumb(path: &Path, size: u32) -> Option<ColorImage> {
    shell_image(path, size, false)
}

/// Icône Windows d'un fichier ou d'un dossier (celle de l'Explorateur), `size` px.
#[cfg(windows)]
pub fn shell_icon(path: &Path, size: u32) -> Option<ColorImage> {
    shell_image(path, size, true)
}

/// Image du Shell (IShellItemImageFactory) : miniature seule, ou icône seule.
#[cfg(windows)]
fn shell_image(path: &Path, size: u32, icon: bool) -> Option<ColorImage> {
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC,
    };
    use windows::Win32::UI::Shell::{
        IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY, SIIGBF_THUMBNAILONLY,
    };
    use windows::core::HSTRING;
    unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None).ok()?;
        let flags = if icon { SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK } else { SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK };
        let hbmp = factory.GetImage(SIZE { cx: size as i32, cy: size as i32 }, flags).ok()?;
        let mut bm = BITMAP::default();
        GetObjectW(hbmp.into(), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut BITMAP as *mut _));
        let (w, h) = (bm.bmWidth, bm.bmHeight.abs());
        if w <= 0 || h <= 0 || w > 4096 || h > 4096 {
            let _ = DeleteObject(hbmp.into());
            return None;
        }
        let mut bi = BITMAPINFO::default();
        bi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // de haut en bas
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let hdc = GetDC(None);
        let lines = GetDIBits(hdc, hbmp, 0, h as u32, Some(buf.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
        ReleaseDC(None, hdc);
        let _ = DeleteObject(hbmp.into());
        if lines == 0 {
            return None;
        }
        // BGRA → RGBA. Beaucoup de miniatures (vidéos, JPEG) ont un alpha à 0 : opaques en vrai.
        let no_alpha = buf.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
        for px in buf.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
            if no_alpha {
                px[3] = 255;
            }
        }
        let sz = [w as usize, h as usize];
        Some(if no_alpha { ColorImage::from_rgba_unmultiplied(sz, &buf) } else { ColorImage::from_rgba_premultiplied(sz, &buf) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Au-delà du plafond, les moins récentes partent ; jamais celles à l'écran.
    #[test]
    fn plafond_en_octets() {
        let ctx = egui::Context::default();
        let mut t = Thumbs::new(&ctx);
        let tex = ctx.load_texture("t", egui::ColorImage::new([1, 1], vec![egui::Color32::BLACK]), Default::default());
        let mo = 1 << 20;
        for i in 0..300u64 {
            t.image = i;
            t.cache.insert((PathBuf::from(format!("{i}")), 320), Slot::Ready(tex.clone(), mo, i));
            t.octets += mo;
            t.alleger();
            assert!(t.octets <= MAX_OCTETS + mo && t.cache.contains_key(&(PathBuf::from(format!("{i}")), 320)));
        }
        assert_eq!(t.octets, t.cache.len() * mo);
        assert!(t.cache.len() > 100, "pas tout d'un coup : {}", t.cache.len());
        // tout est à l'écran : rien ne part
        t.cache.values_mut().for_each(|s| if let Slot::Ready(_, _, vu) = s { *vu = 300 });
        (t.image, t.octets) = (300, MAX_OCTETS * 2);
        let n = t.cache.len();
        t.alleger();
        assert_eq!(t.cache.len(), n);
    }
}
