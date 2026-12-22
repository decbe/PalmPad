/**
 * Ranking and auto-connect policy.
 *
 * The ranking is intentionally conservative: a PC whose key matches a saved
 * pairing always wins; an unpaired PC never auto-connects because first
 * pairing needs the PC-side SAS approval.
 */

import type { Address, DiscoverySource, FoundServer } from "./discovery";
import type { KnownServer } from "./servers";
import { RequestError } from "./client";
import { isIdentityMismatch } from "./reconnect";

export interface Candidate {
  pk: string;
  fp: string;
  name: string;
  addresses: Address[];
  paired: boolean;
  /** A live source saw it, or a probe reached the port. */
  reachable: boolean;
  inSubnet: boolean;
  rttMs: number | null;
  lastOk: number;
  sources: DiscoverySource[];
}

interface Group {
  pk: string;
  fp: string;
  name: string;
  addresses: Map<string, Address & { local: boolean }>;
  sources: Set<DiscoverySource>;
  rttMs: number | null;
  local: boolean;
  reachable: boolean;
  nameFromLiveSource: boolean;
}

export function rankTargets(
  found: FoundServer[],
  known: KnownServer[],
  pageHostname?: string,
  pageProtocol?: string,
): Candidate[] {
  const groups = new Map<string, Group>();
  for (const server of found) {
    const key = server.pk || `fp:${server.fp}`;
    const live = server.source !== "history" && server.source !== "manual";
    const entry = groups.get(key) ?? {
      pk: server.pk,
      fp: server.fp,
      name: server.name,
      addresses: new Map(),
      sources: new Set<DiscoverySource>(),
      rttMs: null,
      local: false,
      reachable: false,
      nameFromLiveSource: false,
    };
    if ((!entry.name || (!entry.nameFromLiveSource && live)) && server.name) {
      entry.name = server.name;
      entry.nameFromLiveSource = live || entry.nameFromLiveSource;
    }
    if (server.fp) entry.fp = server.fp;
    const addressKey = `${server.address.tls ? "https" : "http"}|${server.address.host}:${server.address.port}`;
    const previous = entry.addresses.get(addressKey);
    entry.addresses.set(addressKey, {
      host: server.address.host,
      port: server.address.port,
      ...(server.address.tls ? { tls: true } : {}),
      local: Boolean(server.local) || Boolean(previous?.local),
    });
    entry.sources.add(server.source);
    if (server.rttMs !== undefined && (entry.rttMs === null || server.rttMs < entry.rttMs)) {
      entry.rttMs = server.rttMs;
    }
    if (server.local) entry.local = true;
    if (live) entry.reachable = true;
    groups.set(key, entry);
  }

  const pageHttps = pageProtocol === "https:";
  const candidates: Candidate[] = [];
  for (const group of groups.values()) {
    const saved = known.find((server) =>
      group.pk ? server.pk === group.pk : server.fp === group.fp,
    );
    const addresses = [...group.addresses.values()].sort(
      (left, right) =>
        addressOrder(left, group.local, pageHostname, pageHttps) -
        addressOrder(right, group.local, pageHostname, pageHttps),
    );
    candidates.push({
      pk: group.pk,
      fp: group.fp,
      name: group.name || "PalmPad",
      addresses: addresses.map(({ host, port, tls }) => ({
        host,
        port,
        ...(tls ? { tls: true } : {}),
      })),
      paired: Boolean(saved),
      reachable: group.reachable,
      inSubnet:
        addresses.some((address) => address.local) ||
        addresses.some((address) => sameSubnet(address.host, pageHostname)),
      rttMs: group.rttMs,
      lastOk: saved?.lastOk ?? 0,
      sources: [...group.sources].sort(),
    });
  }

  candidates.sort((left, right) => {
    const tier = (candidate: Candidate): number => {
      if (candidate.paired && candidate.reachable) return 0;
      if (candidate.paired) return 1;
      if (candidate.reachable && candidate.inSubnet) return 2;
      if (candidate.reachable) return 3;
      return 4;
    };
    return (
      tier(left) - tier(right) ||
      right.lastOk - left.lastOk ||
      (left.rttMs ?? Number.MAX_SAFE_INTEGER) - (right.rttMs ?? Number.MAX_SAFE_INTEGER) ||
      left.name.localeCompare(right.name)
    );
  });
  return candidates;
}

