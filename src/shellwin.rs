//! Fenêtre inscrite auprès du Shell (`IShellWindows`), comme une fenêtre de l'Explorateur Windows.
//!
//! « Afficher dans le dossier » (Edge, Chrome, beaucoup d'applis) appelle
//! `SHOpenFolderAndSelectItems` (issue #2). Relevé au banc (`banc_selection_lancement`, Windows 11) :
//! - Windows cherche une fenêtre du dossier (`FindWindowSW`, entrées « en attente » comprises) ;
//!   trouvée, il lui demande `IWebBrowserApp` → `HWND`, `Document` → service `SID_SFolderView` →
//!   `IShellView::SelectItem(SVSI_SELECT | DESELECTOTHERS | ENSUREVISIBLE | FOCUSED)`. Sans
//!   `IWebBrowserApp`, l'appel échouait aussitôt en `E_NOINTERFACE` (erreur de la 0.3.3) ;
//! - pas trouvée : il ouvre le dossier (notre verbe par défaut → 2ᵉ instance → nouvel onglet) puis
//!   attend **l'inscription** d'une fenêtre pour ce dossier, 20 s au plus (`E_ABORT`). Il ne revoit pas
//!   les fenêtres déjà inscrites qui changent de dossier (`OnNavigate`) : à chaque dossier on se
//!   réinscrit donc, le dossier déjà connu au moment de l'inscription (`RegisterPending` avec le
//!   thread de la fenêtre, que `Register` reprend sous le même cookie), comme l'Explorateur.
//!
//! Tout tourne sur un thread à part (COM multithread) : l'interface n'attend jamais l'Explorateur
//! Windows, et les appels entrants n'ont pas besoin de la boucle de messages. Toute erreur COM = on
//! continue sans rien afficher.

use crossbeam_channel::{Receiver, Sender, unbounded};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{
    E_NOINTERFACE, E_NOTIMPL, E_POINTER, HWND, LPARAM, LRESULT, POINT, RECT, SHANDLE_PTR, VARIANT_BOOL, VARIANT_FALSE, VARIANT_TRUE, WPARAM,
};
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    DISPATCH_FLAGS, DISPPARAMS, EXCEPINFO, IDispatch, IDispatch_Impl, IServiceProvider, IServiceProvider_Impl,
    IStream, ITypeInfo,
};
use windows::Win32::System::Ole::{IOleWindow_Impl, OLEMENUGROUPWIDTHS};
use windows::Win32::System::Variant::{InitVariantFromBuffer, VARIANT, VariantClear};
use windows::Win32::UI::Controls::{LPFNSVADDPROPSHEETPAGE, TBBUTTON};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    FOLDERSETTINGS, IFolderView, IFolderView_Impl, ILCombine, ILFree, ILGetSize, IShellBrowser, IShellBrowser_Impl,
    IShellView, IShellView_Impl, IShellWindows, IWebBrowser_Impl, IWebBrowserApp, IWebBrowserApp_Impl, SHGetNameFromIDList, SHParseDisplayName, SID_STopLevelBrowser,
    SIGDN_FILESYSPATH, SWC_BROWSER, SWC_EXPLORER, ShellWindows, _SVGIO,
};
use windows::Win32::UI::WindowsAndMessaging::{HMENU, MSG};
use windows::core::{BOOL, BSTR, GUID, HRESULT, Interface, PCWSTR, Ref, Result, implement};

/// Reçoit le chemin complet du fichier que Windows demande de sélectionner.
pub type OnSelect = Arc<dyn Fn(PathBuf) + Send + Sync>;

/// État partagé par les objets COM (appelés depuis les threads RPC).
struct State {
    hwnd: isize,
    /// Dossier annoncé au Shell (le dernier `OnNavigate` réussi).
    folder: Mutex<PathBuf>,
    on_select: OnSelect,
}

/// PIDL libéré automatiquement.
struct Pidl(*mut ITEMIDLIST);
impl Drop for Pidl {
    fn drop(&mut self) {
        unsafe { ILFree(Some(self.0 as *const _)) };
    }
}

fn parse(path: &Path) -> Option<Pidl> {
    let w: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
    unsafe { SHParseDisplayName(PCWSTR(w.as_ptr()), None, &mut pidl, 0, None) }.ok()?;
    (!pidl.is_null()).then_some(Pidl(pidl))
}

/// VARIANT « tableau d'octets » contenant le PIDL (format attendu par `IShellWindows`).
/// À libérer par `VariantClear`.
fn pidl_variant(p: &Pidl) -> Option<VARIANT> {
    unsafe { InitVariantFromBuffer(p.0 as *const _, ILGetSize(Some(p.0 as *const _))) }.ok()
}

impl State {
    /// PIDL relatif au dossier annoncé → chemin complet.
    fn child_path(&self, child: *const ITEMIDLIST) -> Option<PathBuf> {
        if child.is_null() {
            return None;
        }
        let folder = self.folder.lock().ok()?.clone();
        let parent = parse(&folder)?;
        let full = Pidl(unsafe { ILCombine(Some(parent.0 as *const _), Some(child)) });
        if full.0.is_null() {
            return None;
        }
        let name = unsafe { SHGetNameFromIDList(full.0, SIGDN_FILESYSPATH) }.ok()?;
        let s = unsafe { name.to_string() }.ok();
        unsafe { CoTaskMemFree(Some(name.0 as *const _)) };
        s.map(PathBuf::from)
    }

    fn select(&self, child: *const ITEMIDLIST) {
        if let Some(p) = self.child_path(child) {
            (self.on_select)(p);
        }
    }
}

/// Objet inscrit dans `IShellWindows` (« navigateur » en automation, comme une fenêtre de
/// l'Explorateur Windows) ; il sert aussi de `Document`, qui fournit la vue.
#[implement(IWebBrowserApp, IServiceProvider)]
struct Disp(Arc<State>);

/// Le « navigateur » (`IShellBrowser`) : sa fenêtre et sa vue active.
#[implement(IShellBrowser)]
struct Browser(Arc<State>);

/// La vue : seule la sélection compte.
#[implement(IShellView, IFolderView)]
struct View(Arc<State>);

/// Rend `obj` sous l'interface `riid` dans `ppv`.
unsafe fn give(obj: windows::core::IUnknown, riid: *const GUID, ppv: *mut *mut core::ffi::c_void) -> Result<()> {
    unsafe { obj.query(riid, ppv).ok() }
}

