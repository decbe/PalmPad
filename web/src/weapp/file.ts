/** `wx` temp file → the shared `FileSource` upload abstraction. */

import type { FileSource } from "../lib/client";
import type { WxLike, WxTempFile } from "./wx";

export function wxFileSource(wx: WxLike, file: WxTempFile): FileSource {
  const fs = wx.getFileSystemManager?.();
  return {
    name: file.name,
    size: file.size,
    type: file.type,
    read(offset: number, length: number): Promise<Uint8Array> {
      return new Promise((resolve, reject) => {
        if (!fs) {
          reject(new Error("当前微信版本不支持读取文件"));
          return;
        }
        try {
          fs.readFile({
            filePath: file.path,
            position: offset,
            length,
            success: (result) => {
              if (typeof result.data === "string") {
                resolve(new TextEncoder().encode(result.data));
              } else {
                resolve(new Uint8Array(result.data));
              }
            },
            fail: (error) => {
              reject(error instanceof Error ? error : new Error("读取文件失败"));
            },
          });
        } catch (cause) {
          reject(cause instanceof Error ? cause : new Error("读取文件失败"));
        }
      });
    },
  };
}
