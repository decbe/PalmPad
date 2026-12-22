import { describe, expect, it } from "vitest";

import { legacyControlAck, parseControlConfig } from "../src/lib/control";

describe("control lease config", () => {
  it("recognises the desktop owner pushed after a reclaim", () => {
    const status = parseControlConfig({
      owner: "desktop",
      label: "桌面端",
      can_take: true,
    });
    expect(status.owner).toBe("desktop");
    expect(status.label).toBe("桌面端");
    expect(status.canTake).toBe(true);
  });

  it("recognises device and idle owners", () => {
    expect(parseControlConfig({ owner: "device", id: "abc", label: "Nova" })).toMatchObject({
      owner: "device",
      id: "abc",
      label: "Nova",
    });
    expect(parseControlConfig({ owner: "idle", label: "空闲" }).owner).toBe("idle");
  });

  it("tolerates legacy string values and malformed payloads", () => {
    expect(parseControlConfig("taken").owner).toBe("");
    expect(parseControlConfig("released").owner).toBe("");
    expect(parseControlConfig(null).owner).toBe("");
    expect(parseControlConfig({ owner: "unknown" }).owner).toBe("");
  });

  it("preserves can_take=false when the host disallows takeover", () => {
    expect(parseControlConfig({ owner: "desktop", can_take: false }).canTake).toBe(false);
  });

  it("treats the legacy taken ack as the requester owning control", () => {
    expect(legacyControlAck("taken")).toBe("owned");
    expect(legacyControlAck("released")).toBe("free");
    expect(legacyControlAck({ owner: "desktop" })).toBeNull();
    expect(legacyControlAck("unknown")).toBeNull();
  });
});
