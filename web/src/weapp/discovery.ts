/**
 * LAN discovery for the mini program.
 *
 * mDNS is unavailable on iOS WeChat, so the UDP beacon (port 12001) is the
 * primary path. The QR/manual address remain the fallback when broadcast is
 * blocked by the router or the local-network permission is denied.
 */

import type { FoundServer } from "../lib/discovery";
import { formatAddress, DEFAULT_PORT } from "../lib/servers";
import type { WxLike } from "./wx";

export const DISCOVER_PORT = 12_001;
export const DISCOVER_REQUEST = "PALMPAD_DISCOVER/1";
const DISCOVER_PREFIX = "PALMPAD/1 ";

interface BeaconReply {
  v?: number;
  service?: string;
  name?: string;
  fp?: string;
  pk?: string;
  port?: number;
  protocol?: number;
}

/** Ask every PalmPad on the subnet to identify itself. */
export async function discover(wx: WxLike, timeoutMs = 2_500): Promise<FoundServer[]> {
  if (!wx.createUDPSocket) return [];
  let udp;
  try {
    udp = wx.createUDPSocket();
  } catch {
    return [];
  }

  const found = new Map<string, FoundServer>();
  udp.onMessage((result) => {
    const text = decode(result.message);
    if (!text.startsWith(DISCOVER_PREFIX)) return;
    const reply = parseReply(text.slice(DISCOVER_PREFIX.length));
    if (!reply) return;
    const host = normalizeHost(result.remoteInfo.address);
    if (!host) return;
    const port = validPort(reply.port) ?? DEFAULT_PORT;
    const pk = typeof reply.pk === "string" ? reply.pk : "";
    const fp = typeof reply.fp === "string" ? reply.fp : "";
    const key = pk || fp || `${host}:${port}`;
    found.set(key, {
      pk,
      fp,
      name: typeof reply.name === "string" && reply.name ? reply.name : "PalmPad",
      address: { host, port },
      source: "beacon",
      local: true,
    });
  });
  udp.onError(() => {
    // Broadcast can fail on a restricted network; the timeout still returns.
  });

  try {
    udp.bind();
    udp.send({
      address: "255.255.255.255",
      port: DISCOVER_PORT,
      message: DISCOVER_REQUEST,
      setBroadcast: true,
    });
    // Two attempts cover a lost first broadcast without a long wait.
    setTimeout(() => {
      try {
        udp.send({
          address: "255.255.255.255",
          port: DISCOVER_PORT,
          message: DISCOVER_REQUEST,
          setBroadcast: true,
        });
      } catch {
        // The socket may already be closed by the timeout.
      }
    }, 700);
    await delay(timeoutMs);
  } catch {
    // Fall through to an empty list.
  } finally {
    try {
      udp.close();
    } catch {
      // Already closed.
    }
  }
  return [...found.values()];
}

/** Probe a saved address via the public `/health` endpoint. */
export async function probeHealth(
  wx: WxLike,
  host: string,
  port: number,
): Promise<FoundServer | null> {
  if (!wx.request) return null;
  const url = `http://${formatAddress(host, port)}/health`;
  return new Promise((resolve) => {
    let settled = false;
    const finish = (value: FoundServer | null): void => {
      if (settled) return;
      settled = true;
      resolve(value);
    };
    const timer = setTimeout(() => finish(null), 3_000);
    try {
      wx.request?.({
        url,
        method: "GET",
        timeout: 3_000,
        success: (result) => {
          clearTimeout(timer);
          const body = result.data as Record<string, unknown> | null;
          if (!body || body.service !== "palmpad" || body.protocol !== 4) {
            finish(null);
            return;
          }
          const pk = typeof body.pk === "string" ? body.pk : "";
          const fp = typeof body.fp === "string" ? body.fp : "";
          const name = typeof body.name === "string" ? body.name : "PalmPad";
          const actualPort = validPort(Number(body.port)) ?? port;
          finish({
            pk,
            fp,
            name,
            address: { host, port: actualPort },
            source: "probe",
            local: true,
          });
        },
        fail: () => {
          clearTimeout(timer);
          finish(null);
        },
      });
    } catch {
      clearTimeout(timer);
      finish(null);
    }
  });
}

function parseReply(text: string): BeaconReply | null {
  try {
    const value = JSON.parse(text) as BeaconReply;
    if (!value || typeof value !== "object") return null;
    if (value.service !== "palmpad") return null;
    if (value.protocol !== 4) return null;
    return value;
  } catch {
    return null;
  }
}

function decode(message: ArrayBuffer | string): string {
  if (typeof message === "string") return message;
  try {
    return new TextDecoder().decode(new Uint8Array(message));
  } catch {
    return "";
  }
}

function normalizeHost(host: string): string {
  const value = host.trim();
  if (value.startsWith("::ffff:")) return value.slice("::ffff:".length);
  return value;
}

function validPort(port: number | undefined): number | null {
  return typeof port === "number" && Number.isInteger(port) && port > 0 && port <= 65535
    ? port
    : null;
}

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}
