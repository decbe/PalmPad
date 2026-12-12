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
import { browserStorage, type StorageLike } from "./storageLike";

const SERVERS_KEY = "palmpad.servers.v1";
const MAX_SERVERS = 20;
export const DEFAULT_PORT = 12000;

export interface KnownServer {
  /** base64url of the server's X25519 static public key. */
  pk: string;
  /** Uppercase first 16 hex chars of SHA-256(pk). */
  fp: string;
  name: string;
  host: string;
  port: number;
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
  deviceId?: string;
  serverPublicKey?: Uint8Array;
}

/** Matches Rust's `Identity::short_fingerprint`. */
export function shortFingerprint(pk: Uint8Array): string {
  return hex(sha256(pk)).slice(0, 16).toUpperCase();
}

export function loadServers(storage?: StorageLike): KnownServer[] {
  const target = storage ?? browserStorage();
  if (!target) return [];
  try {
    const raw = target.getItem(SERVERS_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as StoredList;
    if (!Array.isArray(parsed.servers)) return [];
    return parsed.servers.filter(isServer).slice(0, MAX_SERVERS);
  } catch {
    return [];
  }
}

export function saveServers(servers: KnownServer[], storage?: StorageLike): void {
  const target = storage ?? browserStorage();
  if (!target) return;
  try {
    const value: StoredList = { version: 1, servers: servers.slice(0, MAX_SERVERS) };
    target.setItem(SERVERS_KEY, JSON.stringify(value));
  } catch {
    // Private mode or quota: the pairing still works for this page load.
  }
}

/** Insert or replace by public key; most recent first. */
export function upsertServer(server: KnownServer, storage?: StorageLike): KnownServer[] {
  const next = loadServers(storage).filter((item) => item.pk !== server.pk);
  next.unshift(server);
  const trimmed = next.slice(0, MAX_SERVERS);
  saveServers(trimmed, storage);
  return trimmed;
}

export function removeServer(pk: string, storage?: StorageLike): KnownServer[] {
  const next = loadServers(storage).filter((item) => item.pk !== pk);
  saveServers(next, storage);
  return next;
}

/** Move the pre-multi-server pairing into the list on first load. */
export function migrateLegacy(pairing: LegacyPairing, storage?: StorageLike): KnownServer[] {
  const current = loadServers(storage);
  if (current.length > 0) return current;
  if (!pairing.deviceId || !pairing.serverPublicKey || pairing.serverPublicKey.length !== 32) {
    return current;
  }
  const { host, port } = splitHostPort(pairing.host);
  if (!host) return current;
  const entry: KnownServer = {
    pk: toBase64Url(pairing.serverPublicKey),
    fp: shortFingerprint(pairing.serverPublicKey),
    name: "已配对的电脑",
    host,
    port,
    deviceId: pairing.deviceId,
    lastOk: Date.now(),
  };
  saveServers([entry], storage);
  return [entry];
}

export function splitHostPort(value: string): { host: string; port: number } {
  const text = value.trim();
  if (!text) return { host: "", port: DEFAULT_PORT };
  const withoutScheme = text.replace(/^[a-z][a-z0-9+.-]*:\/\//i, "").split("/")[0];
  if (withoutScheme.startsWith("[")) {
    const end = withoutScheme.indexOf("]");
    if (end > 0) {
      const host = withoutScheme.slice(1, end);
      const rest = withoutScheme.slice(end + 1);
      const port = rest.startsWith(":") ? Number(rest.slice(1)) : DEFAULT_PORT;
      return { host, port: validPort(port) };
    }
  }
  const colon = withoutScheme.lastIndexOf(":");
  if (colon > 0) {
    const tail = withoutScheme.slice(colon + 1);
    if (/^\d+$/.test(tail)) {
      const port = Number(tail);
      if (validPort(port) === port) {
        return { host: withoutScheme.slice(0, colon), port };
      }
    }
  }
  return { host: withoutScheme, port: DEFAULT_PORT };
}

/** `host:port`, with brackets around IPv6 literals. */
export function formatAddress(host: string, port: number): string {
  const value = host.trim().replace(/^\[|\]$/g, "");
  return `${value.includes(":") ? `[${value}]` : value}:${port}`;
}

export function sameAddress(host: string, port: number, other: { host: string; port: number }): boolean {
  return host === other.host && port === other.port;
}

function validPort(port: number): number {
  return Number.isInteger(port) && port > 0 && port <= 65535 ? port : DEFAULT_PORT;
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
    typeof item.deviceId === "string" &&
    item.deviceId.length > 0 &&
    typeof item.lastOk === "number"
  );
}