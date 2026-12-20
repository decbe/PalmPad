import { app } from "./state.svelte.js";
import { parseControlConfig } from "../control";
import { type ComboKey } from "../keyboard";
import { formatShortcut, sanitizeShortcuts, saveShortcuts, sendShortcut, type ShortcutBinding } from "../shortcuts";
import { type TouchpadEvent } from "../touchpad";
import * as shell from "./shell.js";

export function handlePad(events: TouchpadEvent[], speed = 0, point?: { x: number; y: number }): void {
  if (app.padSuspended || inputBlocked()) return;
  for (const event of events) {
    // Drag mode owns the left button. A stray tap or tap-drag must not click
    // or silently release the latch while the other finger is moving.
    if (app.dragLocked && (event.kind === "click" || event.kind === "button")) continue;
    app.counters.pointer += 1;
    switch (event.kind) {
      case "move": {
        const step = app.motion.step(event.dx, event.dy, speed);
        if (step.dx !== 0 || step.dy !== 0) app.client?.move(step.dx, step.dy);
        break;
      }
      case "scroll":
        if (event.dx !== 0 || event.dy !== 0) app.client?.scroll(event.dy, event.dx);
        break;
      case "zoom":
        app.client?.zoom(event.delta);
        break;
      case "click": {
        app.client?.click(event.button);
        shell.haptic(event.button === "left" ? 6 : 12);
        shell.feedback(event.button === "right" ? "右键" : event.button === "middle" ? "中键" : "左键");
        if (point) shell.spawnRipple(point.x, point.y, event.button);
        break;
      }
      case "button":
        app.client?.mouseButton(event.button, event.down);
        if (event.down) shell.haptic(10);
        break;
      case "swipe":
        handleSwipe(event.fingers, event.direction);
        break;
    }
  }
}

export function handleSwipe(fingers: 3 | 4, direction: "left" | "right" | "up" | "down"): void {
  if (inputBlocked()) return;
  if (!app.pointerConfig.gestures) return;
  shell.haptic(12);
  if (fingers === 3) {
    app.client?.key("tab", { alt: true, shift: direction === "right" });
    shell.feedback("切换窗口");
  } else if (direction === "left") {
    app.client?.key("left", { alt: true });
    shell.feedback("后退");
  } else if (direction === "right") {
    app.client?.key("right", { alt: true });
    shell.feedback("前进");
  }
}

export function fingerAt(event: PointerEvent): { x: number; y: number } {
  const rect = app.padEl?.getBoundingClientRect();
  if (!rect) return { x: 0, y: 0 };
  return { x: event.clientX - rect.left, y: event.clientY - rect.top };
}

