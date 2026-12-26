/**
 * Browser-side WebRTC media receiver.
 *
 * The host sends media only (video H.264 / audio Opus); signaling runs as
 * `rtc_offer` / `rtc_answer` messages on the existing Noise-encrypted control
 * lane. No STUN/TURN servers are configured: LAN host candidates only.
 */

import {
  MIC_INSECURE_MESSAGE,
  MIC_UNSUPPORTED_MESSAGE,
  describeMicCaptureError,
  rememberMicPermission,
  type MicPermission,
} from "./micSession";

export interface RtcOfferOptions {
  max_fps?: number;
  max_width?: number;
  max_height?: number;
  max_bitrate_kbps?: number;
}

export interface RtcSignaling {
  requestRtc(offerSdp: string, options?: RtcOfferOptions): Promise<string>;
  stopRtc(requestId?: string): void;
  reportMicPermission?(state: MicPermission): void;
  releaseMic?(requestId?: string): void;
}

export type RtcPhase = "idle" | "starting" | "connecting" | "playing" | "failed" | "closed";

export interface RtcVideoStats {
  width: number;
  height: number;
  fps: number;
  bitrateKbps: number;
  framesDecoded: number;
  framesDropped: number;
  packetsLost: number;
  jitterMs: number;
}

export interface RtcControllerCallbacks {
  onPhase?: (phase: RtcPhase, detail?: string) => void;
  onVideoTrack?: (track: MediaStreamTrack) => void;
  onAudioTrack?: (track: MediaStreamTrack) => void;
  onStats?: (stats: RtcVideoStats) => void;
  onStopped?: (reason: string) => void;
  onFailure?: (code: string, message: string) => void;
}

export interface RtcTransceiverLike {
  setCodecPreferences?(codecs: unknown[]): void;
  direction?: string;
  stop?(): void;
}

export interface RtcMediaTrackLike {
  kind?: string;
  stop(): void;
}

export interface RtcMediaStreamLike {
  getTracks(): RtcMediaTrackLike[];
  getAudioTracks?(): RtcMediaTrackLike[];
}

export interface RtcMediaDevicesLike {
  getUserMedia(constraints: Record<string, unknown>): Promise<RtcMediaStreamLike>;
}

export interface RtcPeerLike {
  addTransceiver(
    kindOrTrack: "video" | "audio" | RtcMediaTrackLike,
    init?: { direction?: string },
  ): RtcTransceiverLike;
  createOffer(): Promise<{ sdp?: string | null }>;
  setLocalDescription(description: { type: "offer"; sdp: string }): Promise<void>;
  setRemoteDescription(description: { type: "answer"; sdp: string }): Promise<void>;
  close(): void;
  oniceconnectionstatechange: (() => void) | null;
  ontrack: ((event: { track: MediaStreamTrack }) => void) | null;
  onicegatheringstatechange?: (() => void) | null;
  readonly iceGatheringState: string;
  readonly iceConnectionState: string;
  readonly localDescription: { sdp?: string | null } | null;
  getStats?: () => Promise<Map<string, Record<string, unknown>>>;
}

export type RtcPeerFactory = (config: { iceServers: [] }) => RtcPeerLike;

export interface RtcStartRequest {
  video: boolean;
  audio?: boolean;
  mic?: boolean;
  options?: RtcOfferOptions;
}

interface MicCapture {
  stream: RtcMediaStreamLike;
  track: RtcMediaTrackLike;
}

/** ICE gathering wait budget; the host is ICE-lite so a short wait is enough. */
export const ICE_GATHER_TIMEOUT_MS = 2_000;
/** Upper bound from answer acceptance to first media frame. */
export const CONNECT_TIMEOUT_MS = 2_000;

