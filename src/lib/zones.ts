/**
 * Where a lighting zone sits on the device art.
 *
 * The device tells us a zone's *location* (primary, logo, …) but not where that
 * is in the picture, so the position is approximated per device category. Good
 * enough to read at a glance: a G502's logo glow lands on the palm, its primary
 * glow on the scroll wheel — which is what the real mouse does.
 *
 * Coordinates are fractions of the art box, so they hold at any size and work
 * for both the SVG drawing and a user-supplied photo.
 */
import type { DeviceKind } from "$lib/types";

export interface ZoneSpot {
  /** 0–1 across, 0–1 down. */
  x: number;
  y: number;
  /** Blob radius as a fraction of the box width. */
  r: number;
}

/**
 * Per-product overrides, keyed by product id.
 *
 * The device reports only a *location* ("Primary", "Logo"), never a position,
 * and what those mean physically differs per model: a G502's Primary zone is
 * the DPI indicator on its left flank, not the scroll wheel — it has no wheel
 * lighting at all. There is no way to derive this, so it is data, and the user
 * can override it by dragging (see `zonePositions` in the device profile).
 */
/** G502 X PLUS LIGHTSYNC RGB Y-strip along the lower-mid body (1200 x 1037 top render). */
const G502X_PLUS_ZONES: Record<string, ZoneSpot> = {
  Primary: { x: 0.52, y: 0.72, r: 0.22 },
  Logo: { x: 0.435, y: 0.59, r: 0.14 },
  Left: { x: 0.41, y: 0.69, r: 0.14 },
  Right: { x: 0.63, y: 0.71, r: 0.14 },
  Combined: { x: 0.52, y: 0.72, r: 0.24 },
  "Primary 1": { x: 0.375, y: 0.615, r: 0.09 },
  "Primary 2": { x: 0.425, y: 0.705, r: 0.09 },
  "Primary 3": { x: 0.515, y: 0.728, r: 0.09 },
  "Primary 4": { x: 0.615, y: 0.725, r: 0.09 },
  "Primary 5": { x: 0.652, y: 0.615, r: 0.09 },
  "Primary 6": { x: 0.638, y: 0.79, r: 0.09 },
};

const BY_PRODUCT: Record<string, Record<string, ZoneSpot>> = {
  // G502 LIGHTSPEED / HERO — DPI LEDs on the left flank, G logo on the palm.
  "407f": { Primary: { x: 0.3, y: 0.38, r: 0.1 }, Logo: { x: 0.52, y: 0.66, r: 0.2 } },
  c08d: { Primary: { x: 0.3, y: 0.38, r: 0.1 }, Logo: { x: 0.52, y: 0.66, r: 0.2 } },
  c08b: { Primary: { x: 0.3, y: 0.38, r: 0.1 }, Logo: { x: 0.52, y: 0.66, r: 0.2 } },
  // G502 X PLUS (Lightspeed wireless 0x4099 / USB 0xc095) — curved LIGHTSYNC RGB strip.
  "4099": G502X_PLUS_ZONES,
  c095: G502X_PLUS_ZONES,
};

/**
 * Category fallbacks, used when a product is not in the table above.
 *
 * Deliberately vague: a generic "Primary" glow sits centrally rather than
 * claiming a specific component the device may not even have.
 */
const MOUSE: Record<string, ZoneSpot> = {
  Primary: { x: 0.5, y: 0.45, r: 0.16 },
  Logo: { x: 0.5, y: 0.64, r: 0.22 },
  Left: { x: 0.24, y: 0.45, r: 0.14 },
  Right: { x: 0.76, y: 0.45, r: 0.14 },
};

const KEYBOARD: Record<string, ZoneSpot> = {
  Primary: { x: 0.5, y: 0.5, r: 0.55 },
  Logo: { x: 0.08, y: 0.3, r: 0.12 },
};

const HEADSET: Record<string, ZoneSpot> = {
  Primary: { x: 0.18, y: 0.62, r: 0.16 },
  Logo: { x: 0.82, y: 0.62, r: 0.16 },
};

const GENERIC: Record<string, ZoneSpot> = {
  Primary: { x: 0.5, y: 0.5, r: 0.34 },
  Logo: { x: 0.5, y: 0.5, r: 0.34 },
};

function table(kind: DeviceKind): Record<string, ZoneSpot> {
  switch (kind) {
    case "mouse":
      return MOUSE;
    case "keyboard":
      return KEYBOARD;
    case "headset":
      return HEADSET;
    default:
      return GENERIC;
  }
}

/**
 * Where to draw a zone's glow, best source first:
 *
 * 1. the user's own dragged position for this device,
 * 2. a per-product entry,
 * 3. the device category's fallback.
 *
 * Only step 1 can be right for user-supplied artwork, since a different photo
 * of the same mouse puts everything somewhere else.
 */
