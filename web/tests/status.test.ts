import { describe, expect, it } from "vitest";
import { connectionTone } from "../src/lib/status";

describe("connection tone", () => {
  it("is green only for a connected, live session", () => {
    expect(connectionTone("connected", false, "")).toBe("ok");
    // A warning/error string from another lane (audio, upload) must not paint
    // the transport red while the control channel is connected.
    expect(connectionTone("connected", false, "audio failed")).toBe("ok");
  });

  it("is amber while connecting, pairing or auto-reconnecting", () => {
    expect(connectionTone("connecting", false, "")).toBe("warn");
    expect(connectionTone("pairing", false, "")).toBe("warn");
    expect(connectionTone("connected", true, "")).toBe("warn");
  });

  it("is red for a closed or fatal session", () => {
    expect(connectionTone("closed", false, "")).toBe("danger");
    expect(connectionTone("closed", false, "device revoked")).toBe("danger");
    expect(connectionTone("idle", false, "tap to pair")).toBe("danger");
  });

  it("is grey before any connection attempt", () => {
    expect(connectionTone("idle", false, "")).toBe("idle");
    expect(connectionTone("idle", false, "   ")).toBe("idle");
  });
});