/**
 * Exactly one paired candidate is safe to connect without asking. If several
 * are present the user picks; if none are present a remembered address may be
 * retried once (a stale address fails harmlessly and discovery corrects it).
 */
export function pickAutoTarget(candidates: Candidate[]): Candidate | null {
  const presentPaired = candidates.filter((candidate) => candidate.paired && candidate.reachable);
  if (presentPaired.length === 1) return presentPaired[0];
  if (presentPaired.length > 1) return null;
  const paired = candidates.filter((candidate) => candidate.paired);
  return paired.length === 1 ? paired[0] : null;
}

export function candidateFromKnown(server: KnownServer): Candidate {
  return {
    pk: server.pk,
    fp: server.fp,
    name: server.name,
    addresses: [
      {
        host: server.host,
        port: server.port,
        ...(server.tls ? { tls: true } : {}),
      },
    ],
    paired: true,
    reachable: false,
    inSubnet: false,
    rttMs: null,
    lastOk: server.lastOk,
    sources: ["history"],
  };
}

export class AttemptAbortedError extends Error {
  constructor(message = "connection aborted") {
    super(message);
    this.name = "AttemptAbortedError";
  }
}

/**
 * Try addresses in order; the caller supplies a per-attempt timeout.
 *
 * `stopOn` lets the caller stop walking a multi-address candidate: a wrong
 * identity means "try the next address", while a rejected pairing means every
 * other address would just ask the PC again. `superseded` is checked before
 * each address and after each connect: an aborted/newer attempt must neither
 * start another address nor return a stale result.
 */
export async function tryAddresses<T>(
  addresses: Address[],
  connect: (address: Address) => Promise<T>,
  options: {
    stopOn?: (error: unknown) => boolean;
    superseded?: () => boolean;
  } = {},
): Promise<T> {
  let lastError: unknown;
  for (const address of addresses) {
    if (options.superseded?.()) {
      throw lastError instanceof Error ? lastError : new AttemptAbortedError();
    }
    try {
      const result = await connect(address);
      if (options.superseded?.()) throw new AttemptAbortedError();
      return result;
    } catch (error) {
      lastError = error;
      if (options.superseded?.() || options.stopOn?.(error)) throw error;
    }
  }
  throw lastError instanceof Error ? lastError : new Error("没有可连接地址");
}

export interface AttemptAddressOptions<C, R> {
  /** Attempt token captured when this connect began. */
  attempt: number;
  /** Live attempt token; a different value means this attempt was aborted. */
  currentAttempt: () => number;
  createClient: () => C;
  /** Install shared state (host/TLS) for the address about to be tried. */
  prepare?: (address: Address, client: C) => void;
  /** Store the new client in the shared slot. */
  installClient: (client: C | null) => void;
  connect: (address: Address, client: C) => Promise<R>;
  /** Close a client created by this attempt (never another attempt's). */
  close: (client: C) => void;
  /** Additional reason (besides supersession) to stop walking addresses. */
  stopOn?: (error: unknown) => boolean;
}

/**
 * Walk one connect attempt across addresses while guarding against abort or a
 * newer attempt taking over. A stale attempt throws before touching any
 * shared state (preparing, installing or closing a client), stops the address
 * walk as soon as it is superseded, and never returns a stale result.
 */
export async function attemptAddresses<C, R>(
  addresses: Address[],
  options: AttemptAddressOptions<C, R>,
): Promise<R> {
  const superseded = () => options.attempt !== options.currentAttempt();
  const closeQuietly = (client: C) => {
    try {
      options.close(client);
    } catch {
      // Transport already closed.
    }
  };
  if (superseded()) throw new AttemptAbortedError();
  let owned: C | null = null;
  const result = await tryAddresses(
    addresses,
    async (address) => {
      if (superseded()) throw new AttemptAbortedError();
      if (owned) {
        closeQuietly(owned);
        owned = null;
      }
      const current = options.createClient();
      owned = current;
      try {
        options.prepare?.(address, current);
        if (superseded()) throw new AttemptAbortedError();
        options.installClient(current);
        const connected = await options.connect(address, current);
        if (superseded()) throw new AttemptAbortedError();
        return connected;
      } catch (failure) {
        closeQuietly(current);
        if (owned === current) owned = null;
        throw failure;
      }
    },
    {
      superseded,
      stopOn: (error) => superseded() || Boolean(options.stopOn?.(error)),
    },
  );
  if (superseded()) throw new AttemptAbortedError();
  return result;
}