export function spotFor(
  kind: DeviceKind,
  locationName: string,
  index: number,
  options: { productIds?: number[]; overrides?: Record<string, ZoneSpot> } = {},
): ZoneSpot {
  const override = options.overrides?.[String(index)];
  if (override) return override;

  for (const id of options.productIds ?? []) {
    const spot = BY_PRODUCT[id.toString(16).padStart(4, "0")]?.[locationName];
    if (spot) return spot;
  }

  const t = table(kind);
  if (t[locationName]) return t[locationName];
  // Unknown location: spread extra zones horizontally so they stay distinct.
  return { x: Math.min(0.85, 0.25 + index * 0.25), y: 0.5, r: 0.2 };
}

/**
 * Where each assignable control sits on the device art, and where its callout
 * label goes — the layout G HUB uses to label buttons around the render.
 *
 * `dot` is the marker on the device; `label` is the text anchor. Both are
 * fractions of the art box. `side` decides which way the label reads.
 */
export interface ControlSpot {
  dot: { x: number; y: number };
  label: { x: number; y: number };
  side: "left" | "right" | "top";
}

export const MOUSE_CONTROLS: Record<string, ControlSpot> = {
  "button-1": { dot: { x: 0.4, y: 0.2 }, label: { x: 0.04, y: 0.12 }, side: "left" },
  "button-2": { dot: { x: 0.61, y: 0.2 }, label: { x: 0.96, y: 0.12 }, side: "right" },
  "button-3": { dot: { x: 0.5, y: 0.3 }, label: { x: 0.5, y: 0.02 }, side: "top" },
  "button-4": { dot: { x: 0.31, y: 0.38 }, label: { x: 0.04, y: 0.33 }, side: "left" },
  "button-5": { dot: { x: 0.31, y: 0.46 }, label: { x: 0.04, y: 0.46 }, side: "left" },
  "button-6": { dot: { x: 0.5, y: 0.45 }, label: { x: 0.96, y: 0.4 }, side: "right" },
  "wheel-left": { dot: { x: 0.43, y: 0.33 }, label: { x: 0.04, y: 0.6 }, side: "left" },
  "wheel-right": { dot: { x: 0.57, y: 0.33 }, label: { x: 0.96, y: 0.6 }, side: "right" },
};

/**
 * Button positions measured on a specific product render, for models with no
 * imported G HUB layout. `aspect` is that render's width / height, so the
 * fractions land on the right pixels.
 */
export interface RenderLayout {
  /** Product ids whose render (from `src-tauri/data/artwork-sources.tsv`) this matches. */
  productIds: number[];
  /** Render view variant (`"front"` when omitted, or `"side"`). */
  view?: string;
  aspect: number;
  spots: Record<string, ControlSpot>;
}

/** Left/right label columns sit just beside the mouse, inside the render's margins. */
const L = 0.25;
const R = 0.75;

/**
 * G502 X PLUS, top view (`g502-x-plus-top-angle-black-gallery-1.png`,
 * 1200 x 1037). `button-N` follows the onboard table in Assignments.svelte:
 * 4 = G4 back, 5 = G6 DPI shift, 6 = G5 forward, 7/8 = wheel tilt,
 * 9 = G9, 10 = G8, 11 = G7.
 */
const G502X_PLUS_TOP: RenderLayout = {
  productIds: [0x4099, 0xc095],
  view: "front",
  aspect: 1200 / 1037,
  spots: {
    "button-1": { dot: { x: 0.435, y: 0.205 }, label: { x: L, y: 0.08 }, side: "left" },
    "button-10": { dot: { x: 0.376, y: 0.258 }, label: { x: L, y: 0.19 }, side: "left" },
    "button-7": { dot: { x: 0.474, y: 0.29 }, label: { x: L, y: 0.29 }, side: "left" },
    "button-11": { dot: { x: 0.367, y: 0.322 }, label: { x: L, y: 0.39 }, side: "left" },
    "button-6": { dot: { x: 0.342, y: 0.468 }, label: { x: L, y: 0.49 }, side: "left" },
    "button-5": { dot: { x: 0.312, y: 0.51 }, label: { x: L, y: 0.59 }, side: "left" },
    "button-4": { dot: { x: 0.354, y: 0.562 }, label: { x: L, y: 0.69 }, side: "left" },
    "button-3": { dot: { x: 0.525, y: 0.288 }, label: { x: 0.525, y: 0.02 }, side: "top" },
    "button-2": { dot: { x: 0.615, y: 0.215 }, label: { x: R, y: 0.16 }, side: "right" },
    "button-8": { dot: { x: 0.576, y: 0.288 }, label: { x: R, y: 0.3 }, side: "right" },
    "button-9": { dot: { x: 0.528, y: 0.472 }, label: { x: R, y: 0.47 }, side: "right" },
  },
};

