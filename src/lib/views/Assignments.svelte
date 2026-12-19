<script lang="ts">
  /**
   * Assignments — drag a command onto a control, exactly like G HUB.
   *
   * Bindings are stored in the active profile and pushed to the device right
   * away: in software mode the mouse reports raw presses (0x8110) and OpenGHub
   * performs the action; devices with onboard profiles get their button table
   * written too, so they keep working when the app is closed.
   */
  import ProfileLock from "$lib/components/ProfileLock.svelte";
  import { untrack } from "svelte";
  import { page } from "$app/state";
  import * as api from "$lib/api";
  import MacroEditor from "$lib/components/MacroEditor.svelte";
  import { encodedSize, type MacroDef } from "$lib/macros";
  import DeviceArt from "$lib/components/DeviceArt.svelte";
  import DeviceWorkspace from "$lib/components/DeviceWorkspace.svelte";
  import Icon, { type IconName } from "$lib/components/Icon.svelte";
  import { artworkIds } from "$lib/device-ui";
  import { artwork } from "$lib/stores/artwork.svelte";
  import { controlSpots, renderLayoutFor, type ControlSpot, type RenderLayout } from "$lib/zones";
  import { configStore } from "$lib/stores/config.svelte";
  import { ui } from "$lib/stores/ui.svelte";
  import { deviceStore } from "$lib/stores/devices.svelte";
  import type { ApplicationCommands, Assignment, Device, ReprogControl } from "$lib/types";

  interface Props {
    device: Device;
  }
  let { device }: Props = $props();

  interface Control {
    id: string;
    label: string;
    /** Default command shown when nothing is bound. */
    fallback: string;
  }

  const mouseControls: Control[] = [
    { id: "button-1", label: "Left click", fallback: "Primary Click" },
    { id: "button-2", label: "Right click", fallback: "Secondary Click" },
    { id: "button-3", label: "Middle click", fallback: "Middle Click" },
    { id: "button-4", label: "Thumb back", fallback: "Back" },
    { id: "button-5", label: "Thumb forward", fallback: "Forward" },
    { id: "button-6", label: "DPI cycle", fallback: "DPI Cycle" },
    { id: "wheel-left", label: "Wheel left", fallback: "Scroll Left" },
    { id: "wheel-right", label: "Wheel right", fallback: "Scroll Right" },
  ];

  const keyboardControls: Control[] = Array.from({ length: 12 }, (_, i) => ({
    id: `g-${i + 1}`,
    label: `G${i + 1} (Fn+F${i + 1})`,
    fallback: `F${i + 1}`,
  }));

  /**
   * G HUB's numbering for the G923 (from its depot layout): the wheel face,
   * then the Driving Force Shifter (13-19), the extras and the D-pad. The
   * driver re-numbers the wheel's report to match, so `button-N` here is the
   * same N the button pump sees.
   */
  const wheelControls: Control[] = [
    { id: "button-1", label: "Cross", fallback: "Cross" },
    { id: "button-2", label: "Square", fallback: "Square" },
    { id: "button-3", label: "Circle", fallback: "Circle" },
    { id: "button-4", label: "Triangle", fallback: "Triangle" },
    { id: "button-5", label: "Right paddle", fallback: "Gear up" },
    { id: "button-6", label: "Left paddle", fallback: "Gear down" },
    { id: "button-7", label: "R2", fallback: "R2" },
    { id: "button-8", label: "L2", fallback: "L2" },
    { id: "button-9", label: "Share", fallback: "Share" },
    { id: "button-10", label: "Options", fallback: "Options" },
    { id: "button-11", label: "R3", fallback: "R3" },
    { id: "button-12", label: "L3", fallback: "L3" },
    { id: "button-13", label: "1st gear", fallback: "1st" },
    { id: "button-14", label: "2nd gear", fallback: "2nd" },
    { id: "button-15", label: "3rd gear", fallback: "3rd" },
    { id: "button-16", label: "4th gear", fallback: "4th" },
    { id: "button-17", label: "5th gear", fallback: "5th" },
    { id: "button-18", label: "6th gear", fallback: "6th" },
    { id: "button-19", label: "Reverse", fallback: "Reverse" },
    { id: "button-20", label: "+", fallback: "+" },
    { id: "button-21", label: "−", fallback: "−" },
    { id: "button-22", label: "Dial right", fallback: "Clockwise" },
    { id: "button-23", label: "Dial left", fallback: "Counterclockwise" },
    { id: "button-24", label: "Enter", fallback: "Select" },
    { id: "button-25", label: "PS", fallback: "PS" },
    { id: "button-26", label: "D-pad up", fallback: "DPad Up" },
    { id: "button-27", label: "D-pad up/right", fallback: "DPad Up/Right" },
    { id: "button-28", label: "D-pad right", fallback: "DPad Right" },
    { id: "button-29", label: "D-pad down/right", fallback: "DPad Down/Right" },
    { id: "button-30", label: "D-pad down", fallback: "DPad Down" },
    { id: "button-31", label: "D-pad down/left", fallback: "DPad Down/Left" },
    { id: "button-32", label: "D-pad left", fallback: "DPad Left" },
    { id: "button-33", label: "D-pad up/left", fallback: "DPad Up/Left" },
    // The pedals are axes: shown so the set is complete, shaped on the Pedals tab.
    { id: "pedal-clutch", label: "Clutch", fallback: "Clutch axis" },
    { id: "pedal-brake", label: "Brake", fallback: "Brake axis" },
    { id: "pedal-accelerator", label: "Accelerator", fallback: "Accelerator axis" },
  ];

  const PEDAL_SPOTS: Record<string, ControlSpot> = {
    "pedal-clutch": { dot: { x: 0.2, y: 0.4 }, label: { x: -0.06, y: 0.3 }, side: "left" },
    "pedal-brake": { dot: { x: 0.5, y: 0.38 }, label: { x: -0.06, y: 0.55 }, side: "left" },
    "pedal-accelerator": { dot: { x: 0.8, y: 0.4 }, label: { x: 1.06, y: 0.3 }, side: "right" },
  };

  /**
   * Models whose controls differ from the category default. `button-N` is
   * index N-1 of the device's onboard button table, read off the real
   * devices: a G502 X has its tilts at 7-8 and DPI up/down behind them, and a
   * G915's table is G1-G5 followed by M1-M3 (which are not assignable).
   */
  const G502X: Control[] = [
    { id: "button-1", label: "Left click", fallback: "Primary Click" },
    { id: "button-2", label: "Right click", fallback: "Secondary Click" },
    { id: "button-3", label: "Middle click", fallback: "Middle Click" },
    { id: "button-4", label: "G4", fallback: "Back" },
    { id: "button-5", label: "G6", fallback: "DPI Shift" },
    { id: "button-6", label: "G5", fallback: "Forward" },
    { id: "button-7", label: "Scroll left", fallback: "Scroll Left" },
    { id: "button-8", label: "Scroll right", fallback: "Scroll Right" },
    { id: "button-9", label: "G9", fallback: "Profile Cycle" },
    { id: "button-10", label: "G8", fallback: "DPI Up" },
    { id: "button-11", label: "G7", fallback: "DPI Down" },
  ];
  const G915: Control[] = Array.from({ length: 5 }, (_, i) => ({
    id: `button-${i + 1}`,
    label: `G${i + 1}`,
    fallback: `F${i + 1}`,
  }));
  const MODEL_CONTROLS: Record<number, Control[]> = {
    0xc095: G502X, 0x4099: G502X, 0xc098: G502X, 0xc097: G502X,
    0xc33e: G915, 0x407c: G915, 0xc33f: G915,
  };

  /** G1..Gn for a keyboard no model table knows, from the count it reports (0x8010). */
  function gKeyControls(count: number): Control[] {
    return Array.from({ length: count }, (_, i) => ({
      id: `button-${i + 1}`,
      label: `G${i + 1}`,
      fallback: i < 12 ? `F${i + 1}` : "Unassigned",
    }));
  }

  // The device's own 0x1B04 control list; empty means use the tables above.
  let reprog = $state.raw<{ id: string; list: ReprogControl[] }>({ id: "", list: [] });
  const deviceId = $derived(device.id);
  const hasReprog = $derived(!!device.capabilities.reprogControls);
  $effect(() => {
    const id = deviceId;
    // Ask again once the live scan ends: a cached device may not answer yet.
    if (!hasReprog || deviceStore.syncing) return;
    api.getReprogControls(id).then((list) => (reprog = { id, list })).catch(() => {});
  });
  const reprogControls = $derived<Control[]>(
    reprog.id === device.id
      ? reprog.list
          .filter((c) => c.remappable || c.divertable)
          .map((c) => ({ id: c.controlId, label: c.label, fallback: c.label }))
      : [],
  );

  /** Where a well-known CID sits when the layout is keyed by button number. */
  const CID_SLOT: Record<string, string> = {
    "cid-0050": "button-1",
    "cid-0051": "button-2",
    "cid-0052": "button-3",
    "cid-0053": "button-4",
    "cid-0056": "button-5",
    "cid-00c4": "button-6",
  };

  const tableControls = $derived(
    artworkIds(device).map((id) => MODEL_CONTROLS[id]).find(Boolean) ??
      (device.kind === "keyboard"
        ? device.capabilities.gKeys
          ? gKeyControls(device.capabilities.gKeys)
          : keyboardControls
        : device.kind === "wheel"
          ? wheelControls
          : mouseControls),
  );
  const controls = $derived(reprogControls.length ? reprogControls : tableControls);

  interface Command {
    category: Assignment["category"];
    label: string;
    value: string;
    /** G HUB groups the COMMANDS list under collapsible headers. */
    group?: string;
  }

  const library: { name: string; icon: IconName; items: Command[] }[] = [
    {
      name: "Commands",
      icon: "assignments",
      items: [
        { category: "command", label: "Go Back", value: "alt+Left", group: "Navigation" },
        { category: "command", label: "Go Forward", value: "alt+Right", group: "Navigation" },
        { category: "command", label: "Switch Window", value: "alt+Tab", group: "Navigation" },
        { category: "command", label: "Activities / Launcher", value: "super", group: "Navigation" },
        { category: "command", label: "Next Workspace", value: "ctrl+alt+Right", group: "Navigation" },
        { category: "command", label: "Previous Workspace", value: "ctrl+alt+Left", group: "Navigation" },
        { category: "command", label: "Copy", value: "ctrl+c", group: "Editing" },
        { category: "command", label: "Paste", value: "ctrl+v", group: "Editing" },
        { category: "command", label: "Cut", value: "ctrl+x", group: "Editing" },
        { category: "command", label: "Undo", value: "ctrl+z", group: "Editing" },
        { category: "command", label: "Redo", value: "ctrl+shift+z", group: "Editing" },
        { category: "command", label: "Select All", value: "ctrl+a", group: "Editing" },
        { category: "command", label: "Save", value: "ctrl+s", group: "Editing" },
        { category: "command", label: "Find", value: "ctrl+f", group: "Editing" },
        { category: "command", label: "Close Window", value: "alt+F4", group: "Desktop" },
        { category: "command", label: "Maximise Window", value: "super+Up", group: "Desktop" },
        { category: "command", label: "Show Desktop", value: "super+d", group: "Desktop" },
        { category: "command", label: "Open Terminal", value: "ctrl+alt+t", group: "Desktop" },
        { category: "command", label: "Lock Screen", value: "super+l", group: "Desktop" },
        { category: "command", label: "New Tab", value: "ctrl+t", group: "Browser" },
        { category: "command", label: "Close Tab", value: "ctrl+w", group: "Browser" },
        { category: "command", label: "Reopen Closed Tab", value: "ctrl+shift+t", group: "Browser" },
        { category: "command", label: "Next Tab", value: "ctrl+Tab", group: "Browser" },
        { category: "command", label: "Previous Tab", value: "ctrl+shift+Tab", group: "Browser" },
        { category: "command", label: "Reload", value: "F5", group: "Browser" },
        { category: "command", label: "Address Bar", value: "ctrl+l", group: "Browser" },
        { category: "command", label: "Browser Back", value: "XF86Back", group: "Browser" },
        { category: "command", label: "Browser Forward", value: "XF86Forward", group: "Browser" },
      ],
    },
    {
      name: "Keys",
      icon: "keycap",
      items: [
        { category: "key", label: "Escape", value: "Escape" },
        { category: "key", label: "Tab", value: "Tab" },
        { category: "key", label: "Enter", value: "Return" },
        { category: "key", label: "Space", value: "space" },
        { category: "key", label: "Shift", value: "Shift_L" },
        { category: "key", label: "Ctrl", value: "Control_L" },
        { category: "key", label: "Alt", value: "Alt_L" },
        { category: "key", label: "Super", value: "Super_L" },
      ],
    },
    {
      name: "Actions",
      icon: "sliders",
      items: [
        { category: "action", label: "Primary Click", value: "mouse-left" },
        { category: "action", label: "Secondary Click", value: "mouse-right" },
        { category: "action", label: "Middle Click", value: "mouse-middle" },
        { category: "action", label: "DPI up", value: "dpi-up" },
        { category: "action", label: "DPI down", value: "dpi-down" },
        { category: "action", label: "DPI cycle", value: "dpi-cycle" },
        { category: "action", label: "DPI shift", value: "dpi-shift" },
        { category: "action", label: "G-Shift", value: "gshift" },
        { category: "action", label: "Next profile", value: "profile-next" },
        { category: "action", label: "Scroll Left", value: "mouse-scroll-left" },
        { category: "action", label: "Scroll Right", value: "mouse-scroll-right" },
        { category: "action", label: "Scroll Up", value: "mouse-scroll-up" },
        { category: "action", label: "Scroll Down", value: "mouse-scroll-down" },
        { category: "action", label: "Back", value: "mouse-back" },
        { category: "action", label: "Forward", value: "mouse-forward" },
        // Removes the binding, so the control does what it does on its own.
        { category: "action", label: "Use default", value: "" },
        // Outputs nothing at all, even on the five standard mouse buttons.
        { category: "action", label: "Disable", value: "disabled" },
      ],
    },
    {
      name: "System",
      icon: "gear",
      items: [
        { category: "system", label: "Volume up", value: "XF86AudioRaiseVolume" },
        { category: "system", label: "Volume down", value: "XF86AudioLowerVolume" },
        { category: "system", label: "Mute", value: "XF86AudioMute" },
        { category: "system", label: "Play / pause", value: "XF86AudioPlay" },
        { category: "system", label: "Next track", value: "XF86AudioNext" },
        { category: "system", label: "Previous track", value: "XF86AudioPrev" },
        { category: "system", label: "Screenshot", value: "Print" },
        { category: "system", label: "Lock screen", value: "lock-screen" },
      ],
    },
  ];

  let assignments = $state<Assignment[]>([]);
  let selected = $state<string>("");
  /** G HUB's DEFAULT / G-SHIFT layers: shifted bindings use a suffixed control id. */
  let layer = $state<"default" | "gshift">("default");
  let collapsed = $state<Record<string, boolean>>({});
  /** Macro open in the full-screen editor, and whether it was just created. */
  let editingMacro = $state<MacroDef | null>(null);
  let editingFresh = $state(false);
  let dragOver = $state<string | null>(null);
  let search = $state("");

  let seededFor = $state<string | null>(null);

  // Once per device: assigning writes the profile back, so tracking the config
  // store here would re-enter this effect on every binding change.
  $effect(() => {
    const ids = [...placed, ...unplaced].map((c) => c.id);
    if (!ids.includes(selected)) {
      const first = ids[0];
      if (first) selected = first;
    }
  });

  $effect(() => {
    const id = device.id;
    // Per profile too: switching profiles with this page open must show the
    // new profile's settings, or the next edit saves the old ones into it.
    const key = `${configStore.activeProfileId}:${id}`;
    if (seededFor === key) return;
    seededFor = key;

    untrack(() => {
      const profile = configStore.deviceProfile(id);
      assignments = [...profile.assignments];
      macros = [...(profile.macros ?? [])];
      // The control set depends on the device kind, so pick a valid default.
      if (!controls.some((c) => c.id === selected)) selected = controls[0]?.id ?? "";

      // `?macro=new` / `?macro=<id>` deep-links straight into the editor.
      const want = page.url.searchParams.get("macro");
      if (want === "new") {
        group = "Macros";
        createMacro();
      } else if (want) {
        const def = macros.find((m) => m.id === want);
        if (def) {
          group = "Macros";
          openMacro(def);
        }
      }
    });
  });

  const filtered = $derived(
    library
      .map((group) => ({
        ...group,
        items: group.items.filter((item) =>
          item.label.toLowerCase().includes(search.trim().toLowerCase()),
        ),
      }))
      .filter((group) => group.items.length > 0),
  );

  /**
   * G HUB's M1/M2/M3 on keyboards with M-keys: each keeps its own G-key
   * bindings, stored as `button-1:m2` / `button-1:m3` (M1 has no suffix).
   */
  const hasMKeys = $derived(device.capabilities.mKeys ?? controls === G915);
  let mstate = $state<1 | 2 | 3>(1);

  /** Control id as stored for the current layer. */
  function keyFor(controlId: string): string {
    const m = hasMKeys && mstate > 1 ? `:m${mstate}` : "";
    return layer === "gshift" ? `${controlId}${m}:gshift` : `${controlId}${m}`;
  }

  function assignmentFor(controlId: string): Assignment | undefined {
    const key = keyFor(controlId);
    return assignments.find((a) => a.control === key);
  }

  /** G HUB refuses to leave a mouse without a primary click. */
  let primaryDialog = $state<{ control: string } | null>(null);

  function isPrimaryClick(a: Pick<Assignment, "category" | "value">): boolean {
    return a.category === "action" && a.value === "mouse-left";
  }

  /** True when, after `next` is applied, some button still fires the primary click. */
  function keepsPrimary(next: Assignment[]): boolean {
    if (device.kind !== "mouse") return true;
    const base = (c: string) => c.split(":")[0];
    const layer = next.filter((a) => !a.control.includes(":"));
    const button1 = layer.find((a) => base(a.control) === "button-1");
    if (!button1 || isPrimaryClick(button1)) return true;
    return layer.some((a) => base(a.control) !== "button-1" && isPrimaryClick(a));
  }

  /** G HUB: select a control and press Delete to remove its binding. */
  function onKeydown(event: KeyboardEvent) {
    if (event.key !== "Delete" && event.key !== "Backspace") return;
    const target = event.target as HTMLElement | null;
    if (target?.closest("input, textarea, select, [contenteditable]")) return;
    // The macro editor records keys, Backspace included.
    if (editingMacro || primaryDialog) return;
    if (!selected || !assignmentFor(selected)) return;
    void assign(selected, { category: "action", label: "Use default", value: "" });
  }

  /** G HUB's right-click "Use default": drop the binding on this layer. */
  function resetControl(event: MouseEvent, controlId: string) {
    event.preventDefault();
    selected = controlId;
    if (!assignmentFor(controlId)) return;
    void assign(controlId, { category: "action", label: "Use default", value: "" });
  }

  async function assign(controlId: string, command: Command) {
    if (controlId.startsWith("pedal-")) {
      ui.toast(`${controlLabel(controlId)} is an axis — set its curve and dead zones on the Pedals tab.`, "info", 4000);
      return;
    }
    const key = keyFor(controlId);
    const next = assignments.filter((a) => a.control !== key);
    if (command.value !== "") {
      next.push({ control: key, category: command.category, label: command.label, value: command.value });
    }
    if (!keepsPrimary(next)) {
      primaryDialog = { control: controlId };
      return;
    }
    await commitAssignments(next, controlId, command);
  }

  async function commitAssignments(next: Assignment[], controlId: string, command: Command) {
    assignments = next;
    const profile = configStore.deviceProfile(device.id);
    await configStore.saveDeviceProfile(device.id, { ...profile, assignments: next });
    await pushToDevice(
      command.value === "" ? `Cleared ${controlLabel(controlId)}.` : `${controlLabel(controlId)} → ${command.label}`,
    );
  }

  /** Applies the saved assignments to the hardware and reports how. */
  async function pushToDevice(what: string) {
    try {
      const r = await api.applyAssignments(device.id);
      let how = r.software && r.onboard ? "live + onboard" : r.software ? "live" : r.onboard ? "onboard" : "saved";
      if (how === "live" && !device.capabilities.onboardMemory) {
        const daemon = await api.getDaemonStatus().catch(() => null);
        if (daemon?.serviceEnabled) how = "live + daemon";
      }
      ui.toast(`${what} (${how})`, "success", 2200);
    } catch (e) {
      ui.toast(`${what} — not applied: ${api.errorMessage(e)}`, "error", 6000);
    }
  }

  /** "ctrl+shift+z" → "CTRL + SHIFT + Z", as G HUB prints keystrokes. */
  function prettyKeys(value: string): string {
    if (!value) return "—";
    if (!value.includes("+") && value.length > 1 && !/^[a-z]/.test(value)) return value;
    return value
      .split("+")
      .map((k) => k.trim())
      .map((k) =>
        k.length === 1
          ? k.toUpperCase()
          : k
              .replace(/^(left |right )?windows$/i, "Super")
              .replace(/^super$/i, "Super")
              .replace(/^XF86/, "")
              .replace(/^\w/, (c) => c.toUpperCase()),
      )
      .join(" + ")
      .replace(/\b(Ctrl|Alt|Shift)\b/g, (m) => m.toUpperCase());
  }

  function controlLabel(id: string): string {
    return controls.find((c) => c.id === id)?.label ?? id;
  }

  // -- drag a command or macro onto a button (G HUB's drag and drop) -------------------
  //
  // Pointer-driven rather than HTML5 drag and drop, which WebKitGTK handles
  // unreliably: press on a list item, move past a few pixels, drop on a key.

  type Payload = { command: Command } | { macro: MacroDef };
  let drag = $state<{ payload: Payload; label: string; x: number; y: number; started: boolean; x0: number; y0: number } | null>(null);

  function beginDrag(event: PointerEvent, payload: Payload, label: string) {
    if (event.button !== 0) return;
    drag = { payload, label, x: event.clientX, y: event.clientY, x0: event.clientX, y0: event.clientY, started: false };
  }

  /** The control under the pointer: dots and callouts carry `data-control`. */
  function controlAt(x: number, y: number): string | null {
    const el = document.elementFromPoint(x, y)?.closest("[data-control]");
    return el?.getAttribute("data-control") ?? null;
  }

  function onPointerMove(event: PointerEvent) {
    if (!drag) return;
    const moved = Math.hypot(event.clientX - drag.x0, event.clientY - drag.y0) > 6;
    drag = { ...drag, x: event.clientX, y: event.clientY, started: drag.started || moved };
    if (drag.started) dragOver = controlAt(event.clientX, event.clientY);
  }

  function onPointerUp(event: PointerEvent) {
    if (!drag) return;
    const { payload, started } = drag;
    drag = null;
    dragOver = null;
    if (!started) return; // a plain click: the item's own onclick handles it
    const target = controlAt(event.clientX, event.clientY);
    if (!target) return;
    // A click follows the pointerup on the item; swallow it so the drop is all that happens.
    suppressClick = true;
    setTimeout(() => (suppressClick = false), 0);
    selected = target;
    if ("macro" in payload) void assignMacro(payload.macro);
    else void assign(target, payload.command);
  }

  let suppressClick = false;

  /** Which library group the panel is showing, like G HUB's sub-tabs. */
  let group = $state("Commands");

  // -- game commands ----------------------------------------------------------
  //
  // When the active profile is bound to a game, G HUB's COMMANDS tab shows that
  // game's own keybinds from Logitech's database, grouped by category with the
  // category colours. Otherwise the generic editing commands are shown.

  let gameCommands = $state<ApplicationCommands | null>(null);
  let gameFor = $state<string | null>(null);

  $effect(() => {
    const appId = configStore.active?.applicationId ?? null;
    if (appId === gameFor) return;
    gameFor = appId;
    if (!appId) {
      gameCommands = null;
      return;
    }
    untrack(() =>
      api
        .getApplicationCommands(appId)
        .then((c) => (gameCommands = c))
        .catch(() => (gameCommands = null)),
    );
  });

  /** Game commands as library groups, one per category, coloured. */
  const gameGroups = $derived.by(() => {
    if (!gameCommands) return [];
    const q = search.trim().toLowerCase();
    const colour = new Map(gameCommands.categoryColors.map((c) => [c.tag, c.hex]));
    const byCategory = new Map<string, Command[]>();
    for (const c of gameCommands.commands) {
      if (q && !c.name.toLowerCase().includes(q)) continue;
      const list = byCategory.get(c.category) ?? [];
      list.push({ category: "key", label: c.name, value: c.keystroke.join("+") });
      byCategory.set(c.category, list);
    }
    return [...byCategory].map(([name, items]) => ({
      name,
      colour: colour.get(name) ?? null,
      items,
    }));
  });

  // -- macros ---------------------------------------------------------------

  let macros = $state<MacroDef[]>([]);
  let writing = $state(false);

  const macroBudget = 253;
  const macroBytes = $derived(
    assignments
      .filter((a) => a.category === "macro")
      .reduce((total, a) => {
        const def = macros.find((m) => m.id === a.value);
        return total + (def ? encodedSize(def.steps) : 0);
      }, 0),
  );

  function deleteMacro(id: string) {
    macros = macros.filter((m) => m.id !== id);
    assignments = assignments.filter((a) => !(a.category === "macro" && a.value === id));
    if (editingMacro?.id === id) editingMacro = null;
    persistMacros().then(() => pushToDevice("Macro removed"));
  }

  async function persistMacros() {
    const profile = configStore.deviceProfile(device.id);
    await configStore.saveDeviceProfile(device.id, { ...profile, macros, assignments });
  }

  /** Binds a macro to the selected control and writes it to the device. */
  async function assignMacro(def: MacroDef) {
    if (!/^(button-\d+|cid-[0-9a-f]{4})$/.test(selected)) {
      ui.toast("That control cannot hold a macro — pick a numbered button.", "error");
      return;
    }
    if (def.steps.length === 0) {
      ui.toast("Record some keys first.", "error");
      return;
    }

    const key = keyFor(selected);
    const next = assignments.filter((a) => a.control !== key);
    next.push({ control: key, category: "macro", label: def.name, value: def.id });
    if (!keepsPrimary(next)) {
      primaryDialog = { control: selected };
      return;
    }
    assignments = next;
    await persistMacros();
    await pushToDevice(`${controlLabel(selected)} → ${def.name}`);
  }

  /** Re-pushes every assignment (macros included) to the device. */
  async function writeToDevice() {
    writing = true;
    try {
      await pushToDevice("Assignments written");
    } finally {
      writing = false;
    }
  }
  /**
   * Button positions. An imported G HUB layout is authoritative — it is the
   * exact marker/label geometry G HUB draws — and adds any buttons the generic
   * table does not know. Otherwise the per-category guesses apply.
   */
  const layout = $derived(artwork.layoutFor(artworkIds(device)));
  type View = "front" | "side" | "shifter" | "pedals";
  // The optional `view` argument lands with the artwork branch; until then it
  // is ignored and the side view resolves to the front layout (filtered below).
  const measuredFor = renderLayoutFor as (ids: number[], view?: string) => RenderLayout | null;
  /** The measured side layout, only if it really differs from the front one. */
  const sideLayout = $derived.by(() => {
    const ids = artworkIds(device);
    const side = measuredFor(ids, "side");
    return side && side !== measuredFor(ids) ? side : null;
  });
  /** `front` / `side` for mice, plus a wheel's `shifter` and `pedals`. */
  let view = $state<View>("front");
  const views = $derived<View[]>(
    (layout?.views.map((v) => v.view) as View[] | undefined) ??
      (device.kind !== "wheel" && (sideLayout || artwork.sideFor(artworkIds(device))) ? ["front", "side"] : ["front"]),
  );
  const layoutView = $derived(layout?.views.find((v) => v.view === view) ?? null);
  const viewLabels: Record<View, string> = { front: "Wheel", side: "Side", shifter: "Shifter", pedals: "Pedals" };

  // Another device may not have the view that was open — a mouse's side view
  // on a wheel — and drawing a stale one put the wrong callouts on the render.
  $effect(() => {
    if (!views.includes(view)) view = views[0] ?? "front";
  });

  /**
   * Button positions. An imported G HUB layout is authoritative and replaces
   * the generic table entirely — it is the exact marker/label geometry G HUB
   * draws, and it knows which buttons are visible in which view. Without one,
   * the per-category guesses apply.
   */
  /**
   * No imported layout, but the downloaded product render is showing and we
   * measured its buttons: use those, with the render's real proportions.
   */
  const renderLayout = $derived.by(() => {
    if (layoutView) return null;
    const ids = artworkIds(device);
    if (view === "side") return sideLayout && artwork.sideFor(sideLayout.productIds) ? sideLayout : null;
    const measured = measuredFor(ids);
    return measured && artwork.forProductIds(measured.productIds) ? measured : null;
  });

  const baseSpots = $derived.by<Record<string, ControlSpot>>(() => {
    if (renderLayout) return renderLayout.spots;
    // Generic guesses are for the front; on a side photo they would be wrong.
    if (!layoutView) return view === "side" ? {} : controlSpots(device.kind, device.capabilities.gKeys ?? 0);
    const exact: Record<string, ControlSpot> = {};
    if (device.kind === "wheel") {
      if (view === "pedals") return PEDAL_SPOTS;
      // G HUB zooms into a wheel's clusters (the D-pad, the face buttons) and
      // labels them in place; without those insets the labels overlap, so
      // stack them in the margins instead — left column for the left half,
      // right for the right, top to bottom in marker order (the H-pattern
      // reads gate by gate, so the shifter sorts by column first).
      for (const side of ["left", "right"] as const) {
        const column = layoutView.controls
          .filter((c) => (side === "left" ? c.markerX < 0.5 : c.markerX >= 0.5))
          .sort((a, b) =>
            view === "shifter" ? a.markerX - b.markerX || a.markerY - b.markerY : a.markerY - b.markerY || a.markerX - b.markerX,
          );
        const step = column.length > 1 ? 0.9 / (column.length - 1) : 0;
        column.forEach((c, i) => {
          exact[c.control] = {
            dot: { x: c.markerX, y: c.markerY },
            label: { x: side === "left" ? -0.06 : 1.06, y: 0.05 + i * step },
            side,
          };
        });
      }
      return exact;
    }
    for (const c of layoutView.controls) {
      exact[c.control] = {
        dot: { x: c.markerX, y: c.markerY },
        // Labels sit in the margins beside the image; the side decides which.
        label: { x: c.side === "left" ? -0.06 : c.side === "right" ? 1.06 : c.labelX, y: c.side === "top" ? -0.05 : c.labelY },
        side: c.side,
      };
    }
    return exact;
  });

  /** With a device-reported control list, only its controls are drawn. */
  const spots = $derived.by<Record<string, ControlSpot>>(() => {
    if (!reprogControls.length) return baseSpots;
    const out: Record<string, ControlSpot> = {};
    for (const c of reprogControls) {
      const spot = baseSpots[c.id] ?? (device.kind === "mouse" ? baseSpots[CID_SLOT[c.id]] : undefined);
      if (spot) out[c.id] = spot;
    }
    return out;
  });
  /** Reported controls with no known position: listed under the render. */
  const unplaced = $derived(reprogControls.filter((c) => !spots[c.id]));

  /** Hovering a dot or callout lights its line, label and bound command. */
  let hovered = $state<string | null>(null);
  const linked = $derived(assignmentFor(hovered ?? selected));

  /** Controls to draw: only those with a position in the current view. */
  const placed = $derived.by(() =>
    Object.keys(spots).map((id) => {
      const known = controls.find((c) => c.id === id);
      return known ?? { id, label: id.replace("button-", "G"), fallback: "Unassigned" };
    }),
  );

  const keycapMode = $derived(renderLayout?.mode === "keycaps");
  const activeKeyControl = $derived(
    placed.find((c) => c.id === (hovered ?? selected)) ?? placed[0] ?? null,
  );
  const keycapChipControls = $derived.by(() => {
    const boundOnes = placed.filter((c) => !!assignmentFor(c.id));
    return boundOnes.length ? boundOnes : placed;
  });

  function elbowPoints(spot: ControlSpot): string {
    const lx = spot.label.x * 100;
    const ly = spot.label.y * 100;
    const dx = spot.dot.x * 100;
    const dy = spot.dot.y * 100;
    if (spot.side === "top" || spot.side === "bottom") {
      const elbowY = ly + (dy - ly) * 0.38;
      return `${lx},${ly} ${lx},${elbowY} ${dx},${dy}`;
    }
    const elbowX = lx + (dx - lx) * 0.35;
    return `${lx},${ly} ${elbowX},${ly} ${dx},${dy}`;
  }

  // The render is `object-fit: contain`; markers are fractions of the image,
  // so the overlay is sized to the image's letterboxed rectangle, not the box.
  let boxW = $state(1);
  let boxH = $state(1);
  const imgAspect = $derived(
    layoutView ? layoutView.width / layoutView.height : renderLayout ? renderLayout.aspect : 0.6,
  );
  const imgRect = $derived.by(() => {
    const availW = boxW * (keycapMode ? 0.96 : 0.52);
    const availH = boxH * (keycapMode ? 0.88 : 0.76);
    let w: number, h: number;
    if (imgAspect > availW / Math.max(1, availH)) {
      w = availW;
      h = w / imgAspect;
    } else {
      h = availH;
      w = h * imgAspect;
    }
    return { w, h, left: (boxW - w) / 2, top: (boxH - h) / 2 };
  });
  const activeGroup = $derived(filtered.find((g) => g.name === group) ?? filtered[0]);

  /** The active tab's items under their headers, in first-seen order. */
  const grouped = $derived.by(() => {
    if (!activeGroup) return [];
    const map = new Map<string, Command[]>();
    for (const item of activeGroup.items) {
      const g = item.group ?? activeGroup.name;
      map.set(g, [...(map.get(g) ?? []), item]);
    }
    return [...map].map(([name, items]) => ({ name, items, colour: null as string | null }));
  });

  function openMacro(def: MacroDef, isNew = false) {
    editingMacro = def;
    editingFresh = isNew;
  }

  function createMacro() {
    const def: MacroDef = { id: `m${Date.now()}`, name: "", steps: [], kind: "noRepeat" };
    openMacro(def, true);
  }

  async function saveMacro(next: MacroDef) {
    const exists = macros.some((m) => m.id === next.id);
    macros = exists ? macros.map((m) => (m.id === next.id ? next : m)) : [...macros, next];
    editingMacro = next;
    editingFresh = false;
    await persistMacros();
    if (assignments.some((a) => a.category === "macro" && a.value === next.id)) {
      await pushToDevice(`Saved ${next.name}`);
    } else {
      ui.toast(`Saved ${next.name}.`, "success", 2200);
    }
  }
