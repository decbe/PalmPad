/**
 * Saved PCs (one phone can be paired with several), plus the small amount of
 * address parsing the setup screen needs.
 *
 * `localStorage["palmpad.pair"]` still holds the client identity. This module
 * owns the server list; the legacy single `deviceId`/`serverPublicKey` fields
 * are only read once, for migration.
 */

import { sha256 } from "@noble/hashes/sha256";
import { hex, toBase64Url } from "./bytes";

const SERVERS_KEY = "palmpad.servers.v1";
const MAX_SERVERS = 20;
export const DEFAULT_PORT = 12000;
/** Default LAN HTTPS listener port (palmpad-server `PALMPAD_TLS_PORT`). */
export const DEFAULT_TLS_PORT = 12443;

export interface KnownServer {
  /** base64url of the server's X25519 static public key. */
  pk: string;
  /** Uppercase first 16 hex chars of SHA-256(pk). */
  fp: string;
  name: string;
  host: string;
  port: number;
  /** HTTPS/WSS pairing (default false for entries saved before TLS support). */
  tls?: boolean;
  /** This phone's device id on that PC. */
  deviceId: string;
  lastOk: number;
}

interface StoredList {
  version: 1;
  servers: KnownServer[];
}

export interface LegacyPairing {
  host: string;
  tls?: boolean;
  deviceId?: string;
  serverPublicKey?: Uint8Array;
}

/** Matches Rust's `Identity::short_fingerprint`. */
export function shortFingerprint(pk: Uint8Array): string {
  return hex(sha256(pk)).slice(0, 16).toUpperCase();
}