/** Put H.264 first for video and Opus first for audio, preserving the rest. */
export function sortViewerCodecs<T extends { mimeType: string; sdpFmtpLine?: string }>(
  codecs: T[],
  kind: "video" | "audio",
): T[] {
  const preferred = kind === "video" ? "video/h264" : "audio/opus";
  const rank = (codec: T): number => {
    const mime = codec.mimeType.toLowerCase();
    const primary = mime.includes(preferred) ? 0 : 1;
    let sub = 0;
    if (kind === "video" && primary === 0) {
      // Prefer packetization-mode=1 and a baseline/constrained-baseline
      // profile-level-id, matching the host encoder's SPS.
      const fmtp = (codec.sdpFmtpLine ?? "").toLowerCase();
      const mode = /packetization-mode=(\d+)/.exec(fmtp)?.[1];
      const profile = /profile-level-id=([0-9a-f]+)/.exec(fmtp)?.[1] ?? "";
      const modeRank = mode === "1" ? 0 : 1;
      const profileRank = profile.startsWith("42") ? 0 : 1;
      sub = modeRank * 10 + profileRank;
    }
    return primary * 100 + sub;
  };
  return [...codecs].sort((left, right) => rank(left) - rank(right));
}

/** Apply codec preferences when the browser exposes them; ignore failures. */
export function applyCodecPreferences(
  transceiver: RtcTransceiverLike,
  kind: "video" | "audio",
  direction: "send" | "recv" = "recv",
): void {
  if (!transceiver.setCodecPreferences) return;
  try {
    const globals = globalThis as unknown as {
      RTCRtpSender?: { getCapabilities?: (k: string) => { codecs?: unknown[] } | null };
      RTCRtpReceiver?: { getCapabilities?: (k: string) => { codecs?: unknown[] } | null };
    };
    const senderCapabilities = (media: string) =>
      globals.RTCRtpSender?.getCapabilities?.(media);
    const receiverCapabilities = (media: string) =>
      globals.RTCRtpReceiver?.getCapabilities?.(media);
    const capabilities =
      kind === "video"
        ? senderCapabilities("video")
        : direction === "send"
          ? senderCapabilities("audio") ?? receiverCapabilities("audio")
          : receiverCapabilities("audio");
    const codecs = capabilities?.codecs ?? [];
    if (!codecs.length) return;
    const sorted = sortViewerCodecs(
      codecs as Array<{ mimeType: string; sdpFmtpLine?: string }>,
      kind,
    );
    transceiver.setCodecPreferences(sorted);
  } catch {
    // Safari/iOS can throw InvalidModificationError; browser defaults still
    // negotiate H.264/Opus from the host's sendonly answer.
  }
}

export function supportsRtc(): boolean {
  return (
    typeof globalThis !== "undefined" &&
    typeof (globalThis as unknown as { RTCPeerConnection?: unknown }).RTCPeerConnection === "function"
  );
}

interface StatsSample {
  at: number;
  bytesReceived: number;
  framesDecoded: number;
}

export function statsFromReport(
  report: Map<string, Record<string, unknown>>,
  previous: StatsSample | null,
  now: number,
): { stats: RtcVideoStats; sample: StatsSample } | null {
  let selected: Record<string, unknown> | null = null;
  for (const entry of report.values()) {
    if (entry.type !== "inbound-rtp") continue;
    const kind = entry.kind ?? entry.mediaType;
    if (kind !== "video") continue;
    // Prefer the entry with decoded frames when multiple streams exist.
    if (!selected || Number(entry.framesDecoded ?? 0) > Number(selected.framesDecoded ?? 0)) {
      selected = entry;
    }
  }
  if (!selected) return null;

  const bytesReceived = Number(selected.bytesReceived ?? 0);
  const framesDecoded = Number(selected.framesDecoded ?? 0);
  const sample: StatsSample = { at: now, bytesReceived, framesDecoded };
  let bitrateKbps = 0;
  let fps = Number(selected.framesPerSecond ?? 0);
  if (previous && now > previous.at) {
    const seconds = (now - previous.at) / 1000;
    if (seconds > 0) {
      bitrateKbps = Math.max(
        0,
        Math.round(((bytesReceived - previous.bytesReceived) * 8) / seconds / 1000),
      );
      if (framesDecoded >= previous.framesDecoded) {
        fps = Math.round((framesDecoded - previous.framesDecoded) / seconds);
      }
    }
  }
  if (!Number.isFinite(fps) || fps < 0) fps = 0;

  return {
    stats: {
      width: Number(selected.frameWidth ?? 0),
      height: Number(selected.frameHeight ?? 0),
      fps,
      bitrateKbps,
      framesDecoded,
      framesDropped: Number(selected.framesDropped ?? 0),
      packetsLost: Number(selected.packetsLost ?? 0),
      jitterMs: Math.round(Number(selected.jitter ?? 0) * 1000),
    },
    sample,
  };
}

