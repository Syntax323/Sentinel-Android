//! The app shell shared by Windows and Android: the window, confirmation dialogs, auto-lock and,
//! on Android, fingerprint unlock. Keys never leave wallet-core.
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_opener::OpenerExt;
use wallet_core::{Account, Block, NewWords, Price, Result, SendRequest, SendResult, Wallet};
use zeroize::Zeroizing;

const AUTO_LOCK: Duration = Duration::from_secs(5 * 60);
/// Longer during setup, because writing down 12 words takes a while.
const SETUP_LIMIT: Duration = Duration::from_secs(15 * 60);
const MIN_READ: Duration = Duration::from_secs(1);
/// On a phone, leaving the app for longer than this locks it.
#[cfg(mobile)]
const AWAY_LIMIT: Duration = Duration::from_secs(60);

struct Activity(Mutex<Instant>);

impl Activity {
    fn touch(&self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }
    fn idle(&self) -> Duration {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).elapsed()
    }
}

/// A native dialog, so no code in the page can skip or fake it.
/// Esc and the close button cancel. Enter would press the first button, so an answer
/// that comes too fast to have been read (a double-tapped Enter) also counts as no.
///
/// Do not swap the buttons to make Cancel the default: tauri-plugin-dialog reports Esc
/// as the second button, which would turn Esc into "Send".
fn ask(window: &WebviewWindow, title: &str, text: String, yes: &str) -> Result<bool> {
    let shown = Instant::now();
    let dialog = window
        .dialog()
        .message(text)
        .title(title)
        .kind(MessageDialogKind::Warning);
    #[cfg(desktop)]
    let dialog = dialog.parent(window);
    let agreed = dialog
        .buttons(MessageDialogButtons::OkCancelCustom(yes.into(), "Cancel".into()))
        .blocking_show();
    if agreed && shown.elapsed() < MIN_READ {
        return Err("That was confirmed too quickly to have been read, so nothing was done. Try again.".into());
    }
    Ok(agreed)
}

/// How long since the keyboard or mouse was last used anywhere on this PC. Comes from Windows itself,
/// so code in the page cannot fake it (unlike the "touch" activity signal). Phones rely on the
/// background lock instead.
#[cfg(windows)]
#[allow(unsafe_code)]
fn system_idle() -> Option<Duration> {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: info is a correctly sized LASTINPUTINFO that lives for the whole call.
    if unsafe { GetLastInputInfo(&mut info) } == 0 {
        return None;
    }
    // SAFETY: GetTickCount takes no arguments and cannot fail.
    let now = unsafe { GetTickCount() };
    Some(Duration::from_millis(u64::from(now.wrapping_sub(info.dwTime))))
}

#[cfg(not(windows))]
fn system_idle() -> Option<Duration> {
    None
}

/// Screenshot blocking. On Android it is always on (set in MainActivity.kt), so this is Windows only.
fn protect(window: &WebviewWindow, on: bool) {
    #[cfg(desktop)]
    let _ = window.set_content_protected(on);
    #[cfg(mobile)]
    let _ = (window, on);
}

fn lock_now(app: &AppHandle) {
    app.state::<Wallet>().lock();
    let _ = app.emit("locked", ());
}

// "async" keeps slow work (password hashing, network) off the window's thread.

#[tauri::command(async)]
fn state(w: State<Wallet>) -> wallet_core::State {
    w.state()
}

#[tauri::command(async)]
fn touch(a: State<Activity>) {
    a.touch();
}

#[tauri::command(async)]
fn begin_import(w: State<Wallet>, phrase: String) -> Result<Vec<Account>> {
    w.begin_import(&Zeroizing::new(phrase))
}

#[tauri::command(async)]
fn draft_accounts(w: State<Wallet>, start: u32) -> Result<Vec<Account>> {
    w.draft_accounts(start)
}

#[tauri::command(async)]
fn cancel_setup(w: State<Wallet>) {
    w.cancel_setup();
}

#[tauri::command(async)]
fn begin_create(w: State<Wallet>) -> Result<NewWords> {
    w.begin_create()
}

#[tauri::command(async)]
fn created_words(w: State<Wallet>) -> Result<NewWords> {
    w.created_words()
}

#[tauri::command(async)]
fn confirm_backup(w: State<Wallet>, answers: Vec<String>) -> Result<Vec<Account>> {
    w.confirm_backup(&Zeroizing::new(answers))
}

#[tauri::command(async)]
fn finish_setup(window: WebviewWindow, w: State<Wallet>, a: State<Activity>, index: u32, password: String) -> Result<wallet_core::State> {
    a.touch();
    let s = w.finish_setup(index, &Zeroizing::new(password))?;
    protect(&window, false);
    Ok(s)
}

#[tauri::command(async)]
fn unlock(w: State<Wallet>, a: State<Activity>, password: String) -> Result<wallet_core::State> {
    a.touch();
    w.unlock(&Zeroizing::new(password))
}

#[tauri::command(async)]
fn lock(app: AppHandle) {
    lock_now(&app);
}

