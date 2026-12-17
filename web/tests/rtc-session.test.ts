import { describe, expect, it, vi } from "vitest";

import {
  RtcController,
  applyCodecPreferences,
  sortViewerCodecs,
  statsFromReport,
  type RtcPeerLike,
  type RtcSignaling,
  type RtcTransceiverLike,
} from "../src/lib/rtcSession";

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

class FakeTrack {
  constructor(readonly kind: "video" | "audio") {}
}

class FakePeer implements RtcPeerLike {
  iceConnectionState = "new";
  iceGatheringState = "complete";
  localDescription: { sdp?: string | null } | null = null;
  oniceconnectionstatechange: (() => void) | null = null;
  ontrack: ((event: { track: MediaStreamTrack }) => void) | null = null;
  transceivers: Array<{ kind: string; direction?: string; codecs?: unknown[] }> = [];
  closed = false;
  offerSdp = "v=0 offer";
  answerSdp = "v=0 answer";

  addTransceiver(kind: "video" | "audio", init?: { direction?: string }): RtcTransceiverLike {
    const entry = { kind, direction: init?.direction, codecs: [] as unknown[] };
    this.transceivers.push(entry);
    return {
      direction: entry.direction,
      setCodecPreferences(codecs: unknown[]) {
        entry.codecs = codecs;
      },
    };
  }

  async createOffer() {
    return { sdp: this.offerSdp };
  }

  async setLocalDescription(description: { type: "offer"; sdp: string }) {
    this.localDescription = { sdp: description.sdp };
  }

  async setRemoteDescription(_description: { type: "answer"; sdp: string }) {}

  close() {
    this.closed = true;
    this.iceConnectionState = "closed";
  }

  setIce(state: string) {
    this.iceConnectionState = state;
    this.oniceconnectionstatechange?.();
  }

  emitTrack(kind: "video" | "audio") {
    this.ontrack?.({ track: new FakeTrack(kind) as unknown as MediaStreamTrack });
  }
}

function signaling(answer = "v=0 answer"): RtcSignaling & {
  requests: Array<{ sdp: string; options: unknown }>;
  stops: number;
} {
  return {
    requests: [],
    stops: 0,
    async requestRtc(sdp: string, options?: unknown) {
      this.requests.push({ sdp, options });
      return answer;
    },
    stopRtc() {
      this.stops += 1;
    },
  };
}

describe("rtcSession helpers", () => {
  it("sorts H.264 baseline packetization-mode=1 and Opus first", () => {
    const video = sortViewerCodecs(
      [
        { mimeType: "video/VP8" },
        { mimeType: "video/H264", sdpFmtpLine: "packetization-mode=0;profile-level-id=42001f" },
        { mimeType: "video/H264", sdpFmtpLine: "packetization-mode=1;profile-level-id=42c01f" },
      ],
      "video",
    );
    expect(video[0].sdpFmtpLine).toContain("packetization-mode=1");
    expect(video.map((c) => c.mimeType)).toEqual(["video/H264", "video/H264", "video/VP8"]);

    const audio = sortViewerCodecs(
      [
        { mimeType: "audio/PCMU" },
        { mimeType: "audio/opus" },
      ],
      "audio",
    );
    expect(audio[0].mimeType).toBe("audio/opus");
  });

  it("applies codec preferences when available and tolerates failures", () => {
    (globalThis as { RTCRtpReceiver?: unknown }).RTCRtpReceiver = {
      getCapabilities: () => ({
        codecs: [{ mimeType: "audio/PCMU" }, { mimeType: "audio/opus" }],
      }),
    };
    const seen: unknown[][] = [];
    applyCodecPreferences(
      { setCodecPreferences: (codecs) => seen.push(codecs) },
      "audio",
    );
    expect(seen[0][0]).toEqual({ mimeType: "audio/opus" });
    applyCodecPreferences(
      {
        setCodecPreferences: () => {
          throw new Error("boom");
        },
      },
      "audio",
    );
    delete (globalThis as { RTCRtpReceiver?: unknown }).RTCRtpReceiver;
  });

  it("derives video stats from two inbound-rtp reports", () => {
    const report = new Map<string, Record<string, unknown>>([
      [
        "v",
        {
          type: "inbound-rtp",
          kind: "video",
          bytesReceived: 100_000,
          framesDecoded: 60,
          frameWidth: 1280,
          frameHeight: 720,
          framesDropped: 1,
          packetsLost: 2,
          jitter: 0.01,
        },
      ],
    ]);
    const first = statsFromReport(report, null, 1000)!;
    expect(first.stats.width).toBe(1280);
    expect(first.stats.height).toBe(720);
    report.set("v", {
      type: "inbound-rtp",
      kind: "video",
      bytesReceived: 200_000,
      framesDecoded: 120,
      frameWidth: 1280,
      frameHeight: 720,
      framesDropped: 2,
      packetsLost: 3,
      jitter: 0.02,
    });
    const second = statsFromReport(report, first.sample, 2000)!;
    expect(second.stats.bitrateKbps).toBe(800);
    expect(second.stats.fps).toBe(60);
    expect(statsFromReport(new Map(), first.sample, 3000)).toBeNull();
  });
});