/** `ms <= 0` means "no timeout" (first pairing waits for PC approval). */
export function withTimeout<T>(
  promise: Promise<T>,
  ms: number,
  onTimeout?: () => void,
): Promise<T> {
  if (ms <= 0) return promise;
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      onTimeout?.();
      reject(new Error(`连接超时（${ms}ms）`));
    }, ms);
    promise.then(
      (value) => {
        clearTimeout(timer);
        resolve(value);
      },
      (error) => {
        clearTimeout(timer);
        reject(error);
      },
    );
  });
}

export function sameSubnet(host: string, other?: string): boolean {
  const left = ipv4(host);
  const right = other ? ipv4(other) : null;
  if (!left || !right) return false;
  return left[0] === right[0] && left[1] === right[1] && left[2] === right[2];
}

function ipv4(host: string): number[] | null {
  const parts = host.split(".");
  if (parts.length !== 4) return null;
  const numbers = parts.map(Number);
  return numbers.every((part) => Number.isInteger(part) && part >= 0 && part <= 255)
    ? numbers
    : null;
}

function addressOrder(
  address: Address & { local: boolean },
  anyLocal: boolean,
  pageHostname?: string,
  pageHttps = false,
): number {
  let order: number;
  const local = address.local || sameSubnet(address.host, pageHostname);
  if (anyLocal && !local) order = 1;
  else if (local) order = 0;
  else {
    const ip = ipv4(address.host);
    if (!ip) order = 3;
    else if (ip[0] === 127) order = 5;
    else if (ip[0] === 169 && ip[1] === 254) order = 4;
    else if (
      ip[0] === 10 ||
      (ip[0] === 172 && ip[1] >= 16 && ip[1] <= 31) ||
      (ip[0] === 192 && ip[1] === 168) ||
      (ip[0] === 100 && ip[1] >= 64 && ip[1] <= 127)
    ) {
      order = 0;
    } else order = 2;
  }
  if (!pageHttps) return order;
  // An HTTPS page can only open wss; try TLS addresses before plain ones.
  return (address.tls === true ? 0 : 100) + order;
}

export const INVALID_TOKEN_MESSAGE =
  "二维码已过期或已被使用，请在电脑端刷新二维码后重新扫码";


export function describeConnectError(cause: unknown, isPaired: boolean): string {
  const text = cause instanceof Error ? cause.message : String(cause);
  if (cause instanceof RequestError) {
    switch (cause.code) {
      case "unknown_device":
        return "电脑已不再认识这台手机，请在电脑上刷新二维码后重新配对。";
      case "device_revoked":
        return "这台手机已被电脑移除，请重新扫码配对。";
      case "device_mismatch":
        return "手机与电脑保存的设备密钥不一致，请重新扫码配对。";
      case "pairing_rejected":
        return "电脑拒绝了这次配对。";
      case "invalid_token":
        return INVALID_TOKEN_MESSAGE;
      case "identity_mismatch":
        return isPaired
          ? "电脑身份与本地记录不一致，为安全起见已停止连接。"
          : "该地址上的电脑与发现信息不一致，已跳过。";
      default:
        break;
    }
  }
  if (isIdentityMismatch(cause)) {
    return isPaired
      ? "电脑身份与本地记录不一致，为安全起见已停止连接。"
      : "该地址上的电脑与发现信息不一致，已跳过。";
  }
  if (/cannot open WebSocket|WebSocket error|connection closed/i.test(text)) {
    return "无法连接电脑：请确认电脑端 PalmPad 正在运行，且手机与电脑在同一网络。";
  }
  if (/超时|timed out/i.test(text)) {
    return "连接超时：请确认手机和电脑在同一 Wi-Fi，且电脑端防火墙允许该端口。";
  }
  if (/unknown device/i.test(text)) {
    return "电脑已不再认识这台手机，请在电脑上刷新二维码后重新配对。";
  }
  if (/protocol/i.test(text)) {
    return "电脑端协议版本不匹配，请更新 PalmPad 后重试。";
  }
  if (/mismatch/i.test(text)) {
    return "电脑身份与本地记录不一致，为安全起见已停止连接。";
  }
  return isPaired ? `连接失败：${text}` : `配对失败：${text}`;
}