#[tauri::command(async)]
fn balance(w: State<Wallet>, network: String) -> Result<String> {
    w.balance(&network)
}

#[tauri::command(async)]
fn eth_price(w: State<Wallet>, network: String) -> Result<Option<Price>> {
    w.eth_price(&network)
}

#[tauri::command(async)]
fn latest_block(w: State<Wallet>, network: String) -> Result<Block> {
    w.latest_block(&network)
}

#[tauri::command(async)]
fn tx_status(w: State<Wallet>, network: String, hash: String) -> Result<&'static str> {
    w.tx_status(&network, &hash)
}

#[tauri::command(async)]
fn copy_address(app: AppHandle, w: State<Wallet>) -> Result<()> {
    let address = w.state().address.ok_or("The wallet is locked.")?;
    app.clipboard().write_text(address).map_err(|e| format!("Could not copy. {e}"))
}

#[tauri::command(async)]
fn open_explorer(app: AppHandle, w: State<Wallet>, network: String, kind: String, id: String) -> Result<()> {
    let url = w.explorer_url(&network, &kind, &id)?;
    app.opener().open_url(url, None::<&str>).map_err(|e| format!("Could not open your browser. {e}"))
}

#[tauri::command(async)]
fn send(window: WebviewWindow, w: State<Wallet>, request: SendRequest) -> Result<SendResult> {
    let q = w.prepare_send(&request)?;
    let mut text = format!(
        "Send {} {s}?\n\nTo:\n{}\n\nNetwork: {}\n\nNetwork fee: up to {} {s}\n\nMost you can spend: {} {s}",
        q.amount, q.to, q.network, q.max_fee, q.max_total, s = q.symbol
    );
    for warning in &q.warnings {
        text.push_str(&format!("\n\nWARNING: {warning}"));
    }
    text.push_str("\n\nCheck the whole address. This cannot be undone.");
    match ask(&window, "Confirm transaction", text, "Send") {
        Ok(true) => w.confirm_send(q.id),
        other => {
            w.cancel_send();
            other.map(|_| SendResult { status: "cancelled", hash: None })
        }
    }
}

#[tauri::command(async)]
fn forget(window: WebviewWindow, w: State<Wallet>) -> Result<bool> {
    let text = if cfg!(mobile) { "Remove this wallet from this phone?" } else { "Remove this wallet from this PC?" };
    let text = format!("{text}\n\nYour ETH stays on the blockchain, but you will need your recovery phrase to get back in. If you do not have it written down, press Cancel.");
    if !ask(&window, "Remove wallet", text, "Remove")? {
        return Ok(false);
    }
    w.forget()?;
    let _ = std::fs::remove_file(&window.state::<BioFile>().0);
    protect(&window, true);
    Ok(true)
}

// ---- fingerprint unlock (Android) ----
//
// The password is encrypted by a key inside the phone's secure hardware. That key only works
// right after a strong fingerprint or face check, and Android destroys it if a new fingerprint is
// added. Only this Rust code ever sees the decrypted password: it goes straight to unlock and is
// never sent to the page.

/// Where the encrypted password is kept, next to the wallet file.
struct BioFile(PathBuf);

#[derive(Serialize)]
struct BioStatus {
    available: bool,
    enabled: bool,
}

#[cfg(target_os = "android")]
fn bio_cipher(app: &AppHandle, encrypt: Option<String>, decrypt: Option<String>) -> Result<Zeroizing<String>> {
    use tauri_plugin_biometric::{AuthOptions, BiometricExt};
    let options = AuthOptions {
        title: Some(if encrypt.is_some() { "Turn on fingerprint unlock" } else { "Unlock Sentinel" }.into()),
        cancel_title: Some("Use password".into()),
        confirmation_required: Some(false),
        data_to_encrypt: encrypt,
        data_to_decrypt: decrypt,
        ..Default::default()
    };
    match app.biometric().biometric_cipher("Confirm it is you".into(), options) {
        Ok(r) => Ok(Zeroizing::new(r.data)),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(target_os = "android")]
fn bio_available(app: &AppHandle) -> bool {
    use tauri_plugin_biometric::BiometricExt;
    app.biometric().status().is_ok_and(|s| s.is_available)
}

#[cfg(not(target_os = "android"))]
fn bio_available(_: &AppHandle) -> bool {
    false
}

#[tauri::command(async)]
fn biometric_status(app: AppHandle, file: State<BioFile>) -> BioStatus {
    let available = bio_available(&app);
    BioStatus { available, enabled: available && file.0.exists() }
}

#[tauri::command(async)]
fn enable_biometric(app: AppHandle, w: State<Wallet>, file: State<BioFile>, password: String) -> Result<BioStatus> {
    let password = Zeroizing::new(password);
    if !w.state().unlocked {
        return Err("Unlock the wallet first.".into());
    }
    w.check_password(&password)?;
    #[cfg(target_os = "android")]
    {
        let sealed = bio_cipher(&app, Some(password.to_string()), None)
            .map_err(|_| "Fingerprint unlock was not turned on. Try again.".to_string())?;
        std::fs::write(&file.0, sealed.as_bytes()).map_err(|e| format!("Could not save. {e}"))?;
        Ok(biometric_status(app.clone(), file))
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, file);
        Err("Fingerprint unlock is only available on Android.".into())
    }
}

