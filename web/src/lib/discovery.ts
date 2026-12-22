/**
 * Discovery client.
 *
 * The native shell (Android) exposes mDNS browsing, a UDP beacon and a deep
 * scan over Tauri commands; a plain browser cannot do any of those. The PWA
 * path therefore probes the addresses it already knows: same-origin `/health`
 * gives the full identity, a cross-origin `no-cors` request only proves that
 * something is listening. That is still useful, and the Noise handshake that
 * follows is what actually authenticates the PC.
 */

import { formatAddress, type KnownServer } from "./servers";

export type DiscoverySource = "mdns" | "beacon" | "deep" | "probe" | "history" | "manual";

export interface Address {
  host: string;
  port: number;
  /** HTTPS/WSS target (saved TLS pairing). */
  tls?: boolean;
}

export interface FoundServer {
  pk: string;
  fp: string;
  name: string;
  address: Address;
  source: DiscoverySource;
  rttMs?: number;
  /** Announced on one of this device's subnets (native shell only). */
  local?: boolean;
}

export interface DiscoveryHandle {
  stop(): void;
  scan(mode: "broadcast" | "deep", ports: number[]): Promise<FoundServer[]>;
}

export interface NativeAnnouncement {
  name: string;
  fp: string;
  pk: string;
  host: string;
  port: number;
  source: string;
  rttMs?: number;
  local?: boolean;
}

export function isNative(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export async function startNativeDiscovery(
  onUpdate: (found: FoundServer[]) => void,
): Promise<DiscoveryHandle | null> {
  if (!isNative()) return null;
  try {
    const [{ invoke }, { listen }] = await Promise.all([
      import("@tauri-apps/api/core"),
      import("@tauri-apps/api/event"),
    ]);
    const unlisten = await listen<NativeAnnouncement[]>("palmpad:discovery", (event) => {
      onUpdate(event.payload.map(fromNative));
    });
    await invoke("discovery_start");
    const snapshot = await invoke<NativeAnnouncement[]>("discovery_snapshot");
    onUpdate(snapshot.map(fromNative));
    return {
      stop() {
        void unlisten();
        void invoke("discovery_stop").catch(() => undefined);
      },
      async scan(mode, ports) {
        const list = await invoke<NativeAnnouncement[]>("discovery_scan", { mode, ports });
        return list.map(fromNative);
      },
    };
  } catch (error) {
    console.warn("[palmpad] native discovery unavailable", error);
    return null;
  }
}

export function fromNative(item: NativeAnnouncement): FoundServer {
  return {
    pk: item.pk,
    fp: item.fp,
    name: item.name || "PalmPad",
    address: { host: item.host, port: item.port },
    source: normalizeSource(item.source),
    rttMs: item.rttMs,
    local: item.local,
  };
}

function normalizeSource(value: string): DiscoverySource {
  switch (value) {
    case "beacon":
    case "deep":
    case "probe":
    case "history":
    case "manual":
      return value;
    default:
      return "mdns";
  }
}

/**
 * Probe saved PCs. A browser cannot read another origin's `/health` without
 * CORS, so only the PC that served this page returns its identity; the rest
 * are reduced to "reachable" hints and are authenticated by Noise later.
 */
export async function probeKnown(
  servers: KnownServer[],
  timeoutMs = 500,
): Promise<FoundServer[]> {
  const pageProtocol =
    typeof location !== "undefined" ? location.protocol : "";
  const pageHttps = pageProtocol === "https:";
  const results = await Promise.all(
    servers.map(async (server): Promise<FoundServer | null> => {
      const serverTls = server.tls === true;
      const address: Address = {
        host: server.host,
        port: server.port,
        ...(serverTls ? { tls: true } : {}),
      };
      const sameOrigin =
        typeof location !== "undefined" &&
        location.host === formatAddress(server.host, server.port) &&
        pageHttps === serverTls;
      if (sameOrigin) {
        const health = await probeHealth(timeoutMs);
        if (!health) return null;
        return {
          pk: health.pk,
          fp: health.fp,
          name: health.name,
          address,
          source: "probe" as const,
          local: true,
        };
      }
      // An HTTPS page cannot probe an HTTP target: browsers block mixed
      // content before the request leaves. Skip instead of logging an error.
      if (pageHttps && !serverTls) return null;
      if (!(await reachable(address, timeoutMs))) return null;
      return {
        pk: server.pk,
        fp: server.fp,
        name: server.name,
        address,
        source: "probe" as const,
        local: false,
      };
    }),
  );
  return results.filter((item): item is FoundServer => item !== null);
}

async function probeHealth(
  timeoutMs: number,
): Promise<{ fp: string; pk: string; name: string } | null> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  try {
    const response = await fetch("/health", {
      signal: controller.signal,
      cache: "no-store",
    });
    if (!response.ok) return null;
    const value = (await response.json()) as Record<string, unknown>;
    if (value.service !== "palmpad" || typeof value.fp !== "string" || typeof value.pk !== "string") {
      return null;
    }
    return {
      fp: value.fp.toUpperCase(),
      pk: value.pk,
      name: typeof value.name === "string" ? value.name : "PalmPad",
    };
  } catch {
    return null;
  } finally {
    clearTimeout(timer);
  }
}

async function reachable(address: Address, timeoutMs: number): Promise<boolean> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  const scheme = address.tls === true ? "https" : "http";
  try {
    await fetch(`${scheme}://${formatAddress(address.host, address.port)}/health`, {
      mode: "no-cors",
      cache: "no-store",
      signal: controller.signal,
    });
    return true;
  } catch {
    return false;
  } finally {
    clearTimeout(timer);
  }
}

/** Union two result sets, keeping the best observation per address. */
export function mergeFound(...lists: FoundServer[][]): FoundServer[] {
  const merged = new Map<string, FoundServer>();
  for (const server of lists.flat()) {
    const scheme = server.address.tls === true ? "https" : "http";
    const key = `${server.pk}|${scheme}|${server.address.host}|${server.address.port}`;
    const current = merged.get(key);
    if (!current || score(server) < score(current)) merged.set(key, server);
  }
  return [...merged.values()];
}

function score(server: FoundServer): number {
  const rtt = server.rttMs ?? 10_000;
  return rtt - (server.local ? 5_000 : 0);
}