/**
 * G502 X PLUS, left-side profile (`g502-x-plus-profile-angle-black-gallery-4.png`,
 * 1200 x 1037). Exposes G4, G5, G6 DPI Shift, G7, G8, G9, and the scroll wheel.
 */
const G502X_PLUS_SIDE: RenderLayout = {
  productIds: [0x4099, 0xc095],
  view: "side",
  aspect: 1200 / 1037,
  spots: {
    "button-3": { dot: { x: 0.285, y: 0.358 }, label: { x: 0.04, y: 0.22 }, side: "left" },
    "button-10": { dot: { x: 0.215, y: 0.465 }, label: { x: 0.04, y: 0.44 }, side: "left" },
    "button-5": { dot: { x: 0.395, y: 0.59 }, label: { x: 0.04, y: 0.64 }, side: "left" },
    "button-11": { dot: { x: 0.405, y: 0.415 }, label: { x: 0.405, y: 0.12 }, side: "top" },
    "button-9": { dot: { x: 0.465, y: 0.305 }, label: { x: 0.96, y: 0.24 }, side: "right" },
    "button-4": { dot: { x: 0.6, y: 0.456 }, label: { x: 0.96, y: 0.44 }, side: "right" },
    "button-6": { dot: { x: 0.495, y: 0.476 }, label: { x: 0.96, y: 0.62 }, side: "right" },
  },
};

/**
 * MX Master 4, top view (`mx-master-4-graphite-top-angle-gallery-1.png`,
 * 1200 x 1037). Uses HID++ 0x1B04 CIDs: 0052 Middle, 0053 Back, 0056 Forward,
 * 00c3 Gesture, 00c4 SmartShift/Mode-Shift, 01a0 Haptic/Actions Ring.
 */
const MX_MASTER_4_TOP: RenderLayout = {
  productIds: [0xb042],
  view: "front",
  aspect: 1200 / 1037,
  spots: {
    "cid-00c3": { dot: { x: 0.365, y: 0.415 }, label: { x: 0.2, y: 0.32 }, side: "left" },
    "cid-0056": { dot: { x: 0.368, y: 0.478 }, label: { x: 0.2, y: 0.44 }, side: "left" },
    "cid-0053": { dot: { x: 0.368, y: 0.54 }, label: { x: 0.2, y: 0.56 }, side: "left" },
    "cid-01a0": { dot: { x: 0.315, y: 0.625 }, label: { x: 0.2, y: 0.68 }, side: "left" },
    "cid-0052": { dot: { x: 0.525, y: 0.278 }, label: { x: 0.525, y: 0.02 }, side: "top" },
    "cid-00c4": { dot: { x: 0.524, y: 0.438 }, label: { x: 0.76, y: 0.44 }, side: "right" },
  },
};

/**
 * MX Master 4, left-side profile (`mx-master-4-graphite-profile-angle-gallery-11.png`,
 * 1200 x 1037). Highlights the three side pills (Gesture, Forward, Back), the
 * Haptic/Actions Ring sense panel, and the main scroll wheel.
 */
const MX_MASTER_4_SIDE: RenderLayout = {
  productIds: [0xb042],
  view: "side",
  aspect: 1200 / 1037,
  spots: {
    "cid-0052": { dot: { x: 0.288, y: 0.415 }, label: { x: 0.04, y: 0.26 }, side: "left" },
    "cid-00c3": { dot: { x: 0.415, y: 0.491 }, label: { x: 0.04, y: 0.49 }, side: "left" },
    "cid-01a0": { dot: { x: 0.495, y: 0.562 }, label: { x: 0.04, y: 0.7 }, side: "left" },
    "cid-0056": { dot: { x: 0.502, y: 0.455 }, label: { x: 0.502, y: 0.14 }, side: "top" },
    "cid-0053": { dot: { x: 0.578, y: 0.422 }, label: { x: 0.96, y: 0.36 }, side: "right" },
  },
};

/**
 * MX Keys S, top view (`mx-keys-s-keyboard-top-view-graphite-us.png`,
 * 1200 x 600). Maps the 17 customizable HID++ 0x1B04 top-row keys:
 * F1-F12 + Volume Up (00c7..00e9) and the 4 numpad-top keys (000a, 010a, 00ea, 006f).
 */
