/**
 * Parse the two payloads the PC already prints:
 *
 *   palmpad://pair?v=1&host=192.168.1.20&port=12000&pk=...&fp=...&token=...
 *   http://192.168.1.20:12000/#token=...
 *
 * `wx.scanCode` returns the raw string; the mini program never opens the URL.
 */

import { fromBase64Url } from "../lib/bytes";
import { DEFAULT_PORT, splitHostPort } from "../lib/servers";

export interface PairingInfo {
  host: string;
  port: number;
  token?: string;
  /** base64url X25519 static key when the QR carries it. */
  pk?: string;
  fp?: string;
  name?: string;
}

export function parsePairing(raw: string): PairingInfo | null {
  const text = raw.trim();
  if (!text) return null;
  if (/^palmpad:\/\//i.test(text)) return parseUri(text);
  if (/^https?:\/\//i.test(text)) return parseUrl(text);
  const { host, port } = splitHostPort(text);
  return host ? { host, port } : null;
}

function parseUri(text: string): PairingInfo | null {
  const rest = text.slice("palmpad://".length);
  const queryAt = rest.indexOf("?");
  const path = (queryAt >= 0 ? rest.slice(0, queryAt) : rest).replace(/\/+$/, "");
  if (path !== "pair") return null;
  const params = parseQuery(queryAt >= 0 ? rest.slice(queryAt + 1) : "");
  const host = params.host ?? "";
  const port = validPort(Number(params.port ?? DEFAULT_PORT));
  if (!host || port === null) return null;
  const pk = validKey(params.pk);
  return {
    host,
    port,
    token: params.token || undefined,
    pk,
    fp: params.fp ? params.fp.toUpperCase() : undefined,
    name: params.name || undefined,
  };
}

function parseUrl(text: string): PairingInfo | null {
  const match = /^https?:\/\/([^/?#]+)([^#]*)?(?:#(.*))?$/i.exec(text);
  if (!match) return null;
  const { host, port } = splitHostPort(match[1]);
  if (!host) return null;
  const query = match[2]?.startsWith("?") ? match[2].slice(1) : "";
  const params = parseQuery(query);
  const fragment = parseQuery(match[3] ?? "");
  const pk = validKey(params.pk ?? fragment.pk);
  return {
    host,
    port,
    token: params.token || fragment.token || undefined,
    pk,
    fp: (params.fp ?? fragment.fp)?.toUpperCase(),
    name: params.name || fragment.name || undefined,
  };
}

function parseQuery(text: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const part of text.split("&")) {
    if (!part) continue;
    const equals = part.indexOf("=");
    const key = decode(equals >= 0 ? part.slice(0, equals) : part);
    if (!key) continue;
    out[key] = decode(equals >= 0 ? part.slice(equals + 1) : "");
  }
  return out;
}

function decode(value: string): string {
  try {
    return decodeURIComponent(value);
  } catch {
    return value;
  }
}

function validPort(port: number): number | null {
  return Number.isInteger(port) && port > 0 && port <= 65535 ? port : null;
}

function validKey(value: string | undefined): string | undefined {
  if (!value) return undefined;
  try {
    return fromBase64Url(value).length === 32 ? value : undefined;
  } catch {
    return undefined;
  }
}
