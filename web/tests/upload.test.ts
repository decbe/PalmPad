import { describe, expect, it } from "vitest";
import { uploadErrorText, uploadKindFor, uploadPercent } from "../src/lib/upload";

describe("upload helpers", () => {
  it("computes clamped integer progress", () => {
    expect(uploadPercent(0, 100)).toBe(0);
    expect(uploadPercent(512, 1024)).toBe(50);
    expect(uploadPercent(1024, 1024)).toBe(100);
    expect(uploadPercent(2048, 1024)).toBe(100);
    expect(uploadPercent(-1, 1024)).toBe(0);
    expect(uploadPercent(10, 0)).toBe(0);
    expect(uploadPercent(Number.NaN, 10)).toBe(0);
  });

  it("maps upload errors to actionable Chinese messages", () => {
    const permission = Object.assign(new Error("device lacks scope: files"), {
      code: "permission",
    });
    expect(uploadErrorText(permission)).toBe("手机没有文件传输权限（files）");
    expect(uploadErrorText(new Error("not connected"))).toBe("未连接电脑");
    expect(uploadErrorText(new Error("transfer timed out"))).toBe("传输超时");
    expect(uploadErrorText(new Error("upload cancelled"))).toBe("已取消上传");
    expect(uploadErrorText(new Error("server rejected file"))).toBe("server rejected file");
    expect(uploadErrorText("weird failure")).toBe("weird failure");
  });

  it("chooses the upload icon from the MIME type", () => {
    expect(uploadKindFor("image/png")).toBe("image");
    expect(uploadKindFor("image/jpeg")).toBe("image");
    expect(uploadKindFor("application/pdf")).toBe("document");
    expect(uploadKindFor("text/plain")).toBe("document");
    expect(uploadKindFor("")).toBe("document");
  });
});