const MX_KEYS_S_TOP: RenderLayout = {
  productIds: [0xb378],
  view: "front",
  aspect: 1200 / 600,
  spots: {
    // Left fan (F1–F8): upper half ordered right-to-left, lower half left-to-right to avoid crossings.
    "cid-00e4": { dot: { x: 0.44, y: 0.342 }, label: { x: 0.06, y: -0.38 }, side: "left" },
    "cid-011c": { dot: { x: 0.406, y: 0.342 }, label: { x: 0.06, y: -0.21 }, side: "left" },
    "cid-0108": { dot: { x: 0.372, y: 0.342 }, label: { x: 0.06, y: -0.04 }, side: "left" },
    "cid-0103": { dot: { x: 0.338, y: 0.342 }, label: { x: 0.06, y: 0.13 }, side: "left" },
    "cid-00c7": { dot: { x: 0.201, y: 0.342 }, label: { x: 0.06, y: 0.46 }, side: "left" },
    "cid-00c8": { dot: { x: 0.235, y: 0.342 }, label: { x: 0.06, y: 0.63 }, side: "left" },
    "cid-00e2": { dot: { x: 0.269, y: 0.342 }, label: { x: 0.06, y: 0.8 }, side: "left" },
    "cid-00e3": { dot: { x: 0.303, y: 0.342 }, label: { x: 0.06, y: 0.97 }, side: "left" },
    // Right fan (F9–VolUp above, Calculator–Lock below).
    "cid-00e5": { dot: { x: 0.474, y: 0.342 }, label: { x: 0.94, y: -0.46 }, side: "right" },
    "cid-00e6": { dot: { x: 0.508, y: 0.342 }, label: { x: 0.94, y: -0.29 }, side: "right" },
    "cid-00e7": { dot: { x: 0.542, y: 0.342 }, label: { x: 0.94, y: -0.12 }, side: "right" },
    "cid-00e8": { dot: { x: 0.576, y: 0.342 }, label: { x: 0.94, y: 0.05 }, side: "right" },
    "cid-00e9": { dot: { x: 0.61, y: 0.342 }, label: { x: 0.94, y: 0.22 }, side: "right" },
    "cid-006f": { dot: { x: 0.86, y: 0.342 }, label: { x: 0.94, y: 0.48 }, side: "right" },
    "cid-00ea": { dot: { x: 0.826, y: 0.342 }, label: { x: 0.94, y: 0.65 }, side: "right" },
    "cid-010a": { dot: { x: 0.792, y: 0.342 }, label: { x: 0.94, y: 0.82 }, side: "right" },
    "cid-000a": { dot: { x: 0.758, y: 0.342 }, label: { x: 0.94, y: 0.99 }, side: "right" },
  },
};

const RENDER_LAYOUTS: RenderLayout[] = [
  G502X_PLUS_TOP,
  G502X_PLUS_SIDE,
  MX_MASTER_4_TOP,
  MX_MASTER_4_SIDE,
  MX_KEYS_S_TOP,
];

/** The measured layout for the first of `productIds` matching `view` (default `"front"`). */
export function renderLayoutFor(productIds: number[], view = "front"): RenderLayout | null {
  return (
    RENDER_LAYOUTS.find(
      (l) => (l.view ?? "front") === view && l.productIds.some((id) => productIds.includes(id)),
    ) ?? null
  );
}

export const KEYBOARD_CONTROLS: Record<string, ControlSpot> = Object.fromEntries(
  Array.from({ length: 12 }, (_, i) => [
    `g-${i + 1}`,
    {
      dot: { x: 0.1 + (i % 6) * 0.14, y: i < 6 ? 0.36 : 0.52 },
      label: { x: i < 6 ? 0.04 : 0.96, y: 0.08 + (i % 6) * 0.13 },
      side: i < 6 ? ("left" as const) : ("right" as const),
    },
  ]),
);

/**
 * A keyboard's G-keys as `button-N` (what the G-key handler acts on), down
 * the left edge where Logitech puts them. Used when no G HUB layout is
 * imported for the model.
 */
function gKeySpots(count: number): Record<string, ControlSpot> {
  const step = count > 1 ? Math.min(0.13, 0.8 / (count - 1)) : 0;
  return Object.fromEntries(
    Array.from({ length: count }, (_, i) => [
      `button-${i + 1}`,
      {
        dot: { x: 0.05, y: 0.3 + i * step * 0.5 },
        label: { x: 0.04, y: 0.08 + i * step },
        side: "left" as const,
      },
    ]),
  );
}

export function controlSpots(kind: DeviceKind, gKeys = 0): Record<string, ControlSpot> {
  // Wheels have no generic geometry: their controls come from the depot
  // layout only, so without one nothing is drawn rather than a mouse's dots.
  if (kind === "wheel") return {};
  if (kind === "keyboard") return gKeys > 0 ? gKeySpots(gKeys) : KEYBOARD_CONTROLS;
  return MOUSE_CONTROLS;
}
