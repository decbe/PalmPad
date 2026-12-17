import { describe, expect, it } from "vitest";
import {
  DEFAULT_ATTACHMENT_LIMITS,
  PREVIEW_MAX_BYTES,
  acceptFiles,
  canPreviewImage,
  composeCommitText,
  formatBytes,
  kindOf,
  sanitizeAttachmentLimits,
  type AttachmentLimits,
  type FileLike,
} from "../src/lib/attachments";

function file(
  name: string,
  size = 1024,
  type = "application/octet-stream",
  lastModified = 1,
): FileLike {
  return { name, size, type, lastModified };
}

function limits(overrides: Partial<AttachmentLimits> = {}): AttachmentLimits {
  return {
    available: true,
    maxFiles: 3,
    maxBytes: 1024 * 1024 * 1024,
    detail: null,
    ...overrides,
  };
}

describe("sanitizeAttachmentLimits", () => {
  it("reads the host policy and defaults the detail to null when available", () => {
    expect(
      sanitizeAttachmentLimits({
        available: true,
        max_files: 3,
        max_bytes: 1024 * 1024 * 1024,
        detail: "ignored when available",
      }),
    ).toEqual(limits());
  });

  it("treats an old server that echoes the request string as unsupported", () => {
    const parsed = sanitizeAttachmentLimits("on");
    expect(parsed.available).toBe(false);
    expect(parsed.detail).toBe("当前电脑不支持附件");
    expect(parsed.maxFiles).toBe(DEFAULT_ATTACHMENT_LIMITS.maxFiles);
  });

  it("keeps the host's refusal reason and clamps absurd limits", () => {
    const parsed = sanitizeAttachmentLimits({
      available: false,
      max_files: 999,
      max_bytes: 99 * 1024 * 1024 * 1024,
      detail: "电脑未授予文件权限",
    });
    expect(parsed.available).toBe(false);
    expect(parsed.detail).toBe("电脑未授予文件权限");
    expect(parsed.maxFiles).toBe(9);
    expect(parsed.maxBytes).toBe(8 * 1024 * 1024 * 1024);
  });

  it("uses a readable fallback when an unavailable host sends no reason", () => {
    expect(sanitizeAttachmentLimits({ available: false }).detail).toBe(
      "当前电脑未启用附件",
    );
  });
});

describe("formatBytes", () => {
  it("formats the attachment limits the host advertises", () => {
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(1024)).toBe("1 KB");
    expect(formatBytes(1536 * 1024)).toBe("1.5 MB");
    expect(formatBytes(1024 * 1024 * 1024)).toBe("1 GB");
  });
});

describe("kindOf / canPreviewImage", () => {
  it("classifies by MIME then extension", () => {
    expect(kindOf(file("a.png", 10, "image/png"))).toBe("image");
    expect(kindOf(file("clip.MOV", 10, ""))).toBe("video");
    expect(kindOf(file("report.pdf", 10, "application/pdf"))).toBe("file");
    expect(kindOf(file("noext", 10, ""))).toBe("file");
  });

  it("only previews browser-decodable, small images", () => {
    expect(canPreviewImage(file("a.png", 10, "image/png"))).toBe(true);
    expect(canPreviewImage(file("a.jpg", 10, "image/jpeg"))).toBe(true);
    expect(canPreviewImage(file("a.heic", 10, "image/heic"))).toBe(false);
    expect(canPreviewImage(file("a.svg", 10, "image/svg+xml"))).toBe(false);
    expect(
      canPreviewImage(file("huge.png", PREVIEW_MAX_BYTES + 1, "image/png")),
    ).toBe(false);
  });
});

describe("acceptFiles", () => {
  it("rejects everything while the host has attachments disabled", () => {
    const result = acceptFiles(
      [file("a.png")],
      [],
      limits({ available: false, detail: "电脑未授予文件权限" }),
    );
    expect(result.accepted).toEqual([]);
    expect(result.rejected).toEqual([
      { name: "a.png", reason: "电脑未授予文件权限" },
    ]);
  });

  it("accepts any file type in picker order under the limits", () => {
    const files = [
      file("a.png", 10, "image/png"),
      file("b.pdf", 20, "application/pdf"),
      file("c.mp4", 30, "video/mp4"),
    ];
    const result = acceptFiles(files, [], limits());
    expect(result.accepted.map((entry) => entry.name)).toEqual([
      "a.png",
      "b.pdf",
      "c.mp4",
    ]);
    expect(result.rejected).toEqual([]);
  });

  it("refuses files past the remaining slots and oversize files", () => {
    const existing = [file("one.png"), file("two.png")];
    const result = acceptFiles(
      [file("too-big.bin", 2 * 1024 * 1024 * 1024), file("three.pdf"), file("four.pdf")],
      existing,
      limits({ maxFiles: 3, maxBytes: 1024 * 1024 * 1024 }),
    );
    expect(result.accepted.map((entry) => entry.name)).toEqual(["three.pdf"]);
    expect(result.rejected).toEqual([
      { name: "too-big.bin", reason: "单个附件不能超过 1 GB" },
      { name: "four.pdf", reason: "一次最多 3 个附件" },
    ]);
  });

  it("deduplicates against queued files and within the same pick", () => {
    const existing = [file("a.png", 10, "image/png", 5)];
    const result = acceptFiles(
      [
        file("a.png", 10, "image/png", 5),
        file("b.png", 10, "image/png", 5),
        file("b.png", 10, "image/png", 5),
      ],
      existing,
      limits(),
    );
    expect(result.accepted.map((entry) => entry.name)).toEqual(["b.png"]);
    expect(result.rejected.map((entry) => entry.reason)).toEqual([
      "已添加过同名文件",
      "已添加过同名文件",
    ]);
  });
});

describe("composeCommitText", () => {
  const paths = [
    "/home/me/Downloads/PalmPad/a.png",
    "/home/me/Downloads/PalmPad/b.pdf",
  ];

  it("appends one absolute path per line", () => {
    expect(composeCommitText("看看这两个", paths)).toBe(
      "看看这两个\n/home/me/Downloads/PalmPad/a.png\n/home/me/Downloads/PalmPad/b.pdf",
    );
  });

  it("trims a trailing newline so no blank line appears", () => {
    expect(composeCommitText("看看这两个\n", paths)).toBe(
      "看看这两个\n/home/me/Downloads/PalmPad/a.png\n/home/me/Downloads/PalmPad/b.pdf",
    );
    expect(composeCommitText("  ", paths)).toBe(paths.join("\n"));
  });

  it("allows media without text", () => {
    expect(composeCommitText("", paths)).toBe(paths.join("\n"));
  });

  it("passes text-only commits through untouched", () => {
    expect(composeCommitText("hello\n", [])).toBe("hello\n");
    expect(composeCommitText("", [])).toBe("");
  });
});
