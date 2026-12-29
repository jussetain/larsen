//! Intégration bureau Windows : contrôles multimédias du système (SMTC : menu
//! volume, touches multimédia du clavier), icône dans la zone de notification,
//! « fermer dans la zone de notification » et mode mini-lecteur.
//! Module de bureau seulement : sur mobile, src/mobile.rs le remplace.
//!
//! Le lecteur vit dans la page : Rust ne fait que relayer. La page envoie
//! l'état (`desktop_now_playing`, `desktop_playback`) et reçoit les commandes
//! sur l'événement `onde://media` ("play", "pause", "toggle", "next", "prev",
//! "stop", "seek-fwd", "seek-back", { "seek": secondes }) et `onde://desktop`
//! ("quit", { "closeToTray": bool }).

use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use tauri::{
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent},
    App, AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, PhysicalSize, Runtime, State,
    WebviewWindow, Window, WindowEvent, Wry,
};

const MAIN: &str = "main";
const MIN_SIZE: (f64, f64) = (520.0, 420.0);
const MINI_SIZE: (f64, f64) = (440.0, 132.0);

struct Geometry {
    pos: PhysicalPosition<i32>,
    size: PhysicalSize<u32>,
    maximized: bool,
}

pub struct Desktop {
    close_to_tray: AtomicBool,
    mini: Mutex<Option<Geometry>>,
    tray: Mutex<Option<TrayIcon>>,
    play_item: Mutex<Option<MenuItem<Wry>>>,
    close_item: Mutex<Option<CheckMenuItem<Wry>>>,
    #[cfg(windows)]
    smtc: Mutex<Option<souvlaki::MediaControls>>,
    /// Grande icône posée sur la fenêtre (poignée Windows, 0 : celle du programme).
    #[cfg(windows)]
    big_icon: Mutex<isize>,
}

fn emit_media(app: &AppHandle, v: Value) {
    let _ = app.emit_to(MAIN, "onde://media", v);
}

fn show_main<R: Runtime>(app: &AppHandle<R>) {
    if let Some(w) = app.get_webview_window(MAIN) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// À appeler dans `setup`, une fois la fenêtre principale créée.
pub fn setup(app: &mut App) -> tauri::Result<()> {
    let handle = app.handle().clone();
    let state = Desktop {
        close_to_tray: AtomicBool::new(false),
        mini: Mutex::new(None),
        tray: Mutex::new(None),
        play_item: Mutex::new(None),
        close_item: Mutex::new(None),
        #[cfg(windows)]
        smtc: Mutex::new(None),
        #[cfg(windows)]
        big_icon: Mutex::new(0),
    };

    // ── Zone de notification ──
    let play = MenuItem::with_id(app, "tray-toggle", "Lecture", true, None::<&str>)?;
    let prev = MenuItem::with_id(app, "tray-prev", "Précédent", true, None::<&str>)?;
    let next = MenuItem::with_id(app, "tray-next", "Suivant", true, None::<&str>)?;
    let show = MenuItem::with_id(app, "tray-show", "Afficher Larsen", true, None::<&str>)?;
    let close = CheckMenuItem::with_id(app, "tray-close", "Fermer dans la zone de notification", true, false, None::<&str>)?;
    let quit = MenuItem::with_id(app, "tray-quit", "Quitter", true, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&play, &prev, &next, &sep1, &show, &close, &sep2, &quit])?;

    let mut tb = TrayIconBuilder::with_id("onde")
        .tooltip("Larsen")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, ev| match ev.id().as_ref() {
            "tray-toggle" => emit_media(app, json!("toggle")),
            "tray-prev" => emit_media(app, json!("prev")),
            "tray-next" => emit_media(app, json!("next")),
            "tray-show" => show_main(app),
            "tray-close" => {
                let d = app.state::<Desktop>();
                let on = !d.close_to_tray.load(Ordering::Relaxed);
                d.close_to_tray.store(on, Ordering::Relaxed);
                if let Some(i) = d.close_item.lock().unwrap().as_ref() {
                    let _ = i.set_checked(on);
                }
                let _ = app.emit_to(MAIN, "onde://desktop", json!({ "closeToTray": on }));
            }
            "tray-quit" => quit_app(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, ev| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tb = tb.icon(icon.clone());
    }
    let tray = tb.build(app)?;
    *state.tray.lock().unwrap() = Some(tray);
    *state.play_item.lock().unwrap() = Some(play);
    *state.close_item.lock().unwrap() = Some(close);

    // ── Contrôles multimédias de Windows (SMTC) ──
    #[cfg(windows)]
    if let Some(w) = app.get_webview_window(MAIN) {
        if let Ok(hwnd) = w.hwnd() {
            let cfg = souvlaki::PlatformConfig { display_name: "Larsen", dbus_name: "onde", hwnd: Some(hwnd.0 as _) };
            match souvlaki::MediaControls::new(cfg) {
                Ok(mut mc) => {
                    let h = handle.clone();
                    let res = mc.attach(move |ev| {
                        use souvlaki::{MediaControlEvent as E, SeekDirection as D};
                        let v = match ev {
                            E::Play => json!("play"),
                            E::Pause => json!("pause"),
                            E::Toggle => json!("toggle"),
                            E::Next => json!("next"),
                            E::Previous => json!("prev"),
                            E::Stop => json!("stop"),
                            E::Seek(D::Forward) => json!("seek-fwd"),
                            E::Seek(D::Backward) => json!("seek-back"),
                            E::SetPosition(p) => json!({ "seek": p.0.as_secs_f64() }),
                            _ => return,
                        };
                        emit_media(&h, v);
                    });
                    if res.is_ok() {
                        *state.smtc.lock().unwrap() = Some(mc);
                    }
                }
                Err(e) => eprintln!("SMTC indisponible : {e}"),
            }
        }
    }

    app.manage(state);
    Ok(())
}

fn quit_app(app: &AppHandle) {
    // On laisse à la page une chance de prévenir Plex (« stopped ») et de sauver la file.
    let _ = app.emit_to(MAIN, "onde://desktop", json!("quit"));
    let h = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(600));
        crate::video::shutdown(&h); // mpv (vidéo) ne survit pas à Larsen
        h.exit(0);
    });
}

