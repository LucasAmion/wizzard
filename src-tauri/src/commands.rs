use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use wizzard_core::colour::Hsv;
use wizzard_core::config::{AppConfig, BulbConfig, Settings};

use crate::state::{AppState, ConnectBulbRequest, DiscoveryEvent, PreviewBatch};

#[tauri::command]
pub async fn get_app_state(state: State<'_, AppState>) -> Result<AppConfig, String> {
    Ok(state.get_config().await)
}

#[tauri::command]
pub async fn start_discovery(
    app_handle: AppHandle,
    state: State<'_, AppState>,
    on_event: Channel<DiscoveryEvent>,
    duration_ms: Option<u64>,
) -> Result<u64, String> {
    state
        .start_discovery(app_handle, on_event, duration_ms)
        .await
}

#[tauri::command]
pub async fn stop_discovery(
    state: State<'_, AppState>,
    scan_id: Option<u64>,
) -> Result<(), String> {
    state.stop_discovery(scan_id).await;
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

#[tauri::command]
pub async fn add_favourite_colour(
    state: State<'_, AppState>,
    hex: String,
) -> Result<Vec<String>, String> {
    state.add_favourite_colour(&hex).await
}

#[tauri::command]
pub async fn remove_favourite_colour(
    state: State<'_, AppState>,
    hex: String,
) -> Result<Vec<String>, String> {
    state.remove_favourite_colour(&hex).await
}

#[tauri::command]
pub async fn update_settings(
    state: State<'_, AppState>,
    settings: Settings,
) -> Result<Settings, String> {
    state.update_settings(settings).await
}

#[tauri::command]
pub async fn subscribe_previews(
    state: State<'_, AppState>,
    on_event: Channel<PreviewBatch>,
) -> Result<u64, String> {
    Ok(state.subscribe_previews(on_event).await)
}

#[tauri::command]
pub async fn unsubscribe_previews(
    state: State<'_, AppState>,
    subscription_id: Option<u64>,
) -> Result<(), String> {
    state.unsubscribe_previews(subscription_id).await;
    Ok(())
}