export interface RtcControllerOptions {
  createPeer?: RtcPeerFactory;
  mediaDevices?: RtcMediaDevicesLike;
  isSecureContext?: () => boolean;
}

export class RtcController {
  private peer: RtcPeerLike | null = null;
  private signaling: RtcSignaling | null = null;
  private phase: RtcPhase = "idle";
  private epoch = 0;
  private requestSeq = 0;
  private pendingCancel: (() => void) | null = null;
  private wantVideo = false;
  private wantAudio = false;
  private wantMic = false;
  private videoTrack: MediaStreamTrack | null = null;
  private audioTrack: MediaStreamTrack | null = null;
  private micStream: RtcMediaStreamLike | null = null;
  private micTrack: RtcMediaTrackLike | null = null;
  private statsTimer: ReturnType<typeof setInterval> | null = null;
  private connectTimer: ReturnType<typeof setTimeout> | null = null;
  private disconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private previousSample: StatsSample | null = null;
  private activeOptions: RtcOfferOptions | undefined;
  /** True once the host has accepted an offer and may hold a media session. */
  private hostSession = false;
  private readonly createPeer: RtcPeerFactory;
  private readonly hasPeerFactory: boolean;
  private readonly mediaDevices: RtcMediaDevicesLike | undefined;
  private readonly isSecureContext: (() => boolean) | undefined;

  constructor(
    private callbacks: RtcControllerCallbacks = {},
    options: RtcControllerOptions = {},
  ) {
    this.hasPeerFactory = Boolean(options.createPeer);
    this.createPeer =
      options.createPeer ??
      ((config) => new RTCPeerConnection(config) as unknown as RtcPeerLike);
    this.mediaDevices = options.mediaDevices;
    this.isSecureContext = options.isSecureContext;
  }

  get currentPhase(): RtcPhase {
    return this.phase;
  }

  get hasVideo(): boolean {
    return this.wantVideo;
  }

  get hasAudio(): boolean {
    return this.wantAudio;
  }

  get hasMic(): boolean {
    return this.wantMic;
  }

  get currentOptions(): RtcOfferOptions | undefined {
    return this.activeOptions;
  }

  /**
   * Start (or restart) the single RTC media session with the requested
   * tracks. Resolves once the remote answer is applied; connection/playback
   * progress and failures are reported through callbacks.
   */
  start(signaling: RtcSignaling, request: RtcStartRequest): Promise<void> {
    const video = request.video === true;
    const audio = request.audio === true;
    const mic = request.mic === true;
    if (!video && !audio && !mic) {
      this.cancelPending();
      ++this.requestSeq;
      this.stop(true);
      return Promise.resolve();
    }
    this.cancelPending();
    const requestId = ++this.requestSeq;
    const hadSession = this.hasActiveSession();
    if (!hadSession) {
      this.signaling = signaling;
      this.wantVideo = video;
      this.wantAudio = audio;
      this.wantMic = mic;
      this.activeOptions = request.options;
      this.setPhase("starting");
    }
    return this.runStart(
      requestId,
      hadSession,
      signaling,
      { video, audio, mic },
      request.options,
    );
  }

  private hasActiveSession(): boolean {
    return this.peer !== null || this.hostSession || this.micTrack !== null;
  }

  private cancelPending(): void {
    const cancel = this.pendingCancel;
    this.pendingCancel = null;
    cancel?.();
  }