/// À brancher sur `Builder::on_window_event` : « fermer » masque la fenêtre si l'option est active.
pub fn on_window_event(w: &Window, ev: &WindowEvent) {
    if let WindowEvent::CloseRequested { api, .. } = ev {
        if w.label() == MAIN && w.state::<Desktop>().close_to_tray.load(Ordering::Relaxed) {
            api.prevent_close();
            let _ = w.hide();
            // La page ne sait pas qu'on ne la voit plus : on le lui dit, elle cesse de dessiner.
            let _ = w.emit_to(MAIN, "onde://window", serde_json::json!({ "visible": false }));
        }
    }
}

#[tauri::command]
pub fn desktop_now_playing(
    title: String,
    artist: String,
    album: String,
    cover: Option<String>,
    duration_ms: Option<u64>,
    d: State<Desktop>,
) {
    if let Some(t) = d.tray.lock().unwrap().as_ref() {
        let mut tip = if artist.is_empty() { title.clone() } else { format!("{title} — {artist}") };
        if tip.chars().count() > 120 {
            tip = tip.chars().take(119).collect::<String>() + "…";
        }
        let _ = t.set_tooltip(Some(if tip.is_empty() { "Larsen".to_string() } else { tip }));
    }
    #[cfg(windows)]
    if let Some(mc) = d.smtc.lock().unwrap().as_mut() {
        let _ = mc.set_metadata(souvlaki::MediaMetadata {
            title: Some(&title),
            artist: Some(&artist),
            album: Some(&album),
            cover_url: cover.as_deref().filter(|c| !c.is_empty()),
            duration: duration_ms.map(std::time::Duration::from_millis),
        });
    }
    #[cfg(not(windows))]
    let _ = (album, cover, duration_ms);
}

#[tauri::command]
pub fn desktop_playback(playing: bool, stopped: Option<bool>, position_ms: Option<u64>, d: State<Desktop>) {
    if let Some(i) = d.play_item.lock().unwrap().as_ref() {
        let _ = i.set_text(if playing { "Pause" } else { "Lecture" });
    }
    #[cfg(windows)]
    if let Some(mc) = d.smtc.lock().unwrap().as_mut() {
        use souvlaki::{MediaPlayback, MediaPosition};
        let progress = position_ms.map(|p| MediaPosition(std::time::Duration::from_millis(p)));
        let pb = if stopped.unwrap_or(false) {
            MediaPlayback::Stopped
        } else if playing {
            MediaPlayback::Playing { progress }
        } else {
            MediaPlayback::Paused { progress }
        };
        let _ = mc.set_playback(pb);
    }
    #[cfg(not(windows))]
    let _ = (stopped, position_ms);
}

#[tauri::command]
pub fn desktop_set_close_to_tray(on: bool, d: State<Desktop>) {
    d.close_to_tray.store(on, Ordering::Relaxed);
    if let Some(i) = d.close_item.lock().unwrap().as_ref() {
        let _ = i.set_checked(on);
    }
}

/// La fenêtre principale est-elle à l'écran ? (Cachée dans la zone de notification : non.)
#[tauri::command]
pub fn desktop_visible(app: AppHandle) -> bool {
    app.get_webview_window(MAIN).map(|w| w.is_visible().unwrap_or(true)).unwrap_or(true)
}

#[tauri::command]
pub fn desktop_quit(app: AppHandle) {
    crate::video::shutdown(&app); // mpv (vidéo) ne survit pas à Larsen
    app.exit(0);
}

