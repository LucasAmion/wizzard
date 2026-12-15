import type { HsvColor } from "react-colorful";
import type { Hsv } from "./ipc";

export function clamp(value: number, min: number, max: number): number {
  if (!Number.isFinite(value)) return min;
  return Math.min(max, Math.max(min, value));
}

export function normaliseHsv(hsv: Hsv): Hsv {
  const h = Number.isFinite(hsv.h) ? ((hsv.h % 360) + 360) % 360 : 0;
  return {
    h,
    s: clamp(hsv.s, 0, 1),
    v: clamp(hsv.v, 0, 1),
  };
}

export function hsvToPicker(hsv: Hsv): HsvColor {
  const norm = normaliseHsv(hsv);
  return {
    h: norm.h,
    s: norm.s * 100,
    v: norm.v * 100,
  };
}

export function pickerToHsv(color: HsvColor): Hsv {
  return normaliseHsv({
    h: color.h,
    s: color.s / 100,
    v: color.v / 100,
  });
}

export function hsvToHex(hsv: Hsv, brightness = 1): string {
  const norm = normaliseHsv(hsv);
  const h = norm.h;
  const s = norm.s;
  const v = clamp(norm.v * clamp(brightness, 0, 1), 0, 1);

  const c = v * s;
  const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
  const m = v - c;

  let r: number;
  let g: number;
  let b: number;
  if (h < 60) {
    [r, g, b] = [c, x, 0];
  } else if (h < 120) {
    [r, g, b] = [x, c, 0];
  } else if (h < 180) {
    [r, g, b] = [0, c, x];
  } else if (h < 240) {
    [r, g, b] = [0, x, c];
  } else if (h < 300) {
    [r, g, b] = [x, 0, c];
  } else {
    [r, g, b] = [c, 0, x];
  }

  const toHex = (ch: number) =>
    Math.round((ch + m) * 255)
      .toString(16)
      .padStart(2, "0");

  return `#${toHex(r)}${toHex(g)}${toHex(b)}`;
}

export function hexToHsv(input: string): Hsv | null {
  const digits = input.trim().replace(/^#/, "");
  if (!/^[0-9a-fA-F]{6}$/.test(digits)) {
    return null;
  }

  const r = Number.parseInt(digits.slice(0, 2), 16) / 255;
  const g = Number.parseInt(digits.slice(2, 4), 16) / 255;
  const b = Number.parseInt(digits.slice(4, 6), 16) / 255;

  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const delta = max - min;

  let h = 0;
  if (delta !== 0) {
    if (max === r) {
      h = 60 * (((g - b) / delta) % 6);
    } else if (max === g) {
      h = 60 * ((b - r) / delta + 2);
    } else {
      h = 60 * ((r - g) / delta + 4);
    }
  }
  if (h < 0) h += 360;

  const s = max === 0 ? 0 : delta / max;
  return normaliseHsv({ h, s, v: max });
}

export function formatMac(mac: string): string {
  const clean = mac.replace(/[^0-9a-fA-F]/g, "").toLowerCase();
  if (clean.length !== 12) return mac;
  return clean.match(/.{2}/g)?.join(":") ?? mac;
}