</script>

<svelte:window onkeydown={onKeydown} onpointermove={onPointerMove} onpointerup={onPointerUp} />

{#if drag?.started}
  <div class="drag-ghost" style="left: {drag.x + 12}px; top: {drag.y + 8}px">{drag.label}</div>
{/if}

<DeviceWorkspace title="Assignments">
  {#snippet panel()}
    <ProfileLock deviceId={device.id} feature="assignments" />
    <div class="group-tabs" role="tablist">
      {#each [...library.slice(0, 3), { name: "Macros" }, ...library.slice(3)] as g (g.name)}
        <button
          class="group-tab"
          class:active={g.name === group}
          role="tab"
          aria-selected={g.name === group}
          onclick={() => (group = g.name)}
        >
          {g.name}
        </button>
      {/each}
    </div>

    <p class="hint">Drag a command onto a target to assign it to this device.</p>

    <label class="search">
      <Icon name="search" size={14} />
      <input type="text" placeholder="Search for a command" bind:value={search} spellcheck="false" />
    </label>

    {#if group === "Macros"}
      <div class="macros">
        {#each macros as def (def.id)}
          <div class="macro">
            <button
              class="macro-row"
              onpointerdown={(e) => beginDrag(e, { macro: def }, def.name)}
              onclick={() => !suppressClick && assignMacro(def)}
              title="Assign to {controlLabel(selected)}, or drag onto a button"
            >
              <span class="macro-swatch" style={def.color ? `background:${def.color}` : ""}></span>
              <span class="macro-name">{def.name}</span>
              <span class="macro-meta">{def.steps.length} steps</span>
            </button>
            <button class="icon" onclick={() => openMacro(def)} aria-label="Edit macro">
              <Icon name="pencil" size={13} />
            </button>
            <button class="icon" onclick={() => deleteMacro(def.id)} aria-label="Delete macro">
              <Icon name="trash" size={13} />
            </button>
          </div>
        {:else}
          <p class="hint">No macros yet.</p>
        {/each}

        <button class="new-macro" onclick={createMacro}>
          <Icon name="plus" size={14} strokeWidth={2} /> Create new macro
        </button>

        <p class="hint">
          Click a macro to bind it to <strong>{controlLabel(selected)}</strong>.
          {#if device.capabilities.onboardMemory}Using {macroBytes}/{macroBudget} bytes of the onboard macro sector.{/if}
        </p>
        <button class="new-macro" onclick={writeToDevice} disabled={writing}>
          <Icon name="chip" size={14} />
          {writing ? "Writing…" : "Re-apply to device"}
        </button>
      </div>
    {:else if group === "Commands" && gameCommands}
      <div class="commands">
        <p class="hint game-head">
          <strong>{gameCommands.name}</strong> — {gameCommands.commands.length} commands from
          Logitech's database.
        </p>
        {#each gameGroups as g (g.name)}
          {@render commandGroup(g)}
        {:else}
          <p class="hint">No commands match “{search}”.</p>
        {/each}
      </div>
    {:else}
      <div class="commands">
        {#each grouped as g (g.name)}
          {@render commandGroup(g)}
        {:else}
          <p class="hint">No commands match “{search}”.</p>
        {/each}
      </div>
    {/if}
  {/snippet}



  {#snippet stageFooter()}
    <div class="stage-controls">
      {#if unplaced.length}
        <div class="unplaced">
          {#each unplaced as control (control.id)}
            {@const bound = assignmentFor(control.id)}
            <button
              class="chip"
              class:active={selected === control.id}
              class:dragover={dragOver === control.id}
              data-control={control.id}
              onclick={() => (selected = control.id)}
              oncontextmenu={(e) => resetControl(e, control.id)}
            >
              {control.label}{#if bound}<strong> → {bound.label}</strong>{/if}
            </button>
          {/each}
        </div>
      {/if}
      {#if views.length > 1}
        <div class="views">
          {#each views as v, i (v)}
            <button class="view-pill" class:active={view === v} onclick={() => (view = v)}>
              {device.kind === "wheel" ? viewLabels[v] : layout ? `View ${i + 1}` : v === "side" ? "Side" : "Front"}
            </button>
          {/each}
        </div>
      {/if}
      {#if hasMKeys}
        <div class="views" role="group" aria-label="M-key state">
          {#each [1, 2, 3] as const as m (m)}
            <button class="view-pill" class:active={mstate === m} onclick={() => (mstate = m)}>M{m}</button>
          {/each}
        </div>
      {/if}
      {#if !hasMKeys}
      <div class="layers">
        <span class:on={layer === "default"}>Default</span>
        <button
          class="switch"
          class:right={layer === "gshift"}
          role="switch"
          aria-checked={layer === "gshift"}
          aria-label="G-Shift layer"
          onclick={() => (layer = layer === "default" ? "gshift" : "default")}
        ></button>
        <span class:on={layer === "gshift"}>G-Shift</span>
      </div>
      {/if}
    </div>
  {/snippet}

  {#snippet stage()}
    {#if keycapMode}
      <div class="keycap-stage">
        {#if activeKeyControl}
          {@const activeBound = assignmentFor(activeKeyControl.id)}
          <div class="keycap-bar">
            <span class="keycap-bar-label">{activeKeyControl.label}</span>
            <span class="keycap-bar-arrow">→</span>
            <span class="keycap-bar-binding" class:bound={!!activeBound}>
              {activeBound?.label ?? activeKeyControl.fallback}
            </span>
            <span class="keycap-bar-hint">Click a key or drag a command · Right-click to reset</span>
          </div>
        {/if}

        <div class="callouts" bind:clientWidth={boxW} bind:clientHeight={boxH}>
          <div
            class="image-box"
            style="left: {imgRect.left}px; top: {imgRect.top}px; width: {imgRect.w}px; height: {imgRect.h}px"
          >
            <DeviceArt
              kind={device.kind}
              productIds={artworkIds(device)}
              variant={view}
              class="render tight"
            />

            {#each placed as control (control.id)}
              {@const spot = spots[control.id]}
              {@const bound = assignmentFor(control.id)}
              <button
                class="keycap-spot"
                class:active={selected === control.id}
                class:dragover={dragOver === control.id}
                class:hovered={hovered === control.id}
                class:bound={!!bound}
                onpointerenter={() => (hovered = control.id)}
                onpointerleave={() => (hovered = null)}
                style="left: {spot.dot.x * 100}%; top: {spot.dot.y * 100}%"
                aria-label={control.label}
                title="{control.label}: {bound?.label ?? control.fallback} (right-click to reset)"
                onclick={() => (selected = control.id)}
                oncontextmenu={(e) => resetControl(e, control.id)}
                data-control={control.id}
              ></button>
            {/each}
          </div>
        </div>

        {#if keycapChipControls.length}
          <div class="keycap-chips">
            {#each keycapChipControls as control (control.id)}
              {@const bound = assignmentFor(control.id)}
              <button
                class="chip"
                class:active={selected === control.id}
                class:dragover={dragOver === control.id}
                onpointerenter={() => (hovered = control.id)}
                onpointerleave={() => (hovered = null)}
                onclick={() => (selected = control.id)}
                oncontextmenu={(e) => resetControl(e, control.id)}
                data-control={control.id}
              >
                {control.label}{#if bound}<strong> → {bound.label}</strong>{/if}
              </button>
            {/each}
          </div>
        {/if}
      </div>
    {:else}
      <div class="callouts" bind:clientWidth={boxW} bind:clientHeight={boxH}>
        <!-- The image box: everything positional is a fraction of this. -->
        <div
          class="image-box"
          style="left: {imgRect.left}px; top: {imgRect.top}px; width: {imgRect.w}px; height: {imgRect.h}px"
        >
          <DeviceArt
            kind={device.kind}
            productIds={artworkIds(device)}
            variant={view}
            class="render tight"
          />

          <svg class="lines" viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
            {#each placed as control (control.id)}
              {@const spot = spots[control.id]}
              <polyline
                points={elbowPoints(spot)}
                fill="none"
                class:active={selected === control.id || hovered === control.id}
              />
            {/each}
          </svg>

          {#each placed as control (control.id)}
            {@const spot = spots[control.id]}
            {@const bound = assignmentFor(control.id)}
            <button
              class="dot"
              class:active={selected === control.id}
              class:dragover={dragOver === control.id}
              class:hovered={hovered === control.id}
              onpointerenter={() => (hovered = control.id)}
              onpointerleave={() => (hovered = null)}
              style="left: {spot.dot.x * 100}%; top: {spot.dot.y * 100}%"
              aria-label={control.label}
              title="Right-click to restore the default"
              onclick={() => (selected = control.id)}
              oncontextmenu={(e) => resetControl(e, control.id)}
              data-control={control.id}
            ></button>

            <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
            <div
              class="callout {spot.side}"
              class:active={selected === control.id}
              class:dragover={dragOver === control.id}
              class:hovered={hovered === control.id}
              onpointerenter={() => (hovered = control.id)}
              onpointerleave={() => (hovered = null)}
              style="left: {spot.label.x * 100}%; top: {spot.label.y * 100}%"
              onclick={() => (selected = control.id)}
              oncontextmenu={(e) => resetControl(e, control.id)}
              data-control={control.id}
            >
              <span class="callout-name">{control.label}</span>
              <span class="callout-binding" class:bound={!!bound} title={control.label}>
                {bound?.label ?? control.fallback}
              </span>
            </div>
          {/each}
        </div>
      </div>
    {/if}
  {/snippet}
</DeviceWorkspace>

{#snippet commandGroup(g: { name: string; items: Command[]; colour: string | null })}
  <button class="group-head" onclick={() => (collapsed = { ...collapsed, [g.name]: !collapsed[g.name] })}>
    {#if g.colour}<span class="swatch" style="background: {g.colour}"></span>{/if}
    <span class="group-name">{g.name}</span>
    <Icon name={collapsed[g.name] ? "chevronDown" : "chevronUp"} size={14} />
  </button>
  {#if !collapsed[g.name]}
    {#each g.items as item (item.label)}
      <button
        class="command"
        class:clear-command={item.value === ""}
        class:linked={linked?.value === item.value && linked?.category === item.category}
        onpointerdown={(e) => beginDrag(e, { command: item }, item.label)}
        onclick={() => !suppressClick && assign(selected, item)}
      >
        <span class="command-key">{prettyKeys(item.value)}</span>
        <span class="command-name">{item.label}</span>
      </button>
    {/each}
  {/if}
{/snippet}

{#if primaryDialog}
  <div class="scrim" role="presentation" onclick={(e) => e.target === e.currentTarget && (primaryDialog = null)}>
    <div class="dialog" role="dialog" aria-modal="true">
      <Icon name="alert" size={30} strokeWidth={1.5} />
      <h3>Primary click required</h3>
      <p>
        {controlLabel(primaryDialog.control)} is your only Primary Click. Assign
        <strong>Actions → Primary Click</strong> to another button first, then change this one.
      </p>
      <div class="dialog-actions">
        <button class="dialog-ok" onclick={() => (primaryDialog = null)}>OK</button>
      </div>
    </div>
  </div>
{/if}

{#if editingMacro}
  {#key editingMacro.id}
    <MacroEditor
    macro={editingMacro}
    fresh={editingFresh}
    onsave={saveMacro}
    onclose={() => {
      editingMacro = null;
      editingFresh = false;
    }}
    />
  {/key}
{/if}

<style>
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 30;
    display: grid;
    place-items: center;
    background: rgba(0, 0, 0, 0.65);
  }

  .dialog {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 14px;
    width: 420px;
    padding: 28px 28px 22px;
    border-radius: 8px;
    background: var(--surface);
    text-align: center;
    color: var(--text);
  }

  .dialog h3 {
    font-size: 16px;
    font-weight: 700;
  }

  .dialog p {
    font-size: 12px;
    line-height: 1.5;
    color: var(--text-dim);
  }

  .dialog p strong {
    color: var(--text);
  }

  .dialog-actions {
    display: flex;
    gap: 10px;
    margin-top: 6px;
  }

  .dialog-ok {
    padding: 9px 26px;
    border-radius: 4px;
    background: var(--cyan);
    font-family: var(--font);
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: #fff;
  }

  .group-tabs {
    display: flex;
    flex-wrap: wrap;
    gap: 14px 18px;
    border-bottom: 1px solid var(--line);
  }

  .group-tab {
    padding: 0 0 9px;
    font-family: var(--font);
    font-size: 12.5px;
    font-weight: 600;
    letter-spacing: 0.1em;
    text-transform: uppercase;
    color: var(--text-dim);
    border-bottom: 2px solid transparent;
    margin-bottom: -1px;
  }

  .group-tab:hover {
    color: var(--text);
  }

  .group-tab.active {
    color: var(--text);
    border-bottom-color: var(--cyan);
  }

  .search {
    display: flex;
    align-items: center;
    gap: 9px;
    padding: 0 0 8px;
    border-bottom: 1px solid var(--line);
    color: var(--text-dimmer);
  }

  .search input {
    flex: 1;
    background: none;
    border: none;
    outline: none;
    font-size: 13px;
    user-select: text;
  }

  .commands {
    display: flex;
    flex-direction: column;
    overflow-y: auto;
  }

  .game-head {
    padding: 4px 6px 8px;
  }

  .group-head {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 12px 4px 6px;
    font-family: var(--font);
    font-size: 13px;
    font-weight: 700;
    color: var(--text);
    text-align: left;
  }

  .group-name {
    flex: 1;
  }

  .macro-swatch {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--text-dimmer);
  }

  .stage-controls {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 22px;
  }

  .views {
    display: flex;
    gap: 6px;
  }

  .view-pill {
    height: 20px;
    padding: 0 10px;
    border-radius: 999px;
    border: 1px solid var(--text);
    font-family: var(--font);
    font-size: 10px;
    font-weight: 700;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    color: var(--text);
  }

  .view-pill.active {
    background: var(--text);
    color: #000;
  }

  .layers {
    display: flex;
    align-items: center;
    gap: 12px;
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--text-dimmer);
  }

  .layers .on {
    color: var(--text);
  }

  .switch {
    position: relative;
    width: 30px;
    height: 16px;
    border-radius: 999px;
    background: #3a3b3f;
  }

  .switch::after {
    content: "";
    position: absolute;
    top: 2px;
    left: 2px;
    width: 12px;
    height: 12px;
    border-radius: 50%;
    background: #fff;
    transition: left 120ms var(--ease);
  }

  .switch.right::after {
    left: 16px;
  }

  .swatch {
    width: 8px;
    height: 8px;
    border-radius: 2px;
  }

  .command {
    display: flex;
    align-items: baseline;
    gap: 12px;
    padding: 9px 6px;
    border-bottom: 1px solid var(--line);
    text-align: left;
    cursor: grab;
  }

  .command:hover {
    background: var(--surface-2);
  }

  .command:active {
    cursor: grabbing;
  }

  .command-key {
    min-width: 84px;
    font-family: var(--font);
    font-size: 12.5px;
    font-weight: 600;
    color: var(--text);
  }

  .command-name {
    font-size: 12.5px;
    color: var(--text-dim);
  }

  .clear-command .command-key {
    color: var(--text-dimmer);
  }

  .macros {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .macro {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .macro-row {
    flex: 1;
    display: flex;
    align-items: baseline;
    gap: 10px;
    padding: 9px 10px;
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    background: var(--surface-2);
    text-align: left;
  }

  .macro-row:hover {
    border-color: var(--cyan);
  }

  .macro-name {
    flex: 1;
    font-family: var(--font);
    font-size: 13.5px;
    font-weight: 600;
  }

  .macro-meta {
    font-size: 11px;
    color: var(--text-dimmer);
  }

  .new-macro {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 8px;
    padding: 9px;
    border: 1px dashed var(--line-strong);
    border-radius: var(--radius-sm);
    font-size: 12px;
    color: var(--text-dim);
  }

  .new-macro:hover:not(:disabled) {
    color: var(--text);
    border-color: var(--text-dim);
  }

  .new-macro:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .icon {
    display: grid;
    place-items: center;
    width: 28px;
    height: 28px;
    border-radius: var(--radius-sm);
    color: var(--text-dimmer);
  }

  .icon:hover {
    background: var(--surface-3);
    color: var(--text);
  }

  .keycap-stage {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 10px;
    width: 100%;
    height: 100%;
    min-height: 0;
    padding: 4px 0 6px;
  }

  .keycap-bar {
    flex: none;
    display: inline-flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 12px;
    padding: 9px 16px;
    border-radius: var(--radius-pill);
    background: rgba(18, 20, 26, 0.9);
    border: 1px solid var(--line);
    backdrop-filter: blur(8px);
    font-size: 12.5px;
  }

  .keycap-bar-label {
    font-weight: 700;
    color: var(--text);
  }

  .keycap-bar-arrow {
    color: var(--text-dimmer);
  }

  .keycap-bar-binding {
    font-weight: 700;
    color: var(--cyan);
  }

  .keycap-bar-binding.bound {
    color: #f5b400;
  }

  .keycap-bar-hint {
    font-size: 11px;
    color: var(--text-dim);
    border-left: 1px solid var(--line);
    padding-left: 12px;
  }

  .keycap-spot {
    position: absolute;
    width: 3.1%;
    height: 6.4%;
    transform: translate(-50%, -50%);
    border-radius: 6px;
    border: 1.5px solid rgba(0, 169, 224, 0.55);
    background: rgba(0, 169, 224, 0.12);
    cursor: pointer;
    z-index: 27;
    transition: border-color 120ms var(--ease), background 120ms var(--ease), box-shadow 120ms var(--ease), transform 120ms var(--ease);
  }

  .keycap-spot:hover,
  .keycap-spot.hovered {
    border-color: var(--cyan);
    background: rgba(0, 169, 224, 0.28);
    box-shadow: 0 0 0 3px rgba(0, 169, 224, 0.22);
    transform: translate(-50%, -50%) scale(1.08);
  }

  .keycap-spot.bound {
    border-color: rgba(245, 180, 0, 0.85);
    background: rgba(245, 180, 0, 0.2);
  }

  .keycap-spot.active {
    border-color: #fff;
    background: rgba(0, 169, 224, 0.42);
    box-shadow: 0 0 0 3px rgba(0, 169, 224, 0.45), 0 0 16px rgba(0, 169, 224, 0.55);
  }

  .keycap-spot.dragover {
    border-color: var(--cyan);
    border-style: dashed;
    background: rgba(0, 169, 224, 0.38);
    transform: translate(-50%, -50%) scale(1.16);
  }

  .keycap-chips {
    flex: none;
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: 6px;
    max-width: 960px;
    padding: 0 12px;
  }

  .callouts {
    position: relative;
    flex: 1;
    width: 100%;
    height: 100%;
    min-height: 0;
  }

  .image-box {
    position: absolute;
  }

  .image-box :global(.render) {
    position: absolute;
    inset: 0;
  }

  .lines {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    overflow: visible;
    pointer-events: none;
    z-index: 26;
  }

  .lines polyline {
    stroke: rgba(255, 255, 255, 0.34);
    stroke-width: 1.4;
    stroke-linejoin: round;
    stroke-linecap: round;
    vector-effect: non-scaling-stroke;
    transition: stroke 120ms var(--ease), stroke-width 120ms var(--ease);
  }

  .lines polyline.active {
    stroke: var(--cyan);
    stroke-width: 2;
  }

  .dot {
    position: absolute;
    width: 12px;
    height: 12px;
    transform: translate(-50%, -50%);
    border: 2px solid #fff;
    border-radius: 50%;
    background: rgba(12, 14, 18, 0.78);
    box-shadow: 0 0 0 3px rgba(0, 0, 0, 0.35);
    transition: transform 120ms var(--ease), border-color 120ms var(--ease), box-shadow 120ms var(--ease), background 120ms var(--ease);
    z-index: 27;
  }

  .dot.hovered,
  .dot:hover {
    border-color: var(--cyan);
    box-shadow: 0 0 0 5px rgba(0, 169, 224, 0.28);
    transform: translate(-50%, -50%) scale(1.22);
  }

  .dot.active {
    border-color: var(--cyan);
    background: var(--cyan);
    box-shadow: 0 0 0 5px rgba(0, 169, 224, 0.32), 0 0 12px rgba(0, 169, 224, 0.6);
  }

  .dot.dragover {
    border-color: var(--cyan);
    box-shadow: 0 0 0 6px rgba(0, 169, 224, 0.4);
    transform: translate(-50%, -50%) scale(1.4);
  }

  .callout {
    position: absolute;
    display: flex;
    flex-direction: column;
    gap: 1px;
    max-width: 175px;
    padding: 5px 10px;
    border-radius: 8px;
    border: 1px solid var(--line);
    background: rgba(18, 20, 26, 0.88);
    backdrop-filter: blur(8px);
    cursor: pointer;
    z-index: 28;
    transition: border-color 120ms var(--ease), background 120ms var(--ease), box-shadow 120ms var(--ease);
  }

  /* The anchor is where the leader line ends; the label grows away from the
     image, so left-side labels end at the anchor and right-side ones begin. */
  .callout.left {
    transform: translate(-100%, -50%);
    text-align: right;
    align-items: flex-end;
  }

  .callout.right {
    transform: translate(0, -50%);
    text-align: left;
    align-items: flex-start;
  }

  .callout.top {
    transform: translate(-50%, -100%);
    text-align: center;
    align-items: center;
  }

  .callout.bottom {
    transform: translate(-50%, 0);
    text-align: center;
    align-items: center;
  }

  .callout.hovered {
    border-color: var(--line-strong);
    background: rgba(28, 31, 40, 0.94);
  }

  .callout.active {
    border-color: var(--cyan);
    box-shadow: 0 0 0 2px rgba(0, 169, 224, 0.2);
  }

  .callout.dragover {
    border-color: var(--cyan);
    border-style: dashed;
    background: rgba(0, 169, 224, 0.16);
  }

  .callout-name {
    font-size: 9.5px;
    font-weight: 600;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--text-dim);
    white-space: nowrap;
  }

  /* G HUB prints the bound command as the label: white by default, yellow when changed. */
  .callout-binding {
    font-size: 12px;
    font-weight: 700;
    color: var(--text);
    white-space: nowrap;
  }

  .callout-binding.bound {
    color: #f5b400;
  }

  .hint {
    font-size: 11.5px;
    color: var(--text-dimmer);
    line-height: 1.55;
  }

  .hint strong {
    color: var(--text-dim);
    font-weight: 600;
  }


  .command.linked {
    background: var(--accent-soft);
  }

  .unplaced {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: 6px;
  }

  .chip {
    padding: 5px 11px;
    border: 1px solid var(--line);
    border-radius: var(--radius-pill);
    font-size: 11.5px;
    color: var(--text-dim);
  }

  .chip strong {
    color: #f5b400;
  }

  .chip.active,
  .chip.dragover {
    border-color: var(--cyan);
    color: var(--text);
  }

  .drag-ghost {
    position: fixed;
    z-index: 1000;
    padding: 6px 10px;
    border-radius: var(--radius-sm);
    background: var(--accent, #1196ff);
    color: #fff;
    font-size: 12px;
    font-weight: 700;
    pointer-events: none;
    box-shadow: 0 6px 18px rgba(0, 0, 0, 0.5);
  }

</style>