/// Icône de la fenêtre et de la zone de notification, d'après le logo choisi (Réglages › Apparence).
/// La page envoie deux PNG carrés : `big` (barre des tâches, changement de fenêtre) et `small`
/// (zone de notification, petite icône de la fenêtre). L'icône du fichier, du raccourci et de
/// l'installateur ne change pas : elle est dans le programme.
#[tauri::command]
pub fn desktop_set_icon(big: Vec<u8>, small: Vec<u8>, window: WebviewWindow, d: State<Desktop>) -> Result<(), String> {
    const MAX: usize = 1 << 20;
    if big.is_empty() || small.is_empty() || big.len() > MAX || small.len() > MAX {
        return Err("Icône refusée.".into());
    }
    let decode = |b: &[u8]| -> Result<tauri::image::Image<'static>, String> {
        let i = image::load_from_memory_with_format(b, image::ImageFormat::Png).map_err(|_| "Icône illisible.".to_string())?.into_rgba8();
        let (w, h) = i.dimensions();
        if w != h || !(16..=512).contains(&w) {
            return Err("Icône refusée.".into());
        }
        Ok(tauri::image::Image::new_owned(i.into_raw(), w, h))
    };
    let (large, little) = (decode(&big)?, decode(&small)?);
    if let Some(t) = d.tray.lock().unwrap().as_ref() {
        t.set_icon(Some(little.clone())).map_err(|e| e.to_string())?;
    }
    // Windows : Tauri ne pose que la petite icône ; la grande (barre des tâches) est posée ici.
    #[cfg(windows)]
    {
        window.set_icon(little).map_err(|e| e.to_string())?;
        let hwnd = window.hwnd().map_err(|e| e.to_string())?.0 as isize;
        let old = std::mem::replace(&mut *d.big_icon.lock().unwrap(), win_icon::set_big(hwnd, &big));
        win_icon::destroy(old);
        let _ = large;
    }
    #[cfg(not(windows))]
    {
        window.set_icon(large).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Grande icône d'une fenêtre Windows (WM_SETICON, ICON_BIG) à partir d'un PNG.
#[cfg(windows)]
mod win_icon {
    use std::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        fn CreateIconFromResourceEx(bits: *const u8, len: u32, icon: i32, ver: u32, cx: i32, cy: i32, flags: u32) -> *mut c_void;
        fn SendMessageW(h: *mut c_void, msg: u32, w: usize, l: isize) -> isize;
        fn DestroyIcon(h: *mut c_void) -> i32;
    }
    /// Rend la poignée de l'icône posée (0 si Windows l'a refusée : l'icône d'avant reste).
    pub fn set_big(hwnd: isize, png: &[u8]) -> isize {
        // 0x00030000 : format d'icône moderne (PNG accepté) ; taille 0 : celle de l'image.
        let icon = unsafe { CreateIconFromResourceEx(png.as_ptr(), png.len() as u32, 1, 0x0003_0000, 0, 0, 0) };
        if !icon.is_null() {
            unsafe { SendMessageW(hwnd as *mut c_void, 0x0080, 1, icon as isize) };
        }
        icon as isize
    }
    pub fn destroy(icon: isize) {
        if icon != 0 {
            unsafe { DestroyIcon(icon as *mut c_void) };
        }
    }
}

/// Bascule la fenêtre principale en mini-lecteur (petite, toujours au premier plan) et inversement.
#[tauri::command]
pub fn desktop_mini(on: bool, size: Option<(f64, f64)>, window: WebviewWindow, d: State<Desktop>) -> Result<(), String> {
    // Taille demandée (image dans l'image de la vidéo), bornée ; sinon celle du mini-lecteur.
    let (w, h) = size.map(|(w, h)| (w.clamp(320.0, 960.0), h.clamp(100.0, 540.0))).unwrap_or(MINI_SIZE);
    let e = |e: tauri::Error| e.to_string();
    let mut saved = d.mini.lock().unwrap();
    if on {
        if saved.is_none() {
            *saved = Some(Geometry {
                pos: window.outer_position().map_err(e)?,
                size: window.outer_size().map_err(e)?,
                maximized: window.is_maximized().unwrap_or(false),
            });
        }
        if window.is_maximized().unwrap_or(false) {
            window.unmaximize().map_err(e)?;
        }
        let _ = window.set_fullscreen(false);
        window.set_min_size(Some(LogicalSize::new(320.0, 100.0))).map_err(e)?;
        window.set_size(LogicalSize::new(w, h)).map_err(e)?;
        window.set_always_on_top(true).map_err(e)?;
    } else {
        window.set_always_on_top(false).map_err(e)?;
        window.set_min_size(Some(LogicalSize::new(MIN_SIZE.0, MIN_SIZE.1))).map_err(e)?;
        if let Some(g) = saved.take() {
            window.set_size(g.size).map_err(e)?;
            window.set_position(g.pos).map_err(e)?;
            if g.maximized {
                window.maximize().map_err(e)?;
            }
        } else {
            window.set_size(LogicalSize::new(1320.0, 840.0)).map_err(e)?;
            window.center().map_err(e)?;
        }
    }
    Ok(())
}