export function padDown(event: PointerEvent): void {
  if (!app.connected || app.padSuspended) return;
  if ((event.target as Element | null)?.closest?.(".video-loupe-grip")) return;
  if (event.pointerType === "touch" && Math.max(event.width, event.height) > 70) return;
  (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
  app.padTouched = true;
  if (document.activeElement instanceof HTMLTextAreaElement) {
    document.activeElement.blur();
  }
  app.composerPanel = null;
  app.lastPadAt = event.timeStamp;
  app.lastPadX = event.clientX;
  app.lastPadY = event.clientY;
  app.padSpeed = 0;
  app.motion.reset();
  app.activePointers.add(event.pointerId);
  const point = fingerAt(event);
  app.finger = { ...point, show: true, two: app.activePointers.size >= 2 };
  app.pad.down(event.pointerId, event.clientX, event.clientY, performance.now());
  if (app.padLongPressTimer) clearTimeout(app.padLongPressTimer);
  app.padLongPressTimer = setTimeout(() => {
    app.padLongPressTimer = null;
    handlePad(app.pad.longPress(performance.now()), 0, app.finger);
  }, 550);
}

export function padMove(event: PointerEvent): void {
  if (!app.connected || app.padSuspended) return;
  if (!app.activePointers.has(event.pointerId)) return;
  const coalesced =
    typeof event.getCoalescedEvents === "function" ? event.getCoalescedEvents() : [];
  const points = coalesced.length > 0 ? coalesced : [event];
  for (const point of points) {
    const dt = Math.max(1, point.timeStamp - app.lastPadAt);
    const dx = point.clientX - app.lastPadX;
    const dy = point.clientY - app.lastPadY;
    const instant = Math.min(5, Math.hypot(dx, dy) / dt);
    app.padSpeed = app.padSpeed * 0.55 + instant * 0.45;
    app.lastPadAt = point.timeStamp;
    app.lastPadX = point.clientX;
    app.lastPadY = point.clientY;
    handlePad(
      app.pad.move(event.pointerId, point.clientX, point.clientY),
      app.padSpeed,
    );
  }
  const point = fingerAt(event);
  app.finger = { ...point, show: true, two: app.activePointers.size >= 2 };
}

export function padUp(event: PointerEvent): void {
  if (app.padSuspended) return;
  if (!app.activePointers.has(event.pointerId)) {
    (event.currentTarget as HTMLElement).releasePointerCapture?.(event.pointerId);
    return;
  }
  (event.currentTarget as HTMLElement).releasePointerCapture?.(event.pointerId);
  if (app.padLongPressTimer) {
    clearTimeout(app.padLongPressTimer);
    app.padLongPressTimer = null;
  }
  app.padSpeed = 0;
  const point = fingerAt(event);
  app.activePointers.delete(event.pointerId);
  if (app.activePointers.size === 0) app.finger = { ...app.finger, show: false, two: false };
  else app.finger = { ...app.finger, two: true };
  handlePad(app.pad.up(event.pointerId, performance.now()), 0, point);
}

export function padCancel(): void {
  if (app.padSuspended) return;
  if (app.padLongPressTimer) {
    clearTimeout(app.padLongPressTimer);
    app.padLongPressTimer = null;
  }
  app.padSpeed = 0;
  app.activePointers.clear();
  app.finger = { ...app.finger, show: false, two: false };
  handlePad(app.pad.cancel());
}

export function suspendPadForMagnifier(): void {
  if (app.padSuspended) return;
  if (app.padLongPressTimer) {
    clearTimeout(app.padLongPressTimer);
    app.padLongPressTimer = null;
  }
  app.padSpeed = 0;
  app.motion.reset();
  app.activePointers.clear();
  app.finger = { ...app.finger, show: false, two: false };
  app.padTouched = false;
  // Flush any button held by the touchpad before dropping its gesture.
  releaseDrag(true);
  const release = app.pad.suspend();
  if (release.length > 0) handlePad(release, 0);
  if (app.railPointerId !== null) {
    app.padEl?.releasePointerCapture?.(app.railPointerId);
    app.railPointerId = null;
    app.railCarry = 0;
    app.railActive = false;
  }
  app.padSuspended = true;
}

export function resumePadFromMagnifier(): void {
  if (!app.padSuspended) return;
  app.padSuspended = false;
  app.activePointers.clear();
  app.pad.resume();
}

export function setMagnifierResizing(resizing: boolean): void {
  if (resizing) suspendPadForMagnifier();
  else resumePadFromMagnifier();
}

export function railDown(event: PointerEvent): void {
  if (!app.connected || app.padSuspended) return;
  event.stopPropagation();
  (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
  app.railPointerId = event.pointerId;
  app.railLastY = event.clientY;
  app.railCarry = 0;
  app.railActive = true;
  app.padTouched = true;
  shell.haptic(5);
}

export function railMove(event: PointerEvent): void {
  if (app.padSuspended || app.railPointerId !== event.pointerId || !app.connected || inputBlocked()) return;
  event.stopPropagation();
  const dy = event.clientY - app.railLastY;
  app.railLastY = event.clientY;
  app.railCarry += dy * 0.45;
  const step = Math.trunc(app.railCarry);
  if (step !== 0) {
    app.railCarry -= step;
    app.counters.pointer += 1;
    app.client?.scroll(-step, 0);
  }
}

export function railUp(event: PointerEvent): void {
  if (app.padSuspended || app.railPointerId !== event.pointerId) return;
  event.stopPropagation();
  (event.currentTarget as HTMLElement).releasePointerCapture?.(event.pointerId);
  app.railPointerId = null;
  app.railCarry = 0;
  app.railActive = false;
}

export function toggleDrag(): void {
  if (!app.connected || inputBlocked()) return;
  if (app.dragLocked) {
    releaseDrag();
    return;
  }
  app.dragLocked = true;
  app.counters.pointer += 1;
  app.client?.mouseButton("left", true);
  shell.haptic(12);
  shell.feedback("拖拽中 · 再点结束");
}

export function releaseDrag(quiet = false): void {
  if (!app.dragLocked) return;
  app.dragLocked = false;
  app.counters.pointer += 1;
  app.client?.mouseButton("left", false);
  if (!quiet) {
    shell.haptic(7);
    shell.feedback("拖拽结束");
  }
}

export function press(key: string): void {
  if (inputBlocked()) return;
  shell.haptic(6);
  app.counters.key += 1;
  app.client?.key(key, { ctrl: app.ctrl, alt: app.alt, shift: app.shift });
}

export function pressCombo(combo: ComboKey): void {
  if (inputBlocked()) return;
  shell.haptic(9);
  app.counters.key += 1;
  app.client?.key(combo.key, { ctrl: combo.ctrl, alt: combo.alt, shift: combo.shift });
  shell.feedback(`${combo.modLabel} + ${combo.keyLabel}`);
}

export function pressShortcut(binding: ShortcutBinding): void {
  if (!app.connected) return;
  if (inputBlocked()) {
    shell.feedback("桌面端持有控制权");
    return;
  }
  shell.haptic(9);
  app.counters.key += 1;
  if (app.client) sendShortcut(app.client, binding);
  shell.feedback(binding.label ?? formatShortcut(binding));
}

export function persistShortcuts(next: ShortcutBinding[]): void {
  const clean = sanitizeShortcuts(next);
  app.shortcuts = clean;
  saveShortcuts(clean);
}

export function applyDesktopControl(value: unknown): void {
  const status = parseControlConfig(value);
  const next = status.owner === "desktop";
  if (next && !app.desktopControlling) {
    releaseDrag(true);
    padCancel();
    app.railPointerId = null;
    app.railCarry = 0;
    app.railActive = false;
    app.ctrl = false;
    app.alt = false;
    app.shift = false;
    if (app.previewTimer) {
      clearTimeout(app.previewTimer);
      app.previewTimer = null;
    }
    app.previewActive = false;
  }
  app.desktopControlling = next;
  app.controlLabel = status.label;
  // Device/idle ownership means a previous lease error no longer applies
  // (the other controller released it, or nobody holds it any more).
  if (!next && (status.owner === "device" || status.owner === "idle")) {
    app.leaseBlocked = false;
  }
}

export function inputBlocked(): boolean {
  if (!app.desktopControlling) return false;
  // Pointer move fires dozens of times a second; the persistent notice bar
  // already explains the situation, so rate-limit the transient toast.
  const now = Date.now();
  if (now - app.lastInputBlockedToast > 2000) {
    app.lastInputBlockedToast = now;
    shell.showToast("桌面端正在控制，可点此取回控制权");
  }
  return true;
}

export function takeBackControl(): void {
  app.client?.takeControl();
  app.leaseBlocked = false;
  app.error = "";
  shell.closeSheet();
}
