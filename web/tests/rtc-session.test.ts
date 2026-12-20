import { describe, expect, it, vi } from "vitest";

import {
  CONNECT_TIMEOUT_MS,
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
  stopped = 0;
  constructor(readonly kind: "video" | "audio") {}
  stop() {
    this.stopped += 1;
  }
}

class FakeStream {
  constructor(readonly tracks: FakeTrack[]) {}
  getTracks() {
    return this.tracks;
  }
  getAudioTracks() {
    return this.tracks.filter((track) => track.kind === "audio");
  }
}

class FakePeer implements RtcPeerLike {
  iceConnectionState = "new";
  iceGatheringState = "complete";
  localDescription: { sdp?: string | null } | null = null;
  oniceconnectionstatechange: (() => void) | null = null;
  ontrack: ((event: { track: MediaStreamTrack }) => void) | null = null;
  transceivers: Array<{
    kind: string;
    direction?: string;
    codecs?: unknown[];
    track?: FakeTrack;
  }> = [];
  closed = false;
  offerSdp = "v=0 offer";
  answerSdp = "v=0 answer";

  addTransceiver(
    kindOrTrack: "video" | "audio" | { kind?: string; stop(): void },
    init?: { direction?: string },
  ): RtcTransceiverLike {
    const track = typeof kindOrTrack === "string" ? undefined : (kindOrTrack as FakeTrack);
    const kind = typeof kindOrTrack === "string" ? kindOrTrack : (track?.kind ?? "track");
    const entry = {
      kind,
      direction: init?.direction,
      codecs: [] as unknown[],
      ...(track ? { track } : {}),
    };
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
      await vi.advanceTimersByTimeAsync(CONNECT_TIMEOUT_MS - 1);
      expect(failures).toEqual([]);
      await vi.advanceTimersByTimeAsync(1);
      expect(failures).toEqual(["timeout"]);
      expect(controller.currentPhase).toBe("failed");
    } finally {
      vi.useRealTimers();
    }
  });

  it("clears the connect timeout when ICE reaches connected", async () => {
    vi.useFakeTimers();
    try {
      const peer = new FakePeer();
      const failures: string[] = [];
      const controller = new RtcController(
        { onFailure: (code) => failures.push(code) },
        { createPeer: () => peer },
      );
      await controller.start(signaling(), { video: true, audio: false });
      peer.emitTrack("video");
      peer.setIce("connected");
      expect(controller.currentPhase).toBe("playing");
      await vi.advanceTimersByTimeAsync(CONNECT_TIMEOUT_MS + 500);
      expect(failures).toEqual([]);
      expect(controller.currentPhase).toBe("playing");
      controller.stop();
    } finally {
      vi.useRealTimers();
    }
  });

  it("sends the phone microphone as a sendonly Opus track and stops it on stop()", async () => {
    (globalThis as { RTCRtpSender?: unknown }).RTCRtpSender = {
      getCapabilities: () => ({
        codecs: [{ mimeType: "audio/PCMU" }, { mimeType: "audio/opus" }],
      }),
    };
    const peer = new FakePeer();
    const track = new FakeTrack("audio");
    const stream = new FakeStream([track]);
    const constraints: unknown[] = [];
    const controller = new RtcController(
      {},
      {
        createPeer: () => peer,
        isSecureContext: () => true,
        mediaDevices: {
          async getUserMedia(value) {
            constraints.push(value);
            return stream;
          },
        },
      },
    );
    const sig = signaling();
    await controller.start(sig, { video: false, audio: false, mic: true });
    expect(constraints).toEqual([
      {
        audio: {
          echoCancellation: true,
          noiseSuppression: true,
          autoGainControl: true,
          channelCount: 1,
        },
      },
    ]);
    expect(peer.transceivers).toHaveLength(1);
    expect(peer.transceivers[0].direction).toBe("sendonly");
    expect(peer.transceivers[0].track).toBe(track);
    expect((peer.transceivers[0].codecs as Array<{ mimeType: string }>)[0].mimeType).toBe(
      "audio/opus",
    );
    expect(controller.hasMic).toBe(true);
    expect(controller.hasAudio).toBe(false);
    expect(controller.hasVideo).toBe(false);
    expect(controller.currentPhase).toBe("connecting");

    // A mic-only session has no remote track to wait for; ICE connected is
    // enough to report playback.
    peer.setIce("connected");
    expect(controller.currentPhase).toBe("playing");

    controller.stop(true);
    expect(track.stopped).toBe(1);
    expect(controller.hasMic).toBe(false);
    expect(peer.closed).toBe(true);
    expect(sig.stops).toBe(1);
    delete (globalThis as { RTCRtpSender?: unknown }).RTCRtpSender;
  });

  it("keeps the phone microphone sendonly while receiving PC audio", async () => {
    const peer = new FakePeer();
    const track = new FakeTrack("audio");
    const stream = new FakeStream([track]);
    const audios: unknown[] = [];
    const controller = new RtcController(
      { onAudioTrack: (value) => audios.push(value) },
      {
        createPeer: () => peer,
        isSecureContext: () => true,
        mediaDevices: { getUserMedia: async () => stream },
      },
    );
    await controller.start(signaling(), { video: false, audio: true, mic: true });
    expect(peer.transceivers.map((entry) => [entry.kind, entry.direction])).toEqual([
      ["audio", "recvonly"],
      ["audio", "sendonly"],
    ]);
    expect(peer.transceivers[1].track).toBe(track);
    peer.emitTrack("audio");
    peer.setIce("connected");
    expect(audios).toHaveLength(1);
    expect(controller.currentPhase).toBe("playing");
    controller.stop(true);
    expect(track.stopped).toBe(1);
  });

  it("requires a secure context and reports microphone permission/device errors", async () => {
    const peer = new FakePeer();
    const insecureFailures: Array<{ code: string; message: string }> = [];
    const insecure = new RtcController(
      { onFailure: (code, message) => insecureFailures.push({ code, message }) },
      {
        createPeer: () => peer,
        isSecureContext: () => false,
        mediaDevices: {
          getUserMedia: async () => {
            throw new Error("must not be called");
          },
        },
      },
    );
    await expect(
      insecure.start(signaling(), { video: false, audio: false, mic: true }),
    ).rejects.toThrow();
    expect(insecureFailures).toEqual([
      {
        code: "mic_insecure",
        message: "当前页面不是安全环境，请使用 HTTPS 或 PalmPad 手机应用打开",
      },
    ]);
    expect(insecure.currentPhase).toBe("failed");
    expect(peer.closed).toBe(false);

    for (const [name, code, message] of [
      ["NotAllowedError", "mic_permission", "麦克风权限被拒绝，请在系统或浏览器设置中允许使用麦克风"],
      ["NotFoundError", "mic_no_device", "没有找到麦克风，请确认手机已连接麦克风"],
    ] as const) {
      const deniedPeer = new FakePeer();
      const failures: Array<{ code: string; message: string }> = [];
      const controller = new RtcController(
        { onFailure: (failureCode, failureMessage) => failures.push({ code: failureCode, message: failureMessage }) },
        {
          createPeer: () => deniedPeer,
          isSecureContext: () => true,
          mediaDevices: {
            getUserMedia: async () => {
              throw { name };
            },
          },
        },
      );
      await expect(
        controller.start(signaling(), { video: false, audio: false, mic: true }),
      ).rejects.toThrow();
      expect(failures).toEqual([{ code, message }]);
      expect(deniedPeer.closed).toBe(false);
      expect(deniedPeer.transceivers).toHaveLength(0);
    }
  });

  it("reuses the active microphone track across a replacement session and stops it on abort", async () => {
    const stream1 = new FakeStream([new FakeTrack("audio")]);
    const peer1 = new FakePeer();
    const peer2 = new FakePeer();
    const peers = [peer1, peer2];
    let mediaCalls = 0;
    const controller = new RtcController(
      {},
      {
        createPeer: () => peers.shift()!,
        isSecureContext: () => true,
        mediaDevices: {
          getUserMedia: async () => {
            mediaCalls += 1;
            return stream1;
          },
        },
      },
    );
    const sig = signaling();
    await controller.start(sig, { video: false, audio: false, mic: true });
    expect(stream1.tracks[0].stopped).toBe(0);
    await controller.start(sig, { video: false, audio: false, mic: true });
    expect(mediaCalls).toBe(1);
    expect(stream1.tracks[0].stopped).toBe(0);
    expect(peer1.closed).toBe(true);
    expect(peer2.closed).toBe(false);
    expect(peer2.transceivers[0].track).toBe(stream1.tracks[0]);
    controller.abort();
    expect(stream1.tracks[0].stopped).toBe(1);
    expect(peer2.closed).toBe(true);
    expect(controller.hasMic).toBe(false);

    // stop() while getUserMedia is pending must stop the late stream.
    const gate = deferred<FakeStream>();
    const late = new FakeStream([new FakeTrack("audio")]);
    const latePeer = new FakePeer();
    const lateController = new RtcController(
      {},
      {
        createPeer: () => latePeer,
        isSecureContext: () => true,
        mediaDevices: { getUserMedia: () => gate.promise },
      },
    );
    const pending = lateController.start(signaling(), {
      video: false,
      audio: false,
      mic: true,
    });
    lateController.stop(true);
    gate.resolve(late);
    await pending;
    expect(late.tracks[0].stopped).toBe(1);
    expect(latePeer.closed).toBe(false);
    expect(latePeer.transceivers).toHaveLength(0);
    expect(lateController.hasMic).toBe(false);

    // Host-side stop also stops capture.
    const hostStream = new FakeStream([new FakeTrack("audio")]);
    const hostPeer = new FakePeer();
    const hostController = new RtcController(
      {},
      {
        createPeer: () => hostPeer,
        isSecureContext: () => true,
        mediaDevices: { getUserMedia: async () => hostStream },
      },
    );
    await hostController.start(signaling(), { video: false, audio: false, mic: true });
    hostController.handleHostStop("permission");
    expect(hostStream.tracks[0].stopped).toBe(1);
    expect(hostPeer.closed).toBe(true);
    expect(hostController.hasMic).toBe(false);
  });


  it("keeps the active video/audio session when microphone acquisition fails", async () => {
    const peer1 = new FakePeer();
    const peer2 = new FakePeer();
    const peers = [peer1, peer2];
    let createCalls = 0;
    const videos: unknown[] = [];
    const failures: Array<{ code: string; message: string }> = [];
    const controller = new RtcController(
      {
        onVideoTrack: (track) => videos.push(track),
        onFailure: (code, message) => failures.push({ code, message }),
      },
      {
        createPeer: () => {
          createCalls += 1;
          return peers.shift()!;
        },
        isSecureContext: () => true,
        mediaDevices: {
          getUserMedia: async () => {
            throw { name: "NotAllowedError" };
          },
        },
      },
    );
    const sig = signaling();
    await controller.start(sig, { video: true, audio: true });
    peer1.emitTrack("video");
    peer1.emitTrack("audio");
    peer1.setIce("connected");
    expect(controller.currentPhase).toBe("playing");
    expect(videos).toHaveLength(1);

    await expect(
      controller.start(sig, { video: true, audio: true, mic: true }),
    ).rejects.toMatchObject({ code: "mic_permission" });
    expect(createCalls).toBe(1);
    expect(peer1.closed).toBe(false);
    expect(peer2.closed).toBe(false);
    expect(sig.requests).toHaveLength(1);
    expect(sig.stops).toBe(0);
    expect(failures).toEqual([]);
    expect(controller.currentPhase).toBe("playing");
    expect(controller.hasVideo).toBe(true);
    expect(controller.hasAudio).toBe(true);
    expect(controller.hasMic).toBe(false);

    controller.stop(true);
    expect(peer1.closed).toBe(true);
    expect(sig.stops).toBe(1);
  });

  it("keeps the active session when the host rejects the microphone offer", async () => {
    const peer1 = new FakePeer();
    const peer2 = new FakePeer();
    const peers = [peer1, peer2];
    const newTrack = new FakeTrack("audio");
    const newStream = new FakeStream([newTrack]);
    const failures: Array<{ code: string; message: string }> = [];
    let requestCount = 0;
    const sig: RtcSignaling & { stops: number; requests: number } = {
      stops: 0,
      requests: 0,
      async requestRtc() {
        requestCount += 1;
        sig.requests += 1;
        if (requestCount === 1) return "v=0 first answer";
        const error = new Error("virtual microphone is not available on this host") as Error & {
          code?: string;
        };
        error.code = "mic_unavailable";
        throw error;
      },
      stopRtc() {
        sig.stops += 1;
      },
    };
    const controller = new RtcController(
      { onFailure: (code, message) => failures.push({ code, message }) },
      {
        createPeer: () => peers.shift()!,
        isSecureContext: () => true,
        mediaDevices: { getUserMedia: async () => newStream },
      },
    );
    await controller.start(sig, { video: true, audio: true });
    peer1.emitTrack("audio");
    peer1.setIce("connected");
    expect(controller.currentPhase).toBe("playing");

    await expect(
      controller.start(sig, { video: true, audio: true, mic: true }),
    ).rejects.toMatchObject({ code: "mic_unavailable" });
    expect(sig.requests).toBe(2);
    expect(sig.stops).toBe(0);
    expect(peer1.closed).toBe(false);
    expect(peer2.closed).toBe(true);
    expect(newTrack.stopped).toBe(1);
    expect(failures).toEqual([]);
    expect(controller.currentPhase).toBe("playing");
    expect(controller.hasVideo).toBe(true);
    expect(controller.hasAudio).toBe(true);
    expect(controller.hasMic).toBe(false);

    controller.stop(true);
    expect(peer1.closed).toBe(true);
    expect(sig.stops).toBe(1);
  });

  it("switches to a new session after the host accepts the microphone offer", async () => {
    const peer1 = new FakePeer();
    const peer2 = new FakePeer();
    const peers = [peer1, peer2];
    const track = new FakeTrack("audio");
    const stream = new FakeStream([track]);
    const controller = new RtcController(
      {},
      {
        createPeer: () => peers.shift()!,
        isSecureContext: () => true,
        mediaDevices: { getUserMedia: async () => stream },
      },
    );
    const sig = signaling();
    await controller.start(sig, { video: true, audio: true });
    peer1.emitTrack("audio");
    peer1.setIce("connected");
    expect(controller.currentPhase).toBe("playing");

    await controller.start(sig, { video: true, audio: true, mic: true });
    expect(sig.requests).toHaveLength(2);
    expect(sig.stops).toBe(0);
    expect(peer1.closed).toBe(true);
    expect(peer2.closed).toBe(false);
    expect(track.stopped).toBe(0);
    expect(peer2.transceivers.map((entry) => [entry.kind, entry.direction])).toEqual([
      ["video", "recvonly"],
      ["audio", "recvonly"],
      ["audio", "sendonly"],
    ]);
    expect(peer2.transceivers[2].track).toBe(track);
    expect(controller.hasVideo).toBe(true);
    expect(controller.hasAudio).toBe(true);
    expect(controller.hasMic).toBe(true);

    peer2.setIce("connected");
    expect(controller.currentPhase).toBe("playing");
    controller.stop(true);
    expect(track.stopped).toBe(1);
    expect(peer2.closed).toBe(true);
    expect(sig.stops).toBe(1);
  });


  it("stops the active mic when a mic-off renegotiation fails while keeping video", async () => {
    const peer1 = new FakePeer();
    const peer2 = new FakePeer();
    const peers = [peer1, peer2];
    const track = new FakeTrack("audio");
    const stream = new FakeStream([track]);
    let requestCount = 0;
    const sig: RtcSignaling & { stops: number; requests: number } = {
      stops: 0,
      requests: 0,
      async requestRtc() {
        requestCount += 1;
        sig.requests += 1;
        if (requestCount === 1) return "v=0 first answer";
        const error = new Error("offer rejected") as Error & { code?: string };
        error.code = "bad_offer";
        throw error;
      },
      stopRtc() {
        sig.stops += 1;
      },
    };
    const failures: unknown[] = [];
    const controller = new RtcController(
      { onFailure: (code) => failures.push(code) },
      {
        createPeer: () => peers.shift()!,
        isSecureContext: () => true,
        mediaDevices: { getUserMedia: async () => stream },
      },
    );
    await controller.start(sig, { video: true, mic: true });
    peer1.emitTrack("video");
    peer1.setIce("connected");
    expect(controller.currentPhase).toBe("playing");
    expect(controller.hasMic).toBe(true);

    await expect(controller.start(sig, { video: true, mic: false })).rejects.toMatchObject({
      code: "bad_offer",
    });
    expect(sig.requests).toBe(2);
    expect(sig.stops).toBe(0);
    expect(peer1.closed).toBe(false);
    expect(peer2.closed).toBe(true);
    expect(track.stopped).toBe(1);
    expect(controller.currentPhase).toBe("playing");
    expect(controller.hasVideo).toBe(true);
    expect(controller.hasMic).toBe(false);
    expect(failures).toEqual([]);

    controller.stop(true);
    expect(peer1.closed).toBe(true);
    expect(sig.stops).toBe(1);
  });

  it("reuses the active mic when adding video and keeps it on when the host rejects", async () => {
    const peer1 = new FakePeer();
    const peer2 = new FakePeer();
    const peers = [peer1, peer2];
    const track = new FakeTrack("audio");
    const stream = new FakeStream([track]);
    let mediaCalls = 0;
    let requestCount = 0;
    const sig: RtcSignaling & { stops: number; requests: number } = {
      stops: 0,
      requests: 0,
      async requestRtc() {
        requestCount += 1;
        sig.requests += 1;
        if (requestCount === 1) return "v=0 mic answer";
        const error = new Error("screen permission missing") as Error & { code?: string };
        error.code = "permission";
        throw error;
      },
      stopRtc() {
        sig.stops += 1;
      },
    };
    const failures: unknown[] = [];
    const controller = new RtcController(
      { onFailure: (code) => failures.push(code) },
      {
        createPeer: () => peers.shift()!,
        isSecureContext: () => true,
        mediaDevices: {
          getUserMedia: async () => {
            mediaCalls += 1;
            return stream;
          },
        },
      },
    );
    await controller.start(sig, { video: false, audio: false, mic: true });
    peer1.setIce("connected");
    expect(controller.currentPhase).toBe("playing");
    expect(controller.hasMic).toBe(true);

    await expect(controller.start(sig, { video: true, audio: false, mic: true })).rejects.toMatchObject(
      { code: "permission" },
    );
    expect(mediaCalls).toBe(1);
    expect(sig.requests).toBe(2);
    expect(sig.stops).toBe(0);
    expect(peer1.closed).toBe(false);
    expect(peer2.closed).toBe(true);
    expect(track.stopped).toBe(0);
    expect(controller.currentPhase).toBe("playing");
    expect(controller.hasMic).toBe(true);
    expect(controller.hasVideo).toBe(false);
    expect(failures).toEqual([]);

    // A successful retry reuses the same capture and swaps peers.
    const peer3 = new FakePeer();
    peers.push(peer3);
    requestCount = 2;
    const okSig = signaling();
    await controller.start(okSig, { video: true, audio: false, mic: true });
    expect(mediaCalls).toBe(1);
    expect(track.stopped).toBe(0);
    expect(peer1.closed).toBe(true);
    expect(peer3.closed).toBe(false);
    expect(peer3.transceivers.map((entry) => [entry.kind, entry.direction])).toEqual([
      ["video", "recvonly"],
      ["audio", "sendonly"],
    ]);
    expect(peer3.transceivers[1].track).toBe(track);
    expect(controller.hasVideo).toBe(true);
    expect(controller.hasMic).toBe(true);
    controller.stop(true);
    expect(track.stopped).toBe(1);
    expect(peer3.closed).toBe(true);
  });

  it("cleans pending request state when requestRtc is stopped or superseded", async () => {
    const answerGate = deferred<string>();
    const started = deferred<void>();
    const peer = new FakePeer();
    const track = new FakeTrack("audio");
    const stream = new FakeStream([track]);
    const sig: RtcSignaling = {
      requestRtc: () => {
        started.resolve();
        return answerGate.promise;
      },
      stopRtc: () => {},
    };
    const controller = new RtcController(
      {},
      {
        createPeer: () => peer,
        isSecureContext: () => true,
        mediaDevices: { getUserMedia: async () => stream },
      },
    );
    const pending = controller.start(sig, { video: false, audio: false, mic: true });
    await started.promise;
    controller.stop(true);
    expect(peer.closed).toBe(true);
    expect(track.stopped).toBe(1);
    expect(controller.hasMic).toBe(false);
    answerGate.resolve("v=0 late answer");
    await pending;

    const peer1 = new FakePeer();
    const peer2 = new FakePeer();
    const peers = [peer1, peer2];
    const track1 = new FakeTrack("audio");
    const stream1 = new FakeStream([track1]);
    const started1 = deferred<void>();
    const gate1 = deferred<string>();
    let call = 0;
    const sig2: RtcSignaling = {
      requestRtc: async () => {
        call += 1;
        if (call === 1) {
          started1.resolve();
          return gate1.promise;
        }
        return "v=0 second answer";
      },
      stopRtc: () => {},
    };
    const controller2 = new RtcController(
      {},
      {
        createPeer: () => peers.shift()!,
        isSecureContext: () => true,
        mediaDevices: { getUserMedia: async () => stream1 },
      },
    );
    const first = controller2.start(sig2, { video: false, audio: false, mic: true });
    await started1.promise;
    await controller2.start(sig2, { video: true, audio: false, mic: false });
    expect(peer1.closed).toBe(true);
    expect(track1.stopped).toBe(1);
    expect(peer2.closed).toBe(false);
    expect(controller2.hasVideo).toBe(true);
    expect(controller2.hasMic).toBe(false);
    gate1.resolve("v=0 late first answer");
    await first;
    controller2.stop(true);
    expect(peer2.closed).toBe(true);
  });

});