  /**
   * Stage a new session while keeping any existing peer/session alive until
   * the host accepts the new offer. Microphone acquisition and offer rejection
   * therefore never tear down a running video/audio session.
   */
  private async runStart(
    requestId: number,
    hadSession: boolean,
    signaling: RtcSignaling,
    tracks: { video: boolean; audio: boolean; mic: boolean },
    options: RtcOfferOptions | undefined,
  ): Promise<void> {
    const { video, audio, mic } = tracks;
    const isCurrent = () => requestId === this.requestSeq;
    const reuseMicStream = mic && hadSession && this.wantMic ? this.micStream : null;
    const reuseMicTrack = mic && hadSession && this.wantMic ? this.micTrack : null;
    const reuseMic = reuseMicStream !== null && reuseMicTrack !== null;
    let pendingMic: MicCapture | null = null;
    let pendingMicOwned = false;
    let pendingPeer: RtcPeerLike | null = null;
    let cancelPending: (() => void) | null = null;
    const cleanupPending = () => {
      if (pendingPeer) {
        try {
          pendingPeer.close();
        } catch {
          // Already closed.
        }
        pendingPeer = null;
      }
      if (pendingMic) {
        if (pendingMicOwned) {
          stopCaptureTracks(pendingMic.stream, pendingMic.track);
        }
        pendingMic = null;
        pendingMicOwned = false;
      }
      if (cancelPending && this.pendingCancel === cancelPending) {
        this.pendingCancel = null;
      }
    };
    cancelPending = () => cleanupPending();
    const failStart = (cause: unknown, preserve: boolean): Error => {
      const error =
        cause instanceof Error
          ? cause
          : new Error(cause === undefined ? "start failed" : String(cause));
      if (preserve) {
        if (this.wantMic && !mic) {
          // The user asked to turn the phone microphone off, but the
          // replacement offer failed and the old session is being kept.
          // Never leave the old mic capturing/sending while the UI says off:
          // stop the local track (and keep video/audio if they were active),
          // or close a mic-only session that no longer has any tracks.
          if (this.wantVideo || this.wantAudio) {
            this.stopMicTracks();
            this.wantMic = false;
          } else {
            this.fail(this.epoch, errorCode(error) || "negotiation_failed", error.message);
          }
        }
        return error;
      }
      this.fail(this.epoch, errorCode(error) || "negotiation_failed", error.message);
      return error;
    };

    try {
      if (!this.hasPeerFactory && !supportsRtc()) {
        throw failStart(codedError("unsupported", "当前浏览器不支持 WebRTC"), hadSession);
      }
      if (mic && !reuseMic) {
        if (!this.resolveSecureContext()) {
          throw failStart(codedError("mic_insecure", MIC_INSECURE_MESSAGE), hadSession);
        }
        const devices = this.resolveMediaDevices();
        if (!devices || typeof devices.getUserMedia !== "function") {
          throw failStart(codedError("mic_unsupported", MIC_UNSUPPORTED_MESSAGE), hadSession);
        }
      }

      if (mic) {
        if (reuseMic && reuseMicStream && reuseMicTrack) {
          // Reuse the active session's capture; a video/audio-only change must
          // not prompt for a second microphone or briefly run two captures.
          pendingMic = { stream: reuseMicStream, track: reuseMicTrack };
          pendingMicOwned = false;
        } else {
          try {
            pendingMic = await this.acquireMicCapture(isCurrent);
          } catch (cause) {
            if (!isCurrent()) return;
            throw failStart(cause, hadSession);
          }
          if (!isCurrent()) {
            cleanupPending();
            return;
          }
          if (!pendingMic) return;
          pendingMicOwned = true;
        }
        this.pendingCancel = cancelPending;
      }

      let peer: RtcPeerLike;
      try {
        peer = this.createPeer({ iceServers: [] });
      } catch (cause) {
        throw failStart(
          codedError("unsupported", cause instanceof Error ? cause.message : String(cause)),
          hadSession,
        );
      }
      pendingPeer = peer;
      if (this.pendingCancel === null) this.pendingCancel = cancelPending;
      const targetEpoch = this.epoch + 1;

      try {
        if (video) {
          const transceiver = peer.addTransceiver("video", { direction: "recvonly" });
          applyCodecPreferences(transceiver, "video");
        }
        if (audio) {
          const transceiver = peer.addTransceiver("audio", { direction: "recvonly" });
          applyCodecPreferences(transceiver, "audio");
        }
        if (mic) {
          if (!pendingMic) throw new Error("microphone track is missing");
          const transceiver = peer.addTransceiver(pendingMic.track, { direction: "sendonly" });
          applyCodecPreferences(transceiver, "audio", "send");
        }
      } catch (cause) {
        throw failStart(cause, hadSession);
      }

      peer.ontrack = (event) => {
        if (targetEpoch !== this.epoch) return;
        const track = event.track;
        if (track.kind === "video") {
          this.videoTrack = track;
          this.callbacks.onVideoTrack?.(track);
          if (this.isIceConnected(peer)) this.setPhase("playing");
        } else if (track.kind === "audio") {
          this.audioTrack = track;
          this.callbacks.onAudioTrack?.(track);
          if (this.isIceConnected(peer)) this.setPhase("playing");
        }
      };
      peer.oniceconnectionstatechange = () => {
        if (targetEpoch !== this.epoch) return;
        this.onIceState(peer.iceConnectionState);
      };

      let offerSdp: string;
      try {
        const offer = await peer.createOffer();
        if (!isCurrent()) {
          cleanupPending();
          return;
        }
        const initialSdp = offer.sdp;
        if (!initialSdp) throw new Error("createOffer returned no SDP");
        await peer.setLocalDescription({ type: "offer", sdp: initialSdp });
        if (!isCurrent()) {
          cleanupPending();
          return;
        }
        offerSdp = await waitForIceGathering(peer, ICE_GATHER_TIMEOUT_MS);
        if (!isCurrent()) {
          cleanupPending();
          return;
        }
      } catch (cause) {
        if (!isCurrent()) {
          cleanupPending();
          return;
        }
        throw failStart(cause, hadSession);
      }

      if (!hadSession) this.setPhase("connecting");
      let answerSdp: string;
      try {
        answerSdp = await signaling.requestRtc(offerSdp, options);
      } catch (cause) {
        if (!isCurrent()) {
          cleanupPending();
          return;
        }
        throw failStart(cause, hadSession);
      }
      if (!isCurrent()) {
        cleanupPending();
        return;
      }

      // Commit only after the host accepted the new offer. `cleanupPeer`
      // closes the old peer and stops its mic track; the pending mic capture
      // is separate and transferred below (or detached first when it is the
      // reused track from the old session).
      try {
        if (!pendingMicOwned && pendingMic) {
          this.micStream = null;
          this.micTrack = null;
        }
        this.cleanupPeer();
        this.epoch = targetEpoch;
        this.peer = peer;
        this.signaling = signaling;
        this.wantVideo = video;
        this.wantAudio = audio;
        this.wantMic = mic;
        this.activeOptions = options;
        this.micStream = pendingMic?.stream ?? null;
        this.micTrack = pendingMic?.track ?? null;
        pendingMic = null;
        pendingMicOwned = false;
        pendingPeer = null;
        if (cancelPending && this.pendingCancel === cancelPending) {
          this.pendingCancel = null;
        }
        this.hostSession = true;
        if (hadSession) this.setPhase("connecting");
        await peer.setRemoteDescription({ type: "answer", sdp: answerSdp });
        if (!isCurrent() || this.epoch !== targetEpoch) return;
        this.connectTimer = setTimeout(() => {
          if (targetEpoch !== this.epoch) return;
          if (this.phase !== "playing") {
            this.fail(targetEpoch, "timeout", "连接超时，当前网络可能无法建立 WebRTC 通道");
          }
        }, CONNECT_TIMEOUT_MS);
        this.startStats(targetEpoch, peer);
      } catch (cause) {
        if (!isCurrent() || this.epoch !== targetEpoch) return;
        throw failStart(cause, false);
      }
    } catch (error) {
      cleanupPending();
      throw error;
    }
  }

