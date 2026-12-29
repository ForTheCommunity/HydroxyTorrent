#[cfg(target_os = "android")]
pub mod android_jni;
pub mod engine_backend;
pub mod logging;

use std::sync::Arc;

#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
))]
use std::sync::Mutex;

use hydroxy_ui_core::HydroxyBackend;
#[cfg(target_os = "android")]
use hydroxy_ui::app_with_backend;
#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
))]
use hydroxy_ui::{app_with_backend_and_ready, handle_open_url};
use rune::Tx;

use crate::engine_backend::DirectEngineBackend;

pub const APP_ID: &str = "io.gitlab.ForTheCommunity.hydroxy_torrent";

#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
))]
pub fn run_desktop() {
    let headless = rune::is_headless();
    rune::set_app_id(APP_ID);
    rune::url_schemes(["magnet"]);

    if !headless && !rune::single_instance(APP_ID) {
        return;
    }

    let backend: Arc<dyn HydroxyBackend> = if headless {
        // Headless --snap / --tree / --script runs stay side-effect free (no engine sockets).
        Arc::new(hydroxy_ui_core::HttpDaemonBackend::new(None))
    } else {
        match DirectEngineBackend::start(None, None, None) {
            Ok(engine) => engine,
            Err(e) => {
                eprintln!("Failed to initialize Hydroxide engine: {e}");
                return;
            }
        }
    };

    let tray_slot: Arc<Mutex<Option<rune::Tray>>> = Arc::new(Mutex::new(None));
    let ready_tray = Arc::clone(&tray_slot);
    let launch_args: Vec<String> = rune::extra_args().to_vec();

    app_with_backend_and_ready(Arc::clone(&backend), move |handle, _| {
        // Forward any magnet: or .torrent CLI args passed at launch.
        for arg in &launch_args {
            let a = arg.clone();
            handle.update(move |s, tx: &mut Tx| handle_open_url(s, &a, tx));
        }

        if !headless {
            install_desktop_tray(handle.clone(), Arc::clone(&ready_tray));
        }
    })
    .on_quit(move |s, _tx: &mut Tx| {
        if let Some(ref b) = s.backend {
            let b = Arc::clone(b);
            let _ = hydroxy_ui::state::ui_tokio_handle().block_on(b.shutdown());
        }
    })
    .run();

    drop(tray_slot.lock().unwrap_or_else(|e| e.into_inner()).take());
}

#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
))]
fn install_desktop_tray(
    handle: rune::AppHandle<hydroxy_ui::state::HydroxyUiState>,
    tray_slot: Arc<Mutex<Option<rune::Tray>>>,
) {
    use rune::{Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};

    const SIZE: u32 = 32;
    let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
    let center = (SIZE as f32 - 1.0) * 0.5;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            let ring = (1.5 - (dist - 10.0).abs()).clamp(0.0, 1.0);
            let core = (4.0 - dist).clamp(0.0, 1.0);
            let alpha = (ring.max(core) * 255.0).round() as u8;
            let idx = ((y * SIZE + x) * 4) as usize;
            pixels[idx..idx + 4].copy_from_slice(&[0, 255, 102, alpha]);
        }
    }
    let icon = TrayIcon::rgba(SIZE, SIZE, pixels);
    let menu = vec![
        TrayItem::action("show", "Show Hydroxide"),
        TrayItem::action("add", "Add Torrent / Magnet…"),
        TrayItem::Separator,
        TrayItem::action("quit", "Quit Hydroxide"),
    ];
    let spec = TraySpec::new(APP_ID, "Hydroxide", icon)
        .tooltip("Hydroxide — HydroxyTorrent")
        .menu(menu);

    if let Ok(tray) = Tray::new(spec, move |event: TrayEvent| match event {
        TrayEvent::Activate { token } => {
            if let Some(tok) = token {
                handle.activate(tok);
            } else {
                handle.open();
            }
        }
        TrayEvent::Menu(id) => match id.as_str() {
            "show" => handle.open(),
            "add" => {
                handle.open();
                handle.update(|s, _tx| {
                    s.open_add_torrent_modal(
                        hydroxy_ui::state::AddSourceMode::Magnet,
                        None,
                        None,
                    );
                });
            }
            "quit" => handle.quit(),
            _ => {}
        },
        _ => {}
    }) {
        *tray_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(tray);
    }
}

#[cfg(target_os = "android")]
pub fn android_start() {
    use android_jni::JniAndroidStorageBridge;
    use hydroxy_ui::state::AndroidStorageBridge;

    let bridge = Arc::new(JniAndroidStorageBridge);
    if bridge.has_all_files_access()
        && let Some((internal, external, saf_uri)) = JniAndroidStorageBridge::load_saved_bootstrap()
    {
        if let Ok(backend) = bridge.launch_engine(internal, external, saf_uri) {
            app_with_backend(backend).run();
            return;
        }
    }

    hydroxy_ui::app_for_android_setup(bridge, None).run();
}

#[cfg(target_os = "android")]
rune::android_main!(android_start);