export function loadServers(): KnownServer[] {
  try {
    const raw = localStorage.getItem(SERVERS_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as StoredList;
    if (!Array.isArray(parsed.servers)) return [];
    return parsed.servers.filter(isServer).slice(0, MAX_SERVERS);
  } catch {
    return [];
  }
}

export function saveServers(servers: KnownServer[]): void {
  try {
    const value: StoredList = { version: 1, servers: servers.slice(0, MAX_SERVERS) };
    localStorage.setItem(SERVERS_KEY, JSON.stringify(value));
  } catch {
    // Private mode or quota: the pairing still works for this page load.
  }
}

/** Insert or replace by public key; most recent first. */
export function upsertServer(server: KnownServer): KnownServer[] {
  const next = loadServers().filter((item) => item.pk !== server.pk);
  next.unshift(server);
  const trimmed = next.slice(0, MAX_SERVERS);
  saveServers(trimmed);
  return trimmed;
}

export function removeServer(pk: string): KnownServer[] {
  const next = loadServers().filter((item) => item.pk !== pk);
  saveServers(next);
  return next;
}

/** Move the pre-multi-server pairing into the list on first load. */
export function migrateLegacy(pairing: LegacyPairing): KnownServer[] {
  const current = loadServers();
  if (current.length > 0) return current;
  if (!pairing.deviceId || !pairing.serverPublicKey || pairing.serverPublicKey.length !== 32) {
    return current;
  }
  const parsed = parsePairingLink(pairing.host, pairing.tls === true);
  const { host, port, tls } = parsed;
  if (!host) return current;
  const entry: KnownServer = {
    pk: toBase64Url(pairing.serverPublicKey),
    fp: shortFingerprint(pairing.serverPublicKey),
    name: "已配对的电脑",
    host,
    port,
    ...(tls ? { tls: true } : {}),
    deviceId: pairing.deviceId,
    lastOk: Date.now(),
  };
  saveServers([entry]);
  return [entry];
}

function parseHostPort(value: string, defaultPort: number): { host: string; port: number } {
  const text = value.trim();
  if (!text) return { host: "", port: defaultPort };
  const withoutScheme = text
    .replace(/^[a-z][a-z0-9+.-]*:\/\//i, "")
    .split(/[/?#]/)[0];
  if (withoutScheme.startsWith("[")) {
    const end = withoutScheme.indexOf("]");
    if (end > 0) {
      const host = withoutScheme.slice(1, end);
      const rest = withoutScheme.slice(end + 1);
      const port = rest.startsWith(":") ? Number(rest.slice(1)) : defaultPort;
      return { host, port: validPort(port, defaultPort) };
    }
  }
  const colon = withoutScheme.lastIndexOf(":");
  if (colon > 0) {
    const tail = withoutScheme.slice(colon + 1);
    if (/^\d+$/.test(tail)) {
      const port = Number(tail);
      if (validPort(port, defaultPort) === port) {
        return { host: withoutScheme.slice(0, colon), port };
      }
    }
  }
  return { host: withoutScheme, port: defaultPort };
}

export function splitHostPort(value: string): { host: string; port: number } {
  return parseHostPort(value, DEFAULT_PORT);
}

export interface ParsedPairing {
  host: string;
  port: number;
  tls: boolean;
  token?: string;
  pk?: string;
  fp?: string;
}

/**
 * Parse a manual address, `https://host:port/#token=…` URL, or
 * `palmpad://pair?v=1&host=…&port=…&tls=1&tls_port=…&token=…` link.
 *
 * `fallbackTls` is used for bare `host[:port]` input; an HTTPS page passes
 * `true` so the page's own host is treated as TLS.
 */
export function parsePairingLink(value: string, fallbackTls = false): ParsedPairing {
  const text = value.trim();
  if (!text) {
    return { host: "", port: fallbackTls ? DEFAULT_TLS_PORT : DEFAULT_PORT, tls: fallbackTls };
  }
  if (/^palmpad:\/\/pair/i.test(text)) {
    const queryIndex = text.indexOf("?");
    const query = queryIndex >= 0 ? text.slice(queryIndex + 1) : "";
    const params = new URLSearchParams(query);
    const host = (params.get("host") ?? "").trim().replace(/^\[|\]$/g, "");
    const flag = (params.get("tls") ?? "").trim().toLowerCase();
    const schemeParam = (params.get("scheme") ?? params.get("protocol") ?? "")
      .trim()
      .toLowerCase();
    const tls =
      flag === "1" ||
      flag === "true" ||
      flag === "yes" ||
      schemeParam === "https" ||
      schemeParam === "wss";
    const rawPort = tls
      ? (params.get("tls_port") ?? params.get("port"))
      : params.get("port");
    const port = parsePort(rawPort, tls ? DEFAULT_TLS_PORT : DEFAULT_PORT);
    const token = params.get("token") ?? undefined;
    const pk = params.get("pk") ?? undefined;
    const fp = params.get("fp") ?? undefined;
    return {
      host,
      port,
      tls,
      ...(token ? { token } : {}),
      ...(pk ? { pk } : {}),
      ...(fp ? { fp } : {}),
    };
  }
  const schemeMatch = /^([a-z][a-z0-9+.-]*):\/\//i.exec(text);
  const scheme = schemeMatch ? schemeMatch[1].toLowerCase() : "";
  const tls = scheme
    ? scheme === "https" || scheme === "wss"
    : fallbackTls;
  const { host, port } = parseHostPort(text, tls ? DEFAULT_TLS_PORT : DEFAULT_PORT);
  let token: string | undefined;
  const hashIndex = text.indexOf("#");
  if (hashIndex >= 0) {
    token = new URLSearchParams(text.slice(hashIndex + 1)).get("token") ?? undefined;
  }
  if (!token) {
    const queryIndex = text.indexOf("?");
    if (queryIndex >= 0) {
      const end = hashIndex > queryIndex ? hashIndex : text.length;
      token =
        new URLSearchParams(text.slice(queryIndex + 1, end)).get("token") ?? undefined;
    }
  }
  return { host, port, tls, ...(token ? { token } : {}) };
}

/**
 * WebSocket scheme for a target: HTTPS targets always use wss, and an HTTPS
 * page never emits ws:// (mixed content is blocked by browsers).
 */
export function websocketScheme(
  tls: boolean | undefined,
  pageProtocol?: string,
): "ws" | "wss" {
  const protocol =
    pageProtocol ?? (typeof location !== "undefined" ? location.protocol : "");
  return tls === true || protocol === "https:" ? "wss" : "ws";
}

/** Control-lane WebSocket URL for a saved or manually entered server. */
export function controlUrlFor(
  host: string,
  port: number,
  tls?: boolean,
  pageProtocol?: string,
): string {
  return `${websocketScheme(tls, pageProtocol)}://${formatAddress(host, port)}/ws/control`;
}

/** `host:port`, with brackets around IPv6 literals. */
export function formatAddress(host: string, port: number): string {
  const value = host.trim().replace(/^\[|\]$/g, "");
  return `${value.includes(":") ? `[${value}]` : value}:${port}`;
}

export function sameAddress(host: string, port: number, other: { host: string; port: number }): boolean {
  return host === other.host && port === other.port;
}

function validPort(port: number, fallback = DEFAULT_PORT): number {
  return Number.isInteger(port) && port > 0 && port <= 65535 ? port : fallback;
}

function parsePort(raw: string | null | undefined, fallback: number): number {
  if (raw && /^\d+$/.test(raw.trim())) {
    const port = Number(raw.trim());
    if (validPort(port, fallback) === port) return port;
  }
  return fallback;
}

function isServer(value: unknown): value is KnownServer {
  if (!value || typeof value !== "object") return false;
  const item = value as Record<string, unknown>;
  return (
    typeof item.pk === "string" &&
    item.pk.length > 0 &&
    typeof item.fp === "string" &&
    typeof item.name === "string" &&
    typeof item.host === "string" &&
    item.host.length > 0 &&
    typeof item.port === "number" &&
    (item.tls === undefined || typeof item.tls === "boolean") &&
    typeof item.deviceId === "string" &&
    item.deviceId.length > 0 &&
    typeof item.lastOk === "number"
  );
}