  private isIceConnected(peer: RtcPeerLike): boolean {
    return peer.iceConnectionState === "connected" || peer.iceConnectionState === "completed";
  }

  private onIceState(state: string): void {
    if (this.disconnectTimer) {
      clearTimeout(this.disconnectTimer);
      this.disconnectTimer = null;
    }
    if (state === "connected" || state === "completed") {
      if (this.connectTimer) {
        clearTimeout(this.connectTimer);
        this.connectTimer = null;
      }
      if (this.videoTrack || this.audioTrack || this.wantMic) {
        this.setPhase("playing");
      }
    } else if (state === "failed") {
      this.fail(this.epoch, "ice_failed", "WebRTC 连接失败，当前网络可能阻断了 UDP");
    } else if (state === "disconnected") {
      const epoch = this.epoch;
      this.disconnectTimer = setTimeout(() => {
        if (epoch !== this.epoch) return;
        if (this.peer && this.peer.iceConnectionState === "disconnected") {
          this.fail(epoch, "ice_failed", "WebRTC 连接中断");
        }
      }, 3_000);
    }
  }

  private startStats(epoch: number, peer: RtcPeerLike): void {
    if (this.statsTimer) clearInterval(this.statsTimer);
    if (!peer.getStats) return;
    const tick = async () => {
      if (epoch !== this.epoch || !this.peer) return;
      try {
        const report = await peer.getStats!();
        if (epoch !== this.epoch) return;
        const parsed = statsFromReport(report, this.previousSample, Date.now());
        if (parsed) {
          this.previousSample = parsed.sample;
          this.callbacks.onStats?.(parsed.stats);
        }
      } catch {
        // getStats is best-effort; playback continues without HUD numbers.
      }
    };
    this.statsTimer = setInterval(() => void tick(), 1_000);
  }

