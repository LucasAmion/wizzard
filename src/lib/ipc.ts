import { Channel, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export interface Hsv {
  h: number;
  s: number;
  v: number;
}

export interface Rgb {
  r: number;
  g: number;
  b: number;
}

export type ColourModeKind = "constant";

export interface ConstantColourConfig {
  colour: Hsv;
}

export interface ColourConfig {
  mode: ColourModeKind;
  constant: ConstantColourConfig;
}

export type BrightnessModeKind = "constant";

export interface ConstantBrightnessConfig {
  value: number;
}

export interface BrightnessConfig {
  mode: BrightnessModeKind;
  constant: ConstantBrightnessConfig;
}

export interface BulbConfig {
  id: string;
  name: string;
  mac: string;
  ip: string;
  model?: string;
  firmware?: string;
  enabled: boolean;
  colour: ColourConfig;
  brightness: BrightnessConfig;
}

export type Theme = "dark";
export type OnQuitBehaviour = "keep_last_colour";

export interface Settings {
  theme: Theme;
  tick_rate_hz: number;
  on_quit: OnQuitBehaviour;
}

export interface AppConfig {
  schema_version: number;
  bulbs: BulbConfig[];
  favourite_colours: string[];
  settings: Settings;
}

export interface DiscoveredBulb {
  mac: string;
  ip: string;
  port: number;
  model?: string;
  firmware?: string;
  bulb_class?: string;
  supports_colour: boolean;
  supports_kelvin: boolean;
  already_saved: boolean;
}

export type DiscoveryEvent =
  | { kind: "found"; bulb: DiscoveredBulb }
  | { kind: "finished" };

export interface ConnectBulbRequest {
  name: string;
  mac: string;
  ip: string;
  port?: number;
  model?: string;
  firmware?: string;
}

export type BulbReachability = "checking" | "online" | "offline";

export interface BulbPreview {
  id: string;
  reachability: BulbReachability;
  enabled: boolean;
  colour: Hsv;
  brightness: number;
  effective_v: number;
  rgb: Rgb;
  hex: string;
  rssi?: number;
}

export interface PreviewBatch {
  bulbs: BulbPreview[];
}

export interface BulbPowerSynced {
  id: string;
  enabled: boolean;
}

export interface ResolvedBulb {
  id: string;
  mac: string;
  previous_ip: string;
  current_ip: string;
  port: number;
  model?: string;
  firmware?: string;
}

export function getAppState(): Promise<AppConfig> {
  return invoke<AppConfig>("get_app_state");
}

export function startDiscovery(
  onEventCallback: (event: DiscoveryEvent) => void,
  durationMs?: number,
): Promise<number> {
  const onEvent = new Channel<DiscoveryEvent>();
  onEvent.onmessage = onEventCallback;
  return invoke<number>("start_discovery", {
    onEvent,
    durationMs: durationMs ?? null,
  });
}

export function stopDiscovery(scanId?: number): Promise<void> {
  return invoke<void>("stop_discovery", { scanId: scanId ?? null });
}

export function connectBulb(
  request: ConnectBulbRequest,
): Promise<BulbConfig> {
  return invoke<BulbConfig>("connect_bulb", { request });
}

export function renameBulb(id: string, name: string): Promise<BulbConfig> {
  return invoke<BulbConfig>("rename_bulb", { id, name });
}

export function forgetBulb(id: string): Promise<void> {
  return invoke<void>("forget_bulb", { id });
}

export function setBulbEnabled(
  id: string,
  enabled: boolean,
): Promise<BulbConfig> {
  return invoke<BulbConfig>("set_bulb_enabled", { id, enabled });
}

export function setConstantColour(
  id: string,
  colour: Hsv,
): Promise<BulbConfig> {
  return invoke<BulbConfig>("set_constant_colour", { id, colour });
}

export function setConstantBrightness(
  id: string,
  value: number,
): Promise<BulbConfig> {
  return invoke<BulbConfig>("set_constant_brightness", { id, value });
}

export function addFavouriteColour(hex: string): Promise<string[]> {
  return invoke<string[]>("add_favourite_colour", { hex });
}

export function removeFavouriteColour(hex: string): Promise<string[]> {
  return invoke<string[]>("remove_favourite_colour", { hex });
}

export function updateSettings(settings: Settings): Promise<Settings> {
  return invoke<Settings>("update_settings", { settings });
}

export function onBulbsResolved(
  callback: (resolved: ResolvedBulb[]) => void,
): Promise<UnlistenFn> {
  return listen<ResolvedBulb[]>("bulbs-resolved", (event) => {
    callback(event.payload);
  });
}

export function onBulbPowerSynced(
  callback: (synced: BulbPowerSynced) => void,
): Promise<UnlistenFn> {
  return listen<BulbPowerSynced>("bulb-power-synced", (event) => {
    callback(event.payload);
  });
}

export function subscribePreviews(
  onBatch: (batch: PreviewBatch) => void,
): Promise<number> {
  const onEvent = new Channel<PreviewBatch>();
  onEvent.onmessage = onBatch;
  return invoke<number>("subscribe_previews", { onEvent });
}

export function unsubscribePreviews(subscriptionId?: number): Promise<void> {
  return invoke<void>("unsubscribe_previews", {
    subscriptionId: subscriptionId ?? null,
  });
}
