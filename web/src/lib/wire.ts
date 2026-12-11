/** MessagePack wire format, matching `palmpad-core::codec`. */

import { decode, encode } from "@msgpack/msgpack";

export interface WireMessage {
  type: string;
  [key: string]: unknown;
}

export function encodeMessage(message: WireMessage): Uint8Array {
  return encode(message);
}

export function decodeMessage(bytes: Uint8Array): WireMessage {
  const value = decode(bytes);
  if (!value || typeof value !== "object" || typeof (value as WireMessage).type !== "string") {
    throw new Error("wire message has no type");
  }
  return value as WireMessage;
}

export interface TextResultMessage extends WireMessage {
  type: "text_result";
  id: string;
  status: "inserted" | "command" | "failed";
  detail: string | null;
}

export interface HelloMessage extends WireMessage {
  type: "hello";
  protocol: number;
  device_id: string | null;
  device_name: string | null;
  role: string;
  capabilities: string[];
}