describe("RtcController", () => {
  it("negotiates video+audio over a signaling lane and reports tracks/stats", async () => {
    const peer = new FakePeer();
    const phases: string[] = [];
    const videos: unknown[] = [];
    const audios: unknown[] = [];
    const stats: unknown[] = [];
    const controller = new RtcController(
      {
        onPhase: (phase) => phases.push(phase),
        onVideoTrack: (track) => videos.push(track),
        onAudioTrack: (track) => audios.push(track),
        onStats: (value) => stats.push(value),
      },
      { createPeer: () => peer },
    );
    const sig = signaling();
    await controller.start(sig, {
      video: true,
      audio: true,
      options: { max_fps: 30 },
    });
    expect(sig.requests).toHaveLength(1);
    expect(sig.requests[0].options).toEqual({ max_fps: 30 });
    expect(peer.transceivers.map((t) => [t.kind, t.direction])).toEqual([
      ["video", "recvonly"],
      ["audio", "recvonly"],
    ]);
    expect(peer.closed).toBe(false);
    peer.emitTrack("video");
    peer.emitTrack("audio");
    peer.setIce("connected");
    expect(videos).toHaveLength(1);
    expect(audios).toHaveLength(1);
    expect(controller.currentPhase).toBe("playing");
    expect(phases).toContain("playing");

    controller.stop(true);
    expect(peer.closed).toBe(true);
    expect(sig.stops).toBe(1);
    expect(controller.currentPhase).toBe("closed");
  });

  it("surfaces rtc_error codes and lets audio fall back", async () => {
    const peer = new FakePeer();
    const failures: Array<{ code: string; message: string }> = [];
    const controller = new RtcController(
      { onFailure: (code, message) => failures.push({ code, message }) },
      { createPeer: () => peer },
    );
    const sig: RtcSignaling = {
      requestRtc: async () => {
        const error = new Error("audio capture is not configured") as Error & { code?: string };
        error.code = "audio_unavailable";
        throw error;
      },
      stopRtc: () => {},
    };
    await expect(controller.start(sig, { video: false, audio: true })).rejects.toThrow();
    expect(failures[0]).toEqual({
      code: "audio_unavailable",
      message: "audio capture is not configured",
    });
    expect(peer.closed).toBe(true);
    expect(controller.currentPhase).toBe("failed");
  });

  it("fails on ICE failure and host stop cleans up", async () => {
    const peer = new FakePeer();
    const failures: string[] = [];
    const stopped: string[] = [];
    const controller = new RtcController(
      {
        onFailure: (code) => failures.push(code),
        onStopped: (reason) => stopped.push(reason),
      },
      { createPeer: () => peer },
    );
    const sig = signaling();
    await controller.start(sig, { video: true, audio: false });
    peer.setIce("failed");
    expect(failures).toEqual(["ice_failed"]);
    expect(controller.currentPhase).toBe("failed");
    expect(peer.closed).toBe(true);
    expect(sig.stops).toBe(1);

    const peer2 = new FakePeer();
    const controller2 = new RtcController(
      {
        onStopped: (reason) => stopped.push(reason),
      },
      { createPeer: () => peer2 },
    );
    await controller2.start(signaling(), { video: true, audio: true });
    controller2.handleHostStop("sharing_stopped");
    expect(stopped).toEqual(["sharing_stopped"]);
    expect(controller2.currentPhase).toBe("closed");
    expect(controller2.hasVideo).toBe(false);
    expect(controller2.hasAudio).toBe(false);
  });

  it("times out when the connection never becomes ready", async () => {
    vi.useFakeTimers();
    try {
      const peer = new FakePeer();
      const failures: string[] = [];
      const controller = new RtcController(
        { onFailure: (code) => failures.push(code) },
        { createPeer: () => peer },
      );
      const starting = controller.start(signaling(), { video: true, audio: false });
      await starting;
      await vi.advanceTimersByTimeAsync(8_000);
      expect(failures).toEqual(["timeout"]);
      expect(controller.currentPhase).toBe("failed");
    } finally {
      vi.useRealTimers();
    }
  });
});