  private setPhase(phase: RtcPhase, detail?: string): void {
    this.phase = phase;
    this.callbacks.onPhase?.(phase, detail);
  }

  private resolveMediaDevices(): RtcMediaDevicesLike | undefined {
    if (this.mediaDevices) return this.mediaDevices;
    if (typeof navigator === "undefined") return undefined;
    return (navigator as unknown as { mediaDevices?: RtcMediaDevicesLike }).mediaDevices;
  }

  private resolveSecureContext(): boolean {
    if (this.isSecureContext) return this.isSecureContext();
    if (typeof window === "undefined") return true;
    return window.isSecureContext !== false;
  }

  private async acquireMicCapture(
    isCurrent: () => boolean,
  ): Promise<MicCapture | null> {
    const devices = this.resolveMediaDevices();
    if (!devices || typeof devices.getUserMedia !== "function") {
      throw codedError("mic_unsupported", MIC_UNSUPPORTED_MESSAGE);
    }
    let stream: RtcMediaStreamLike;
    try {
      stream = await devices.getUserMedia({
        audio: {
          echoCancellation: true,
          noiseSuppression: true,
          autoGainControl: true,
          channelCount: 1,
        },
      });
    } catch (cause) {
      if (!isCurrent()) return null;
      const mapped = describeMicCaptureError(cause);
      if (mapped.code === "mic_permission") {
        rememberMicPermission("denied");
        this.signaling?.reportMicPermission?.("denied");
      }
      throw codedError(mapped.code, mapped.message);
    }
    if (!isCurrent()) {
      stopStreamTracks(stream);
      return null;
    }
    // A successful capture proves the browser permission is granted; report
    // it immediately (also refreshes the iOS localStorage fallback).
    rememberMicPermission("granted");
    this.signaling?.reportMicPermission?.("granted");
    const audioTracks =
      typeof stream.getAudioTracks === "function" ? stream.getAudioTracks() : [];
    const allTracks = stream.getTracks();
    const track =
      audioTracks[0] ??
      allTracks.find((candidate) => candidate.kind === "audio") ??
      allTracks[0];
    if (!track) {
      stopStreamTracks(stream);
      throw codedError("mic_no_device", "没有找到麦克风，请确认手机已连接麦克风");
    }
    return { stream, track };
  }

  /**
   * Immediately release the local microphone capture (preemption/off). The
   * system recording indicator goes dark without waiting for renegotiation.
   */
  dropMicCapture(): void {
    this.stopMicTracks();
    this.wantMic = false;
  }

  /** Stop the local microphone capture; the sender must not keep it live. */
  private stopMicTracks(): void {
    const stream = this.micStream;
    const track = this.micTrack;
    this.micStream = null;
    this.micTrack = null;
    stopCaptureTracks(stream, track);
  }

  private cleanupPeer(): void {
    if (this.statsTimer) {
      clearInterval(this.statsTimer);
      this.statsTimer = null;
    }
    if (this.connectTimer) {
      clearTimeout(this.connectTimer);
      this.connectTimer = null;
    }
    if (this.disconnectTimer) {
      clearTimeout(this.disconnectTimer);
      this.disconnectTimer = null;
    }
    this.previousSample = null;
    this.videoTrack = null;
    this.audioTrack = null;
    this.stopMicTracks();
    if (this.peer) {
      try {
        this.peer.close();
      } catch {
        // Already closed.
      }
      this.peer = null;
    }
  }