impl IDispatch_Impl for Disp_Impl {
    fn GetTypeInfoCount(&self) -> Result<u32> {
        Ok(0)
    }
    fn GetTypeInfo(&self, _: u32, _: u32) -> Result<ITypeInfo> {
        Err(E_NOTIMPL.into())
    }
    fn GetIDsOfNames(&self, _: *const GUID, _: *const PCWSTR, _: u32, _: u32, _: *mut i32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Invoke(&self, _: i32, _: *const GUID, _: u32, _: DISPATCH_FLAGS, _: *const DISPPARAMS, _: *mut VARIANT, _: *mut EXCEPINFO, _: *mut u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

/// Seuls `HWND` et `Document` servent ; le reste n'est là que parce que l'interface l'exige.
impl IWebBrowser_Impl for Disp_Impl {
    fn GoBack(&self) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn GoForward(&self) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn GoHome(&self) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn GoSearch(&self) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn Navigate(&self, _: &BSTR, _: *const VARIANT, _: *const VARIANT, _: *const VARIANT, _: *const VARIANT) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn Refresh(&self) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn Refresh2(&self, _: *const VARIANT) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn Stop(&self) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn Application(&self) -> Result<IDispatch> { Err(E_NOTIMPL.into()) }
    fn Parent(&self) -> Result<IDispatch> { Err(E_NOTIMPL.into()) }
    fn Container(&self) -> Result<IDispatch> { Err(E_NOTIMPL.into()) }
    fn Document(&self) -> Result<IDispatch> { Ok(IWebBrowserApp::from(Disp(self.0.clone())).into()) }
    fn TopLevelContainer(&self) -> Result<VARIANT_BOOL> { Ok(VARIANT_TRUE) }
    fn Type(&self) -> Result<BSTR> { Err(E_NOTIMPL.into()) }
    fn Left(&self) -> Result<i32> { Err(E_NOTIMPL.into()) }
    fn SetLeft(&self, _: i32) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn Top(&self) -> Result<i32> { Err(E_NOTIMPL.into()) }
    fn SetTop(&self, _: i32) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn Width(&self) -> Result<i32> { Err(E_NOTIMPL.into()) }
    fn SetWidth(&self, _: i32) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn Height(&self) -> Result<i32> { Err(E_NOTIMPL.into()) }
    fn SetHeight(&self, _: i32) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn LocationName(&self) -> Result<BSTR> { Err(E_NOTIMPL.into()) }
    fn LocationURL(&self) -> Result<BSTR> { Err(E_NOTIMPL.into()) }
    fn Busy(&self) -> Result<VARIANT_BOOL> { Ok(VARIANT_FALSE) }
}

impl IWebBrowserApp_Impl for Disp_Impl {
    fn Quit(&self) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn ClientToWindow(&self, _: *mut i32, _: *mut i32) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn PutProperty(&self, _: &BSTR, _: &VARIANT) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn GetProperty(&self, _: &BSTR) -> Result<VARIANT> { Err(E_NOTIMPL.into()) }
    fn Name(&self) -> Result<BSTR> { Ok(BSTR::from("Files")) }
    fn HWND(&self) -> Result<SHANDLE_PTR> { Ok(SHANDLE_PTR(self.0.hwnd)) }
    fn FullName(&self) -> Result<BSTR> { Err(E_NOTIMPL.into()) }
    fn Path(&self) -> Result<BSTR> { Err(E_NOTIMPL.into()) }
    fn Visible(&self) -> Result<VARIANT_BOOL> { Ok(VARIANT_TRUE) }
    fn SetVisible(&self, _: VARIANT_BOOL) -> Result<()> { Ok(()) }
    fn StatusBar(&self) -> Result<VARIANT_BOOL> { Err(E_NOTIMPL.into()) }
    fn SetStatusBar(&self, _: VARIANT_BOOL) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn StatusText(&self) -> Result<BSTR> { Err(E_NOTIMPL.into()) }
    fn SetStatusText(&self, _: &BSTR) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn ToolBar(&self) -> Result<i32> { Err(E_NOTIMPL.into()) }
    fn SetToolBar(&self, _: i32) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn MenuBar(&self) -> Result<VARIANT_BOOL> { Err(E_NOTIMPL.into()) }
    fn SetMenuBar(&self, _: VARIANT_BOOL) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn FullScreen(&self) -> Result<VARIANT_BOOL> { Err(E_NOTIMPL.into()) }
    fn SetFullScreen(&self, _: VARIANT_BOOL) -> Result<()> { Err(E_NOTIMPL.into()) }
}

impl IServiceProvider_Impl for Disp_Impl {
    fn QueryService(&self, service: *const GUID, riid: *const GUID, ppv: *mut *mut core::ffi::c_void) -> Result<()> {
        if ppv.is_null() || service.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *ppv = std::ptr::null_mut() };
        // SID_SShellBrowser vaut IID_IShellBrowser ; SID_SFolderView vaut IID_IFolderView.
        let s = unsafe { *service };
        if s == SID_STopLevelBrowser || s == IShellBrowser::IID {
            let b: IShellBrowser = Browser(self.0.clone()).into();
            unsafe { give(b.cast()?, riid, ppv) }
        } else if s == IFolderView::IID {
            let v: IShellView = View(self.0.clone()).into();
            unsafe { give(v.cast()?, riid, ppv) }
        } else {
            Err(E_NOINTERFACE.into())
        }
    }
}

impl IOleWindow_Impl for Browser_Impl {
    fn GetWindow(&self) -> Result<HWND> {
        Ok(HWND(self.0.hwnd as *mut _))
    }
    fn ContextSensitiveHelp(&self, _: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IShellBrowser_Impl for Browser_Impl {
    fn InsertMenusSB(&self, _: HMENU, _: *mut OLEMENUGROUPWIDTHS) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetMenuSB(&self, _: HMENU, _: isize, _: HWND) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn RemoveMenusSB(&self, _: HMENU) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetStatusTextSB(&self, _: &PCWSTR) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn EnableModelessSB(&self, _: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn TranslateAcceleratorSB(&self, _: *const MSG, _: u16) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn BrowseObject(&self, _: *const ITEMIDLIST, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetViewStateStream(&self, _: u32) -> Result<IStream> {
        Err(E_NOTIMPL.into())
    }
    fn GetControlWindow(&self, _: u32) -> Result<HWND> {
        Err(E_NOTIMPL.into())
    }
    fn SendControlMsg(&self, _: u32, _: u32, _: WPARAM, _: LPARAM, _: *mut LRESULT) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn QueryActiveShellView(&self) -> Result<IShellView> {
        Ok(View(self.0.clone()).into())
    }
    fn OnViewWindowActive(&self, _: Ref<IShellView>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetToolbarItems(&self, _: *const TBBUTTON, _: u32, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IOleWindow_Impl for View_Impl {
    fn GetWindow(&self) -> Result<HWND> {
        Ok(HWND(self.0.hwnd as *mut _))
    }
    fn ContextSensitiveHelp(&self, _: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

/// `SVSI_SELECT` : sans lui, l'appel ne fait que désélectionner.
const SVSI_SELECT: u32 = 0x1;

impl IShellView_Impl for View_Impl {
    fn TranslateAccelerator(&self, _: *const MSG) -> HRESULT {
        E_NOTIMPL
    }
    fn EnableModeless(&self, _: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn UIActivate(&self, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Refresh(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn CreateViewWindow(&self, _: Ref<IShellView>, _: *const FOLDERSETTINGS, _: Ref<IShellBrowser>, _: *const RECT) -> Result<HWND> {
        Err(E_NOTIMPL.into())
    }
    fn DestroyViewWindow(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetCurrentInfo(&self) -> Result<FOLDERSETTINGS> {
        Err(E_NOTIMPL.into())
    }
    fn AddPropertySheetPages(&self, _: u32, _: LPFNSVADDPROPSHEETPAGE, _: LPARAM) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SaveViewState(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SelectItem(&self, pidl: *const ITEMIDLIST, flags: u32) -> Result<()> {
        if flags & SVSI_SELECT != 0 {
            self.0.select(pidl);
        }
        Ok(())
    }
    fn GetItemObject(&self, _: &_SVGIO, _: *const GUID, _: *mut *mut core::ffi::c_void) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IFolderView_Impl for View_Impl {
    fn GetCurrentViewMode(&self) -> Result<u32> {
        Err(E_NOTIMPL.into())
    }
    fn SetCurrentViewMode(&self, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetFolder(&self, _: *const GUID, _: *mut *mut core::ffi::c_void) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Item(&self, _: i32) -> Result<*mut ITEMIDLIST> {
        Err(E_NOTIMPL.into())
    }
    fn ItemCount(&self, _: &_SVGIO) -> Result<i32> {
        Err(E_NOTIMPL.into())
    }
    fn Items(&self, _: &_SVGIO, _: *const GUID, _: *mut *mut core::ffi::c_void) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetSelectionMarkedItem(&self) -> Result<i32> {
        Err(E_NOTIMPL.into())
    }
    fn GetFocusedItem(&self) -> Result<i32> {
        Err(E_NOTIMPL.into())
    }
    fn GetItemPosition(&self, _: *const ITEMIDLIST) -> Result<POINT> {
        Err(E_NOTIMPL.into())
    }
    fn GetSpacing(&self, _: *mut POINT) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetDefaultSpacing(&self) -> Result<POINT> {
        Err(E_NOTIMPL.into())
    }
    fn GetAutoArrange(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SelectItem(&self, _: i32, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    /// Plusieurs éléments : chacun est montré à son tour (le dernier reste sélectionné).
    fn SelectAndPositionItems(&self, n: u32, pidls: *const *const ITEMIDLIST, _: *const POINT, flags: u32) -> Result<()> {
        if pidls.is_null() || flags & SVSI_SELECT == 0 {
            return Ok(());
        }
        for i in 0..n as usize {
            self.0.select(unsafe { *pidls.add(i) });
        }
        Ok(())
    }
}

/// Inscription auprès du Shell : retirée quand elle est lâchée.
pub struct Registration {
    sw: IShellWindows,
    disp: IDispatch,
    cookies: Vec<i32>,
    state: Arc<State>,
}

impl Registration {
    /// À appeler sur un thread où COM est initialisé. Rien n'est inscrit avant `navigate`.
    pub fn new(hwnd: isize, on_select: OnSelect) -> Option<Self> {
        let sw: IShellWindows = unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }.ok()?;
        let state = Arc::new(State { hwnd, folder: Mutex::new(PathBuf::new()), on_select });
        let disp: IDispatch = IWebBrowserApp::from(Disp(state.clone())).into();
        Some(Registration { sw, disp, cookies: Vec::new(), state })
    }

    /// Annonce le dossier affiché : nouvelle inscription à chaque dossier (voir le module), sous
    /// `SWC_BROWSER` et `SWC_EXPLORER` (`FindWindowSW` ne trouve que la classe exacte). Un dossier
    /// sans PIDL (onglet « Récents ») garde l'ancienne inscription.
    pub fn navigate(&mut self, folder: &Path) -> bool {
        let Some(pidl) = parse(folder) else { return false };
        let Some(mut v) = pidl_variant(&pidl) else { return false };
        for c in self.cookies.drain(..) {
            let _ = unsafe { self.sw.Revoke(c) };
        }
        if let Ok(mut f) = self.state.folder.lock() {
            *f = folder.to_path_buf();
        }
        let hwnd = self.state.hwnd as i32;
        let tid = unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(HWND(self.state.hwnd as *mut _), None) } as i32;
        for class in [SWC_EXPLORER, SWC_BROWSER] {
            let pending = unsafe { self.sw.RegisterPending(tid, &v, &VARIANT::default(), class) };
            let reg = unsafe { self.sw.Register(&self.disp, hwnd, class) };
            // (une entrée en attente orpheline ferait attendre Windows 20 s pour ce dossier)
            if let Ok(p) = pending {
                if reg.as_ref().ok() != Some(&p) {
                    let _ = unsafe { self.sw.Revoke(p) };
                }
            }
            if let Ok(c) = reg {
                let _ = unsafe { self.sw.OnNavigate(c, &v) };
                self.cookies.push(c);
            }
        }
        unsafe {
            let _ = VariantClear(&mut v);
        }
        !self.cookies.is_empty()
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        for &c in &self.cookies {
            let _ = unsafe { self.sw.Revoke(c) };
        }
    }
}

/// Fil de l'inscription, piloté par l'interface (qui ne fait que comparer un chemin par image).
pub struct ShellWin {
    tx: Sender<Option<PathBuf>>,
    last: PathBuf,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl ShellWin {
    pub fn start(hwnd: isize, on_select: OnSelect) -> Self {
        let (tx, rx) = unbounded();
        let thread = std::thread::Builder::new().name("shellwin".into()).spawn(move || run(hwnd, on_select, rx)).ok();
        ShellWin { tx, last: PathBuf::new(), thread }
    }

    /// Dossier de l'onglet actif (n'envoie rien s'il n'a pas changé).
    pub fn set_folder(&mut self, folder: &Path) {
        if self.last != folder {
            self.last = folder.to_path_buf();
            let _ = self.tx.send(Some(self.last.clone()));
        }
    }
}

impl Drop for ShellWin {
    fn drop(&mut self) {
        let _ = self.tx.send(None);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Banc de mesure (`banc_selection_lancement`) : en mode test seulement, `EXPLORATEUR_BANC_SHELL`
/// donne un journal où l'instance cachée note ce qu'elle reçoit, et l'inscription est faite même
/// en mode test et depuis un conteneur.
pub fn banc_journal() -> Option<PathBuf> {
    if !socle::testmode::enabled() {
        return None;
    }
    std::env::var_os("EXPLORATEUR_BANC_SHELL").map(PathBuf::from)
}

/// Ajoute une ligne au journal du banc (rien hors banc).
pub fn banc_log(line: &str) {
    if let Some(j) = banc_journal() {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(j) {
            let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
            let _ = writeln!(f, "{ms} {line}");
        }
    }
}

/// Banc du glisser-déposer (issue #1) : dépose `file` sur notre propre fenêtre par le vrai
/// `IDropTarget` OLE que winit y a inscrit, comme le ferait une autre appli (bouton gauche seul,
/// sans souris ni clavier simulés). À appeler sur le fil de la fenêtre.
pub fn banc_drop(hwnd: isize, file: &Path) -> Result<u32> {
    use windows::Win32::Foundation::POINTL;
    use windows::Win32::System::Com::IDataObject;
    use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_MOVE, IDropTarget};
    use windows::Win32::System::SystemServices::MK_LBUTTON;
    use windows::Win32::UI::Shell::{ILFindLastID, SHCreateDataObject};
    use windows::Win32::UI::WindowsAndMessaging::{GetPropW, GetWindowRect};
    let h = HWND(hwnd as *mut _);
    let raw = unsafe { GetPropW(h, windows::core::w!("OleDropTargetInterface")) };
    let target = unsafe { IDropTarget::from_raw_borrowed(&raw.0) }.ok_or(windows::core::Error::from(E_POINTER))?;
    let parent = parse(file.parent().unwrap_or(file)).ok_or(windows::core::Error::from(E_POINTER))?;
    let item = parse(file).ok_or(windows::core::Error::from(E_POINTER))?;
    let child = unsafe { ILFindLastID(item.0) } as *const ITEMIDLIST;
    let data: IDataObject = unsafe { SHCreateDataObject(Some(parent.0), Some(&[child]), None) }?;
    let mut r = RECT::default();
    let _ = unsafe { GetWindowRect(h, &mut r) };
    let pt = POINTL { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 };
    let mut eff: DROPEFFECT = DROPEFFECT_COPY | DROPEFFECT_MOVE;
    unsafe {
        target.DragEnter(&data, MK_LBUTTON, pt, &mut eff)?;
        target.DragOver(MK_LBUTTON, pt, &mut eff)?;
        target.Drop(&data, MK_LBUTTON, pt, &mut eff)?;
    }
    Ok(eff.0)
}

fn run(hwnd: isize, on_select: OnSelect, rx: Receiver<Option<PathBuf>>) {
    // Depuis un conteneur d'app (MSIX), on ne s'inscrit pas (voir `winx::virtualized`).
    if (banc_journal().is_none() && crate::winx::virtualized()) || unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return;
    }
    let mut reg = None;
    while let Ok(Some(folder)) = rx.recv() {
        if reg.is_none() {
            reg = Registration::new(hwnd, on_select.clone());
            if reg.is_none() {
                break;
            }
        }
        if let Some(r) = reg.as_mut() {
            let ok = r.navigate(&folder);
            banc_log(&format!("inscrit {} {ok}", folder.display()));
        }
    }
    drop(reg);
    unsafe { CoUninitialize() };
}

#[cfg(test)]
mod tests {
    //! Sans effet visible : jamais de `SHOpenFolderAndSelectItems`, aucune fenêtre affichée.
    use super::*;
    use windows::Win32::UI::Shell::{ILFindLastID, SWFO_NEEDDISPATCH};
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE};
    use windows::core::w;

    /// Dossier temporaire unique avec un fichier dedans.
    fn sample(name: &str) -> (PathBuf, PathBuf) {
        let d = std::env::temp_dir().join(format!("explorateur-test-shellwin-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("à sélectionner.txt");
        std::fs::write(&f, b"x").unwrap();
        (d, f)
    }

    fn same(a: &Path, b: &Path) -> bool {
        std::fs::canonicalize(a).ok() == std::fs::canonicalize(b).ok()
    }

    /// Le chemin relevé au banc : IWebBrowserApp → HWND, Document → SID_SFolderView → IShellView ;
    /// puis l'ancien chemin (SID_STopLevelBrowser → IShellBrowser) et IFolderView.
    fn select_through(disp: &IDispatch, hwnd: isize, file: &Path) {
        let pidl = parse(file).expect("PIDL du fichier");
        let child = unsafe { ILFindLastID(pidl.0) } as *const ITEMIDLIST;
        let app: IWebBrowserApp = disp.cast().expect("IWebBrowserApp");
        assert_eq!(unsafe { app.HWND() }.expect("HWND").0, hwnd);
        let doc = unsafe { app.Document() }.expect("Document");
        let sp: IServiceProvider = doc.cast().expect("IServiceProvider");
        let v: IShellView = unsafe { sp.QueryService(&IFolderView::IID) }.expect("SID_SFolderView");
        unsafe { v.SelectItem(std::ptr::null(), 0) }.expect("désélection");
        unsafe { v.SelectItem(child, 0x1 | 0x4 | 0x8 | 0x10) }.expect("SelectItem");
        let sp: IServiceProvider = disp.cast().expect("IServiceProvider");
        let b: IShellBrowser = unsafe { sp.QueryService(&SID_STopLevelBrowser) }.expect("SID_STopLevelBrowser");
        assert_eq!(unsafe { b.GetWindow() }.expect("GetWindow").0 as isize, hwnd);
        let fv: IFolderView = unsafe { b.QueryActiveShellView() }.expect("QueryActiveShellView").cast().expect("IFolderView");
        unsafe { fv.SelectAndPositionItems(1, &child, None, 0x1) }.expect("SelectAndPositionItems");
    }

    #[test]
    fn shellwin_chaine_en_memoire() {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let (dir, file) = sample("memoire");
        let (tx, rx) = unbounded();
        let state = Arc::new(State { hwnd: 0x1234, folder: Mutex::new(dir.clone()), on_select: Arc::new(move |p| tx.send(p).unwrap()) });
        let disp: IDispatch = IWebBrowserApp::from(Disp(state)).into();
        select_through(&disp, 0x1234, &file);
        let got: Vec<PathBuf> = rx.try_iter().collect();
        assert_eq!(got.len(), 2, "{got:?}"); // la désélection n'envoie rien
        assert!(got.iter().all(|p| same(p, &file)), "{got:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Inscription réelle auprès de l'Explorateur Windows, avec une fenêtre « message seulement »
    /// (jamais affichée) : Windows doit nous trouver pour ce dossier et nous mener au fichier.
    #[test]
    fn shellwin_inscription_shellwindows() {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let (dir, file) = sample("shell");
        let hwnd = unsafe {
            CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)
        }
        .expect("fenêtre message");
        let (tx, rx) = unbounded();
        let Some(mut reg) = Registration::new(hwnd.0 as isize, Arc::new(move |p| tx.send(p).unwrap())) else {
            eprintln!("ShellWindows indisponible (pas d'Explorateur Windows) : test sauté");
            let _ = unsafe { DestroyWindow(hwnd) };
            return;
        };
        assert!(reg.navigate(&dir), "OnNavigate");
        let pidl = parse(&dir).unwrap();
        let mut v = pidl_variant(&pidl).unwrap();
        let empty = VARIANT::default();
        let mut found = None;
        for (name, class) in [("SWC_BROWSER", SWC_BROWSER), ("SWC_EXPLORER", SWC_EXPLORER)] {
            let mut h = 0i32;
            let r = unsafe { reg.sw.FindWindowSW(&v, &empty, class, &mut h, SWFO_NEEDDISPATCH) };
            let hit = r.is_ok() && h == hwnd.0 as i32;
            eprintln!("FindWindowSW {name} : {}", if hit { "trouvé" } else { "absent" });
            if hit {
                found = r.ok().or(found);
            }
        }
        let _ = unsafe { VariantClear(&mut v) };
        let disp = found.expect("fenêtre trouvée par FindWindowSW");
        select_through(&disp, hwnd.0 as isize, &file);
        let got = rx.try_recv().expect("chemin reçu");
        assert!(same(&got, &file), "{got:?}");
        drop(disp);
        drop(reg); // Revoke
        let _ = unsafe { DestroyWindow(hwnd) };
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Le vrai `SHOpenFolderAndSelectItems` (issue #2), sur une fenêtre « message seulement » qui
    /// montre déjà le dossier : Windows la trouve, n'ouvre rien, et doit sélectionner le fichier
    /// vite (la 0.3.3 échouait ici en `E_NOINTERFACE`). 10 appels d'affilée depuis un fil STA qui
    /// pompe les messages (comme Chrome et Edge), puis 10 depuis un fil MTA, un fichier chacun :
    /// moins de 500 ms par appel et chaque fichier reçu. Garde-fou : sans fenêtre trouvée d'abord,
    /// on n'appelle pas Windows (il ouvrirait le dossier dans l'explorateur par défaut).
    #[test]
    fn shellwin_afficher_dans_le_dossier() {
        use windows::Win32::System::Com::COINIT_APARTMENTTHREADED;
        use windows::Win32::UI::Shell::SHOpenFolderAndSelectItems;
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, PM_REMOVE, PeekMessageW};
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        // (pas dans %TEMP% : depuis un conteneur d'app, l'Explorateur Windows ne le verrait pas)
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("test-shellwin-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let files: Vec<PathBuf> = (1..=20).map(|i| dir.join(format!("à sélectionner {i}.txt"))).collect();
        for f in &files {
            std::fs::write(f, b"x").unwrap();
        }
        let hwnd = unsafe {
            CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)
        }
        .expect("fenêtre message");
        let (tx, rx) = unbounded();
        let Some(mut reg) = Registration::new(hwnd.0 as isize, Arc::new(move |p| tx.send(p).unwrap())) else {
            eprintln!("ShellWindows indisponible (pas d'Explorateur Windows) : test sauté");
            let _ = unsafe { DestroyWindow(hwnd) };
            return;
        };
        assert!(reg.navigate(&dir));
        let pd = parse(&dir).unwrap();
        let mut v = pidl_variant(&pd).unwrap();
        let mut h = 0i32;
        let r = unsafe { reg.sw.FindWindowSW(&v, &VARIANT::default(), SWC_BROWSER, &mut h, SWFO_NEEDDISPATCH) };
        let _ = unsafe { VariantClear(&mut v) };
        assert!(r.is_ok() && h == hwnd.0 as i32, "garde-fou : fenêtre de test introuvable, Windows n'est pas appelé");
        let mut results = Vec::new();
        for (sta, chunk) in [(true, &files[..10]), (false, &files[10..])] {
            let (dir, chunk) = (dir.clone(), chunk.to_vec());
            let caller = std::thread::spawn(move || {
                    let _ = unsafe { CoInitializeEx(None, if sta { COINIT_APARTMENTTHREADED } else { COINIT_MULTITHREADED }) };
                    let pd = parse(&dir).unwrap();
                    let out: Vec<_> = chunk
                        .iter()
                        .map(|f| {
                            let pf = parse(f).unwrap();
                            let child = unsafe { ILFindLastID(pf.0) } as *const ITEMIDLIST;
                            let t0 = std::time::Instant::now();
                            let hr = unsafe { SHOpenFolderAndSelectItems(pd.0, Some(&[child]), 0) };
                            let dt = t0.elapsed().as_millis();
                            let mut m = MSG::default();
                            while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                                unsafe { DispatchMessageW(&m) };
                            }
                            (if sta { "STA" } else { "MTA" }, hr, dt)
                        })
                        .collect();
                    unsafe { CoUninitialize() };
                    out
                });
            // Le fil de la fenêtre pompe ses messages pendant l'appel, comme l'interface de l'app
            // (Windows lui envoie des messages : sans pompe, l'appel attendrait sans fin).
            while !caller.is_finished() {
                let mut m = MSG::default();
                while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&m) };
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            results.extend(caller.join().unwrap());
        }
        drop(reg);
        let _ = unsafe { DestroyWindow(hwnd) };
        let got: Vec<PathBuf> = rx.try_iter().collect();
        let _ = std::fs::remove_dir_all(&dir);
        eprintln!("{results:?}");
        for (i, (mode, hr, dt)) in results.iter().enumerate() {
            assert!(hr.is_ok() && *dt < 500, "appel {} ({mode}) : {hr:?} en {dt} ms", i + 1);
        }
        assert_eq!(got.len(), files.len(), "{got:?}");
        assert!(got.iter().zip(&files).all(|(g, f)| same(g, f)), "{got:?}");
    }

    /// Une inscription ne laisse aucune entrée « en attente » derrière elle : Windows attendrait
    /// 20 s la fenêtre annoncée chaque fois qu'on lui demande ce dossier.
    #[test]
    fn shellwin_sans_entree_orpheline() {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let (dir, _) = sample("orpheline");
        let hwnd = unsafe {
            CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)
        }
        .expect("fenêtre message");
        let Some(mut reg) = Registration::new(hwnd.0 as isize, Arc::new(|_| {})) else {
            let _ = unsafe { DestroyWindow(hwnd) };
            return;
        };
        let other = dir.join("autre");
        std::fs::create_dir_all(&other).unwrap();
        assert!(reg.navigate(&dir) && reg.navigate(&other));
        assert_eq!(reg.cookies.len(), 2, "une inscription par classe, pas plus");
        let sw = reg.sw.clone();
        drop(reg);
        for d in [&dir, &other] {
            assert_eq!(pending_cookies(&sw, d), Vec::<i32>::new(), "{}", d.display());
        }
        let _ = unsafe { DestroyWindow(hwnd) };
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Entrées « en attente » de `IShellWindows` pour `dir` (cookies). `FindWindowSW` avec
/// `SWFO_INCLUDEPENDING` les signale par `E_PENDING`, le cookie à la place de la fenêtre.
#[cfg(test)]
fn pending_cookies(sw: &IShellWindows, dir: &Path) -> Vec<i32> {
    use windows::Win32::UI::Shell::SWFO_INCLUDEPENDING;
    let Some(pd) = parse(dir) else { return Vec::new() };
    let Some(mut v) = pidl_variant(&pd) else { return Vec::new() };
    let mut out = Vec::new();
    for class in [SWC_BROWSER, SWC_EXPLORER] {
        let (mut h, mut d) = (0i32, std::ptr::null_mut::<core::ffi::c_void>());
        let empty = VARIANT::default();
        // (appel direct : la version enveloppée ne rend pas E_PENDING avec le cookie)
        let hr = unsafe { (Interface::vtable(sw).FindWindowSW)(Interface::as_raw(sw), &v, &empty, class, &mut h, SWFO_INCLUDEPENDING, &mut d) };
        if !d.is_null() {
            drop(unsafe { IDispatch::from_raw(d) });
        }
        if hr == HRESULT(0x8000_000Au32 as i32) { // E_PENDING
            out.push(h);
        }
    }
    let _ = unsafe { VariantClear(&mut v) };
    out
}

#[cfg(test)]
mod banc_lancement {
    //! Banc de « Afficher dans le dossier » (issue #2), ignoré par défaut. Trois cas :
    //! - par défaut : l'explorateur montre un **autre** dossier ; Windows lance l'exe (verbe par
    //!   défaut des dossiers) → 2ᵉ instance → onglet → inscription → sélection ;
    //! - `BANC_DEJA_OUVERT=1` : il montre déjà ce dossier (aucun lancement) ;
    //! - `BANC_FERME=1` : pas d'explorateur ouvert, Windows lance la 1re instance.
    //! Règle n° 0 : instances de test cachées (`--test-hors-ecran`, nom `ExplorateurTest`) ;
    //! association de test écrite seulement dans le registre **virtualisé** du conteneur MSIX de la
    //! session (invisible pour Windows et l'utilisateur), refus de tourner hors conteneur et
    //! vérification qu'elle est bien vue avant d'appeler Windows ; `LockSetForegroundWindow` pendant
    //! l'appel ; fermeture des instances de test après vérification du chemin de l'exe.
    //! Prérequis : `cargo build --release`.
    //! Lancer : `cargo test --release banc_selection_lancement -- --ignored --nocapture`.
    use super::*;
    use crate::winx::default_explorer::{delete_value, get_value, set};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    use windows::Win32::UI::Shell::{ILFindLastID, SHOpenFolderAndSelectItems, SWFO_NEEDDISPATCH};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, LSFW_LOCK, LSFW_UNLOCK, LockSetForegroundWindow};

    const KEY: &str = r"Software\Classes\Directory\shell\explorateur\command";

    pub(super) fn hkcr(sub: &str) -> Option<String> {
        use windows_sys::Win32::System::Registry::{HKEY_CLASSES_ROOT, RRF_RT_REG_SZ, RegGetValueW};
        let w: Vec<u16> = sub.encode_utf16().chain(std::iter::once(0)).collect();
        let mut buf = vec![0u16; 2048];
        let mut len = (buf.len() * 2) as u32;
        let r = unsafe { RegGetValueW(HKEY_CLASSES_ROOT, w.as_ptr(), std::ptr::null(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr() as *mut _, &mut len) };
        (r == 0).then(|| String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)]))
    }

    fn found(sw: &IShellWindows, dir: &Path) -> bool {
        window_of(sw, dir) != 0
    }

    /// Fenêtre inscrite pour `dir` (0 si aucune).
    fn window_of(sw: &IShellWindows, dir: &Path) -> i32 {
        let pd = parse(dir).unwrap();
        let mut v = pidl_variant(&pd).unwrap();
        let mut h = 0i32;
        let r = unsafe { sw.FindWindowSW(&v, &VARIANT::default(), SWC_BROWSER, &mut h, SWFO_NEEDDISPATCH) };
        let _ = unsafe { VariantClear(&mut v) };
        if r.is_ok() { h } else { 0 }
    }

    fn now_ms() -> u128 {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()
    }

    /// Ferme les instances de test notées au journal (`main pid=…`), chemin vérifié.
    pub(super) fn close_logged(journal: &Path, exe: &Path) {
        let path = std::fs::canonicalize(exe).unwrap();
        let text = std::fs::read_to_string(journal).unwrap_or_default();
        for pid in text.lines().filter_map(|l| l.split("main pid=").nth(1)?.split(' ').next()?.parse::<u32>().ok()) {
            close_if(pid, &path);
        }
    }

    /// Ferme proprement `pid` (WM_CLOSE à ses fenêtres : l'app retire son inscription du Shell)
    /// seulement si c'est bien `exe` ; s'il traîne au-delà de 5 s, `kill_if`.
    pub(super) fn close_if(pid: u32, exe: &Path) {
        use windows_sys::Win32::Foundation::{CloseHandle, LPARAM, WAIT_OBJECT_0};
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject};
        use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE};
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, pid) };
        if h.is_null() {
            return;
        }
        let mut buf = vec![0u16; 1024];
        let mut n = buf.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n) } != 0
            && std::fs::canonicalize(String::from_utf16_lossy(&buf[..n as usize])).ok().as_deref() == Some(exe);
        if ok {
            unsafe extern "system" fn each(w: windows_sys::Win32::Foundation::HWND, l: LPARAM) -> windows_sys::core::BOOL {
                let mut p = 0u32;
                unsafe { GetWindowThreadProcessId(w, &mut p) };
                if p == l as u32 {
                    unsafe { PostMessageW(w, WM_CLOSE, 0, 0) };
                }
                1
            }
            unsafe { EnumWindows(Some(each), pid as LPARAM) };
            if unsafe { WaitForSingleObject(h, 5000) } != WAIT_OBJECT_0 {
                kill_if(pid, exe);
            }
        }
        unsafe { CloseHandle(h) };
    }

    #[test]
    #[ignore]
    fn banc_selection_lancement() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let exe = root.join(r"target\release\Files.exe");
        assert!(exe.exists(), "cargo build --release d'abord");
        assert!(crate::winx::virtualized(), "garde-fou : hors conteneur, l'association de test toucherait le vrai registre");
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let base = root.join(r"target\banc-lancement");
        let _ = std::fs::remove_dir_all(&base);
        let (a, b) = (base.join("A"), base.join("B dossier"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        // BANC_APPELS=n : n appels d'affilée (un fichier chacun), comme des clics répétés dans
        // Chrome ; BANC_STA=1 : depuis un fil STA qui pompe les messages (fil COM de Chrome) ;
        // BANC_PIDL_ABSOLU=1 : élément en PIDL absolu, comme Chrome.
        let n: usize = std::env::var("BANC_APPELS").ok().and_then(|v| v.parse().ok()).unwrap_or(10);
        let sta = std::env::var_os("BANC_STA").is_some();
        let absolu = std::env::var_os("BANC_PIDL_ABSOLU").is_some();
        let files: Vec<PathBuf> = (1..=n).map(|i| b.join(format!("téléchargé {i}.txt"))).collect();
        for f in &files {
            std::fs::write(f, b"x").unwrap();
        }
        let journal = base.join("journal.txt");
        let deja = std::env::var_os("BANC_DEJA_OUVERT").is_some();
        let ferme = std::env::var_os("BANC_FERME").is_some();
        let sw: IShellWindows = unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }.unwrap();
        assert!(pending_cookies(&sw, &b).is_empty(), "entrée en attente orpheline : banc_menage");

        // Association de test (registre virtualisé), vérifiée avant tout appel.
        let old = get_value(KEY, None);
        let cmd = format!("\"{}\" \"%1\" --test-hors-ecran", exe.display());
        assert!(set(KEY, None, &cmd));
        let restore = || match &old {
            Some(o) => {
                set(KEY, None, o);
            }
            None => delete_value(KEY, None),
        };
        let (seen, verb) = (hkcr(r"Directory\shell\explorateur\command"), hkcr(r"Directory\shell"));
        if seen.as_deref() != Some(cmd.as_str()) || verb.as_deref() != Some("explorateur") {
            restore();
            panic!("garde-fou : association de test non vue ({seen:?}, {verb:?})");
        }

        // Le journal est hérité par les instances que lance Windows (même processus que l'appel).
        unsafe { std::env::set_var("EXPLORATEUR_BANC_SHELL", &journal) };
        if !ferme {
            let _ = std::process::Command::new(&exe).arg(if deja { &b } else { &a }).arg("--test-hors-ecran").spawn().unwrap();
            let t = Instant::now();
            while !found(&sw, if deja { &b } else { &a }) && t.elapsed() < Duration::from_secs(20) {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        let ready = if deja { found(&sw, &b) } else { (ferme || found(&sw, &a)) && !found(&sw, &b) };
        // BANC_REDUIT=1 : la fenêtre (cachée) de l'instance de test est réduite, sans activation.
        if ready && !ferme && std::env::var_os("BANC_REDUIT").is_some() {
            use windows::Win32::UI::WindowsAndMessaging::{SW_SHOWMINNOACTIVE, ShowWindow};
            let h = window_of(&sw, if deja { &b } else { &a });
            let _ = unsafe { ShowWindow(HWND(h as isize as *mut _), SW_SHOWMINNOACTIVE) };
            std::thread::sleep(Duration::from_millis(300));
        }
        let mut out = vec![String::from("instance de test pas prête : Windows non appelé")];
        let mut times = Vec::new();
        if ready {
            let _ = unsafe { LockSetForegroundWindow(LSFW_LOCK) };
            let fg = unsafe { GetForegroundWindow() };
            out = appels(&b, &files, sta, absolu, &mut times);
            let same_fg = fg == unsafe { GetForegroundWindow() };
            let _ = unsafe { LockSetForegroundWindow(LSFW_UNLOCK) };
            out.push(format!("premier plan inchangé : {same_fg}"));
        }
        restore();
        close_logged(&journal, &exe);
        let text = std::fs::read_to_string(&journal).unwrap_or_default();
        let out = out.join("\n");
        eprintln!("{out}\njournal :\n{text}");
        let all_selected = files.iter().all(|f| {
            let name = format!("{}\"}}", f.file_name().unwrap().to_string_lossy());
            text.lines().any(|l| l.contains("sélection ") && l.contains(&name))
        });
        assert!(ready && times.len() == n && times.iter().all(|&t| t < 500) && all_selected, "{out}");
        assert!(pending_cookies(&sw, &a).is_empty() && pending_cookies(&sw, &b).is_empty(), "entrée en attente orpheline");
    }

    /// Appelle `SHOpenFolderAndSelectItems` pour chaque fichier, l'un après l'autre, sur un fil à
    /// part (STA qui pompe les messages entre deux appels, ou MTA). Rend une ligne par appel.
    fn appels(dir: &Path, files: &[PathBuf], sta: bool, absolu: bool, times: &mut Vec<u128>) -> Vec<String> {
        let (dir, files) = (dir.to_path_buf(), files.to_vec());
        let r = std::thread::spawn(move || {
            use windows::Win32::System::Com::COINIT_APARTMENTTHREADED;
            use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, PM_REMOVE, PeekMessageW, TranslateMessage};
            let _ = unsafe { CoInitializeEx(None, if sta { COINIT_APARTMENTTHREADED } else { COINIT_MULTITHREADED }) };
            // BANC_PAUSE=ms entre deux appels (400 par défaut ; 0 : clics en rafale)
            let pause: u64 = std::env::var("BANC_PAUSE").ok().and_then(|v| v.parse().ok()).unwrap_or(400);
            let pump = |ms: u64| {
                let t = Instant::now();
                while t.elapsed() < Duration::from_millis(ms) {
                    let mut m = MSG::default();
                    while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                        unsafe {
                            let _ = TranslateMessage(&m);
                            DispatchMessageW(&m);
                        }
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            };
            let mut lines = Vec::new();
            let mut times = Vec::new();
            for (i, f) in files.iter().enumerate() {
                let (pd, pf) = (parse(&dir).unwrap(), parse(f).unwrap());
                let child = if absolu { pf.0 as *const ITEMIDLIST } else { unsafe { ILFindLastID(pf.0) as *const ITEMIDLIST } };
                let t0 = now_ms();
                let hr = unsafe { SHOpenFolderAndSelectItems(pd.0, Some(&[child]), 0) };
                let dt = now_ms() - t0;
                times.push(dt);
                lines.push(format!("appel {} ({}) : {hr:?} en {dt} ms", i + 1, if sta { "STA" } else { "MTA" }));
                if sta { pump(pause) } else { std::thread::sleep(Duration::from_millis(pause)) }
            }
            if sta { pump(1000) } else { std::thread::sleep(Duration::from_millis(1000)) } // (dernières sélections notées)
            unsafe { CoUninitialize() };
            (lines, times)
        })
        .join()
        .unwrap();
        *times = r.1;
        r.0
    }

    /// Termine `pid` seulement si c'est bien `exe` (même handle pour la vérification et l'arrêt).
    pub(super) fn kill_if(pid: u32, exe: &Path) {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess};
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE, 0, pid) };
        if h.is_null() {
            return; // déjà fermé
        }
        let mut buf = vec![0u16; 1024];
        let mut n = buf.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n) } != 0
            && std::fs::canonicalize(String::from_utf16_lossy(&buf[..n as usize])).ok().as_deref() == Some(exe);
        if ok {
            unsafe { TerminateProcess(h, 0) };
        }
        unsafe { CloseHandle(h) };
    }

    /// Ménage après un banc interrompu : retire les entrées « en attente » orphelines de **nos**
    /// dossiers de test (Windows attendrait 20 s chaque fenêtre annoncée).
    #[test]
    #[ignore]
    fn banc_menage() {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let sw: IShellWindows = unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }.unwrap();
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(r"target\banc-lancement");
        for d in [base.join("A"), base.join("B dossier")] {
            loop {
                let c = pending_cookies(&sw, &d);
                if c.is_empty() {
                    break;
                }
                for c in c {
                    eprintln!("{} : retrait de {c} : {:?}", d.display(), unsafe { sw.Revoke(c) });
                }
            }
        }
    }
}

#[cfg(test)]
mod banc_verbes {
    //! Issue #1, verbes `open` / `explore` (ignoré par défaut) :
    //! 1. résolution par le Shell lui-même (`IQueryAssociations` de l'élément), lecture seule ;
    //! 2. vrai `ShellExecuteEx` avec ces verbes vers une instance de test cachée, l'association de
    //!    test n'étant écrite que dans le registre virtualisé du conteneur (comme `banc_lancement`).
    use super::*;
    use crate::winx::default_explorer::{get_value, set};
    use std::time::{Duration, Instant};
    use windows::Win32::UI::Shell::{
        ASSOCF_NONE, ASSOCSTR_COMMAND, IQueryAssociations, IShellFolder, SHBindToParent,
    };
    use windows_sys::Win32::UI::Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows::core::HSTRING;

    fn command(path: &Path, verb: &str) -> String {
        let pidl = parse(path).unwrap();
        let mut child: *mut ITEMIDLIST = std::ptr::null_mut();
        let parent: IShellFolder = unsafe { SHBindToParent(pidl.0, Some(&mut child as *mut _)) }.unwrap();
        let qa: IQueryAssociations = unsafe { parent.GetUIObjectOf(HWND::default(), &[child as *const _], None) }.unwrap();
        let mut buf = vec![0u16; 1024];
        let mut n = buf.len() as u32;
        let v = HSTRING::from(verb);
        let r = unsafe { qa.GetString(ASSOCF_NONE, ASSOCSTR_COMMAND, if verb.is_empty() { PCWSTR::null() } else { PCWSTR(v.as_ptr()) }, Some(windows::core::PWSTR(buf.as_mut_ptr())), &mut n) };
        match r {
            Ok(()) => String::from_utf16_lossy(&buf[..(n as usize).saturating_sub(1)]),
            Err(e) => format!("erreur {e}"),
        }
    }

    #[test]
    #[ignore]
    fn banc_verbes_open_explore() {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let dist = root.join(r"dist\Files.exe").to_string_lossy().to_lowercase();
        let base = root.join(r"target\banc-verbes");
        let _ = std::fs::remove_dir_all(&base);
        let (a, b) = (base.join("A"), base.join("B"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        // 1. Ce que le Shell lance vraiment pour un dossier et un disque (registre réel, lecture seule).
        let mut ok = true;
        for item in [b.as_path(), Path::new(r"C:\")] {
            for verb in ["", "open", "explore"] {
                let c = command(item, verb);
                let hit = c.to_lowercase().contains(&dist);
                ok &= hit;
                eprintln!("{} / verbe {:?} → {c} {}", item.display(), if verb.is_empty() { "(défaut)" } else { verb }, if hit { "✓" } else { "✗" });
            }
        }
        // 2. Vrai ShellExecuteEx avec ces verbes, vers une instance de test cachée.
        let exe = root.join(r"target\release\Files.exe");
        assert!(exe.exists() && crate::winx::virtualized(), "cargo build --release, et depuis le conteneur seulement");
        let journal = base.join("journal.txt");
        let keys = [r"Software\Classes\Directory\shell\open\command", r"Software\Classes\Directory\shell\explore\command"];
        let old: Vec<_> = keys.iter().map(|k| get_value(k, None)).collect();
        let cmd = format!("\"{}\" \"%1\" --test-hors-ecran", exe.display());
        for k in keys {
            set(k, None, &cmd);
        }
        let seen = command(&b, "open") == cmd && command(&b, "explore") == cmd;
        unsafe { std::env::set_var("EXPLORATEUR_BANC_SHELL", &journal) };
        let mut lines = Vec::new();
        if seen {
            let _ = std::process::Command::new(&exe).arg(&a).arg("--test-hors-ecran").spawn().unwrap();
            let t = Instant::now();
            while !std::fs::read_to_string(&journal).unwrap_or_default().contains("inscrit") && t.elapsed() < Duration::from_secs(20) {
                std::thread::sleep(Duration::from_millis(50));
            }
            for verb in ["open", "explore"] {
                let (v, f) = (HSTRING::from(verb), HSTRING::from(b.as_os_str()));
                let mut sei: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
                sei.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
                sei.fMask = SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC;
                sei.lpVerb = v.as_ptr();
                sei.lpFile = f.as_ptr();
                let before = std::fs::read_to_string(&journal).unwrap_or_default().matches("dossier ").count();
                let t = Instant::now();
                let r = (unsafe { ShellExecuteExW(&mut sei) } != 0).then_some(()).ok_or_else(std::io::Error::last_os_error);
                while std::fs::read_to_string(&journal).unwrap_or_default().matches("dossier ").count() == before && t.elapsed() < Duration::from_secs(5) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                let got = std::fs::read_to_string(&journal).unwrap_or_default().matches("dossier ").count() > before;
                ok &= got && r.is_ok();
                lines.push(format!("ShellExecuteEx « {verb} » : {r:?}, dossier reçu par l'instance : {got} en {} ms", t.elapsed().as_millis()));
            }
        }
        for (k, o) in keys.iter().zip(&old) {
            match o {
                Some(o) => {
                    set(k, None, o);
                }
                None => crate::winx::default_explorer::delete_value(k, None),
            }
        }
        let text = std::fs::read_to_string(&journal).unwrap_or_default();
        super::banc_lancement::close_logged(&journal, &exe);
        eprintln!("{}\njournal :\n{text}", lines.join("\n"));
        assert!(seen, "garde-fou : association de test non vue");
        assert!(ok);
    }
}

#[cfg(test)]
mod banc_depot {
    //! Issue #1, glisser-déposer depuis une autre appli (ignoré par défaut) : l'instance de test
    //! cachée reçoit un vrai dépôt OLE (`banc_drop`) d'un fichier d'un autre dossier du même disque ;
    //! il doit être **déplacé** dans le dossier affiché. Maj / Ctrl : voir `tests::depot_*`.
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    #[ignore]
    fn banc_depot_ole_meme_disque() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let exe = root.join(r"target\release\Files.exe");
        assert!(exe.exists(), "cargo build --release d'abord");
        let base = root.join(r"target\banc-depot");
        let _ = std::fs::remove_dir_all(&base);
        let (a, b) = (base.join("A"), base.join("B"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let src = b.join("déposé.txt");
        std::fs::write(&src, b"x").unwrap();
        let journal = base.join("journal.txt");
        let _ = std::process::Command::new(&exe)
            .arg(&a)
            .arg("--test-hors-ecran")
            .env("EXPLORATEUR_BANC_SHELL", &journal)
            .env("EXPLORATEUR_BANC_DEPOT", &src)
            .spawn()
            .unwrap();
        let t = Instant::now();
        while !a.join("déposé.txt").exists() && t.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(20));
        }
        let moved = a.join("déposé.txt").exists() && !src.exists();
        let text = std::fs::read_to_string(&journal).unwrap_or_default();
        super::banc_lancement::close_logged(&journal, &exe);
        eprintln!("déplacé : {moved} ({} ms)
journal :
{text}", t.elapsed().as_millis());
        assert!(moved);
    }
}
