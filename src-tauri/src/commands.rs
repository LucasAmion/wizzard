use tauri::State;
use tauri::ipc::Channel;
use wizzard_core::colour::Hsv;
use wizzard_core::config::{AppConfig, BulbConfig};
use wizzard_core::discovery::DiscoveredBulb;

use crate::state::{AppState, ConnectBulbRequest};

#[tauri::command]
pub async fn get_app_state(state: State<'_, AppState>) -> Result<AppConfig, String> {
    Ok(state.get_config().await)
}

#[tauri::command]
pub async fn start_discovery(
    state: State<'_, AppState>,
    on_event: Channel<DiscoveredBulb>,
) -> Result<(), String> {
    state.start_discovery(on_event).await
}

#[tauri::command]
pub async fn stop_discovery(state: State<'_, AppState>) -> Result<(), String> {
    state.stop_discovery().await;
    Ok(())
}

#[tauri::command]
pub async fn connect_bulb(
    state: State<'_, AppState>,
    request: ConnectBulbRequest,
) -> Result<BulbConfig, String> {
    state.connect_bulb(request).await
}

#[tauri::command]
pub async fn rename_bulb(
    state: State<'_, AppState>,
    id: String,
    name: String,
) -> Result<BulbConfig, String> {
    state.rename_bulb(&id, &name).await
}

#[tauri::command]
pub async fn forget_bulb(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.forget_bulb(&id).await
}

#[tauri::command]
pub async fn set_bulb_enabled(
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> Result<BulbConfig, String> {
    state.set_bulb_enabled(&id, enabled).await
}

#[tauri::command]
pub async fn set_constant_colour(
    state: State<'_, AppState>,
    id: String,
    colour: Hsv,
) -> Result<BulbConfig, String> {
    state.set_constant_colour(&id, colour).await
}

#[tauri::command]
pub async fn set_constant_brightness(
    state: State<'_, AppState>,
    id: String,
    value: f32,
) -> Result<BulbConfig, String> {
    state.set_constant_brightness(&id, value).await
}