  private fail(epoch: number, code: string, message: string): Error {
    if (epoch !== this.epoch) {
      return new Error(message);
    }
    if (this.hostSession) {
      this.hostSession = false;
      try {
        this.signaling?.stopRtc();
      } catch {
        // Control lane may already be closed.
      }
    }
    this.cleanupPeer();
    this.setPhase("failed", message);
    this.callbacks.onFailure?.(code, message);
    return new Error(message);
  }

  /** Stop the session and tell the host to release the media session. */
  stop(notifyHost = true): void {
    this.cancelPending();
    ++this.requestSeq;
    const hadSession =
      this.hostSession ||
      this.peer !== null ||
      this.micTrack !== null ||
      this.wantMic ||
      this.phase === "starting" ||
      this.phase === "connecting" ||
      this.phase === "playing";
    const hadMic = this.micTrack !== null || this.wantMic;
    this.hostSession = false;
    this.epoch += 1;
    this.cleanupPeer();
    this.wantVideo = false;
    this.wantAudio = false;
    this.wantMic = false;
    if (notifyHost && hadSession) {
      try {
        if (hadMic) this.signaling?.releaseMic?.();
        this.signaling?.stopRtc();
      } catch {
        // Control lane may already be closed.
      }
    }
    this.signaling = null;
    if (hadSession || this.phase !== "idle") this.setPhase("closed");
  }

  /** The PC pushed `rtc_stop` (sharing stopped, revoked, superseded). */
  handleHostStop(reason: string): void {
    if (this.phase === "idle" || this.phase === "closed") return;
    this.cancelPending();
    ++this.requestSeq;
    this.hostSession = false;
    this.epoch += 1;
    this.cleanupPeer();
    this.wantVideo = false;
    this.wantAudio = false;
    this.wantMic = false;
    this.signaling = null;
    this.setPhase("closed", reason);
    this.callbacks.onStopped?.(reason);
  }

  /** Detach after the control lane dropped without sending rtc_stop. */
  abort(): void {
    if (this.phase === "idle" && !this.peer) return;
    this.cancelPending();
    ++this.requestSeq;
    this.hostSession = false;
    this.epoch += 1;
    this.cleanupPeer();
    this.wantVideo = false;
    this.wantAudio = false;
    this.wantMic = false;
    this.signaling = null;
    this.setPhase("closed");
  }
}

function codedError(code: string, message: string): Error & { code: string } {
  const error = new Error(message) as Error & { code: string };
  error.code = code;
  return error;
}

function errorCode(error: unknown): string {
  const code = (error as { code?: unknown } | null)?.code;
  return typeof code === "string" ? code : "";
}

function stopStreamTracks(stream: RtcMediaStreamLike): void {
  stopCaptureTracks(stream, null);
}

function stopCaptureTracks(
  stream: RtcMediaStreamLike | null,
  track: RtcMediaTrackLike | null,
): void {
  if (track) {
    try {
      track.stop();
    } catch {
      // Already stopped.
    }
  }
  if (stream) {
    for (const candidate of stream.getTracks()) {
      if (candidate === track) continue;
      try {
        candidate.stop();
      } catch {
        // Already stopped.
      }
    }
  }
}

async function waitForIceGathering(peer: RtcPeerLike, timeoutMs: number): Promise<string> {
  let sdp = peer.localDescription?.sdp ?? "";
  if (peer.iceGatheringState === "complete") return sdp;
  await new Promise<void>((resolve) => {
    let settled = false;
    const finish = () => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve();
    };
    const timer = setTimeout(finish, timeoutMs);
    const previous = peer.onicegatheringstatechange;
    peer.onicegatheringstatechange = () => {
      previous?.();
      if (peer.iceGatheringState === "complete") finish();
    };
    if (peer.iceGatheringState === "complete") finish();
  });
  sdp = peer.localDescription?.sdp ?? sdp;
  return sdp;
}
