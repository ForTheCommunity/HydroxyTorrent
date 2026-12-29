#[cfg(any(target_os = "android", target_arch = "wasm32"))]
use hydroxy_ui::app_for_rc;
#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
))]
use hydroxy_ui::app_for_rc_and_ready;

pub const APP_ID: &str = "io.gitlab.ForTheCommunity.hydroxy_rc";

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

    let launch_args: Vec<String> = rune::extra_args().to_vec();

    app_for_rc_and_ready(false, move |handle, _| {
        for arg in &launch_args {
            let a = arg.clone();
            handle.update(move |s, tx| hydroxy_ui::handle_open_url(s, &a, tx));
        }
    })
    .run();
}

#[cfg(target_os = "android")]
pub fn android_start() {
    app_for_rc(false).run();
}

#[cfg(target_os = "android")]
rune::android_main!(android_start);

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn wasm_start() {
    app_for_rc(true).run();
}
