/**
 * Platform policy for the WebSocket video fallback.
 *
 * The WS video fallback is enabled on iOS too: RTC can be blocked on networks
 * that drop UDP, and the MSE <video> path is safe on WebKit as long as the
 * WebCodecs/canvas draw path is avoided. Two iOS-specific guards remain:
 * the WS video race stays disabled (iOS cannot afford a speculative second
 * decoder), and WS video on iOS prefers MSE over WebCodecs + canvas, whose
 * drawImage(VideoFrame) path previously wedged the WebKit renderer.
 *
 * iPhone Safari only exposes MSE as `ManagedMediaSource` from iOS 17.1 on
 * (classic `MediaSource` was never available there), so MSE can only be
 * preferred when the browser actually provides one of the constructors.
 * Without it, WebCodecs H.264 (available since iOS 16.4) remains the path.
 * These are pure functions so the rules are unit-testable without a browser.
 */

export interface NavigatorLike {
  userAgent?: string;
  maxTouchPoints?: number;
}

/**
 * True on iOS/iPadOS WebKit. iPadOS 13+ reports a desktop Safari user agent,
 * so a Macintosh UA with more than one touch point is treated as an iPad.
 */
export function isIosWebKit(nav: NavigatorLike | null | undefined): boolean {
  if (!nav) return false;
  const ua = nav.userAgent ?? "";
  if (/iPhone|iPad|iPod/i.test(ua)) return true;
  return /Macintosh/i.test(ua) && (nav.maxTouchPoints ?? 0) > 1;
}

/** Whether this platform may use the WebSocket video path at all. */
export function allowsWsVideo(_ios: boolean): boolean {
  return true;
}

/** Whether the short RTC-vs-WS video race may start a speculative candidate. */
export function allowsWsVideoRace(ios: boolean): boolean {
  return !ios;
}

export interface MseGlobalsLike {
  ManagedMediaSource?: unknown;
  MediaSource?: unknown;
}

/**
 * Whether the browser exposes an MSE constructor: classic `MediaSource` or
 * Safari's iPhone-only `ManagedMediaSource` (iOS 17.1+). Both are absent on
 * iPhone browsers older than 17.1, where WebCodecs must decode instead.
 */
export function hasMseSupport(globals: MseGlobalsLike | null | undefined): boolean {
  return (
    typeof globals?.ManagedMediaSource === "function" ||
    typeof globals?.MediaSource === "function"
  );
}

/** Whether WS video should decode through MSE instead of WebCodecs + canvas. */
export function prefersWsMse(ios: boolean, mseAvailable = true): boolean {
  return ios && mseAvailable;
}