#[tauri::command(async)]
fn disable_biometric(app: AppHandle, file: State<BioFile>) -> BioStatus {
    let _ = std::fs::remove_file(&file.0);
    biometric_status(app.clone(), file)
}

#[tauri::command(async)]
fn biometric_unlock(app: AppHandle, w: State<Wallet>, a: State<Activity>, file: State<BioFile>) -> Result<wallet_core::State> {
    let sealed = std::fs::read_to_string(&file.0).map_err(|_| "Fingerprint unlock is not turned on.".to_string())?;
    #[cfg(target_os = "android")]
    {
        let password = match bio_cipher(&app, None, Some(sealed)) {
            Ok(p) => p,
            // The key is gone, usually because a fingerprint was added. Only the password works now.
            Err(e) if e.contains("initialize the cipher") || e.contains("nvalidated") => {
                let _ = std::fs::remove_file(&file.0);
                return Err("Fingerprints on this phone changed, so fingerprint unlock was turned off. Use your password, then turn it on again in Settings.".into());
            }
            Err(_) => return Err("Fingerprint unlock was cancelled. You can use your password.".into()),
        };
        a.touch();
        w.unlock(&password).inspect_err(|_| {
            let _ = std::fs::remove_file(&file.0);
        })
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, w, a, sealed);
        Err("Fingerprint unlock is only available on Android.".into())
    }
}

/// When the app went into the background (phones only).
#[cfg(mobile)]
struct Away(Mutex<Option<Instant>>);

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _, _| {
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.unminimize();
            let _ = w.set_focus();
        }
    }));
    #[cfg(target_os = "android")]
    let builder = builder.plugin(tauri_plugin_biometric::init());
    #[cfg(mobile)]
    let builder = builder.manage(Away(Mutex::new(None))).on_window_event(|window, event| {
        let away = window.state::<Away>();
        let mut since = away.0.lock().unwrap_or_else(|e| e.into_inner());
        match event {
            tauri::WindowEvent::Suspended => *since = Some(Instant::now()),
            tauri::WindowEvent::Resumed => {
                // A short trip away, such as the fingerprint prompt, does not count.
                if since.take().is_some_and(|t| t.elapsed() > AWAY_LIMIT) {
                    lock_now(window.app_handle());
                }
            }
            _ => {}
        }
    });
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let file = wallet_core::vault_path(&app.path().data_dir()?);
            app.manage(BioFile(file.with_file_name("biometric.txt")));
            let wallet = Wallet::new(file, wallet_core::default_networks());
            let setting_up = !wallet.state().has_wallet;
            app.manage(wallet);
            app.manage(Activity(Mutex::new(Instant::now())));

            let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()));
            #[cfg(desktop)]
            let window = window
                .title("Sentinel")
                .inner_size(1080.0, 680.0)
                .min_inner_size(900.0, 600.0)
                .background_color(tauri::window::Color(13, 11, 16, 255))
                // Hide from screenshots and screen sharing while a phrase is typed or shown.
                .content_protected(setting_up);
            #[cfg(mobile)]
            let _ = setting_up;
            window
                // Keep nothing the page sees: no history, cache or form data on disk.
                .incognito(true)
                .general_autofill_enabled(false)
                // The page may never leave the app's own files.
                .on_navigation(|url| {
                    let dev_server = tauri::is_dev() && url.host_str() == Some("127.0.0.1");
                    let app_files = match url.scheme() {
                        "tauri" => url.host_str() == Some("localhost"),
                        "http" | "https" => url.host_str() == Some("tauri.localhost"),
                        _ => false,
                    };
                    app_files || dev_server
                })
                .build()?;

            let handle = app.handle().clone();
            std::thread::spawn(move || loop {
                const TICK: Duration = Duration::from_secs(5);
                let before = SystemTime::now();
                std::thread::sleep(TICK);
                // A big jump in the clock means the device was asleep.
                let slept = before.elapsed().map_or(true, |d| d > TICK * 6);
                // The quieter of the two: no use of this app, or no keyboard or mouse use at all.
                let idle = handle.state::<Activity>().idle().max(system_idle().unwrap_or_default());
                let wallet = handle.state::<Wallet>();
                if slept || (wallet.state().unlocked && idle >= AUTO_LOCK) || (wallet.setting_up() && idle >= SETUP_LIMIT) {
                    lock_now(&handle);
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            state, touch, begin_import, draft_accounts, cancel_setup, begin_create, created_words, confirm_backup,
            finish_setup, unlock, lock, biometric_status, enable_biometric, disable_biometric, biometric_unlock, balance, eth_price, latest_block, tx_status, copy_address, open_explorer, send, forget
        ])
        .run(tauri::generate_context!())
        .expect("could not start Sentinel");
}
