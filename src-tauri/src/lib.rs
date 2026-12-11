mod commands;
mod state;

use tauri::Manager;

use crate::state::AppState;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .manage(AppState::new())
        .invoke_handler(tauri::generate_handler![
            commands::get_app_state,
            commands::start_discovery,
            commands::stop_discovery,
            commands::connect_bulb,
            commands::rename_bulb,
            commands::forget_bulb,
            commands::set_bulb_enabled,
            commands::set_constant_colour,
            commands::set_constant_brightness,
        ])
        .build(tauri::generate_context!())
        .expect("error while building WiZzard");

    app.run(|app_handle, event| {
        if let tauri::RunEvent::Exit = event {
            let state = app_handle.state::<AppState>().inner().clone();
            tauri::async_runtime::block_on(state.shutdown_all());
        }
    });
}
