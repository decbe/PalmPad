/**
 * Platform policy for the WebSocket video fallback.
 *
 * iOS WebKit can wedge its GPU/compositor process on the WebSocket H.264
 * decode/draw path, which freezes the page. RTC video has been stable there,
 * so iOS keeps RTC only: no WS video race and no automatic WS video fallback.
 * These are pure functions so the rule is unit-testable without a browser.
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
export function allowsWsVideo(ios: boolean): boolean {
  return !ios;
}
