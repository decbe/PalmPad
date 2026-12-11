import { mount } from "svelte";
import "./app.css";
import App from "./App.svelte";

const target = document.getElementById("app");
if (!target) throw new Error("missing #app");

// The page is a remote control, not a document: a double tap must not zoom and
// a long press must not open the link/image menu. Text fields are exempt so
// native selection and paste still work. `touch-action: manipulation` plus the
// viewport meta covers most engines; iOS needs the WebKit gesture events.
function isEditable(target: EventTarget | null): boolean {
  const element = target as HTMLElement | null;
  if (!element) return false;
  const tag = element.tagName;
  return tag === "INPUT" || tag === "TEXTAREA" || element.isContentEditable;
}

document.addEventListener("gesturestart", (event) => event.preventDefault());
document.addEventListener("gesturechange", (event) => event.preventDefault());
document.addEventListener("dblclick", (event) => {
  if (!isEditable(event.target)) event.preventDefault();
});
document.addEventListener("contextmenu", (event) => {
  if (!isEditable(event.target)) event.preventDefault();
});

// Android WebView 83 (the system WebView on Android 10) predates flex `gap`:
// rows silently collapse to touching items. Grid gap is old enough to use
// everywhere, so only the flex containers need the margin fallback. The
// probe runs before mount and adds a class the CSS keys off; `?no-flex-gap=1`
// forces the fallback so it can be checked in a modern browser.
function supportsFlexGap(): boolean {
  const host = document.createElement("div");
  host.style.cssText =
    "display:flex;gap:10px;position:absolute;visibility:hidden;pointer-events:none";
  host.append(document.createElement("i"), document.createElement("i"));
  document.body.append(host);
  const [first, second] = host.children as unknown as HTMLElement[];
  const supported =
    second.getBoundingClientRect().left - first.getBoundingClientRect().right > 0;
  host.remove();
  return supported;
}

const forceNoFlexGap = new URLSearchParams(location.search).has("no-flex-gap");
if (forceNoFlexGap || !supportsFlexGap()) {
  document.documentElement.classList.add("no-flex-gap");
}

const app = mount(App, { target });
export default app;
