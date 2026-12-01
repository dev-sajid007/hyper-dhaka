// Cross-language contract test: decodes the MessagePack fixtures written by
// crates/game-protocol/tests/fixtures.rs and checks that this side's encoder
// produces the js_* fixtures the Rust suite decodes.
import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { decode, encode } from "@msgpack/msgpack";
import { describe, expect, it } from "vitest";
import type { ClientMessage, ServerMessage } from "../src/index";
import { PROTOCOL_VERSION } from "../src/index";

const dir = fileURLToPath(new URL("../../../crates/game-protocol/fixtures/", import.meta.url));
const read = (name: string) => Buffer.from(readFileSync(dir + name + ".hex", "utf8").trim(), "hex");
const hex = (b: Uint8Array) => Buffer.from(b).toString("hex");

describe("server fixtures decode into generated types", () => {
  it("welcome", () => {
    const m = decode(read("server_welcome")) as ServerMessage;
    expect(m).toEqual({ type: "welcome", version: PROTOCOL_VERSION, playerId: 3, entityId: 5, tickRate: 30, snapshotRate: 20, name: "rahim", guest: false });
  });

  it("snapshot", () => {
    const m = decode(read("server_snapshot")) as ServerMessage;
    if (m.type !== "snapshot") throw new Error("wrong type");
    expect(m.tick).toBe(1234);
    expect(m.ackSeq).toBe(42);
    expect(m.removed).toEqual([9]);
    const e = m.entities[0]!;
    expect(e.kind).toBe("player");
    expect(e.position).toEqual({ x: 1.5, y: 0, z: -2.25 });
    expect(e.rotation.w).toBeCloseTo(1);
    expect(e.velocity.z).toBeCloseTo(4);
    expect(e.vehicle).toBeNull();
    expect(e.name).toBe("rahim");
    expect(e.outfit).toEqual({ shirt: "shirt-maroon", trousers: null });
    const v = m.entities[1]!;
    expect(v.kind).toBe("vehicle");
    expect(v.vehicle).toMatchObject({ model: "cng", driver: 5 });
    expect(v.vehicle!.speed).toBeCloseTo(3);
    expect(v.name).toBeNull();
    expect(v.vehicle).toMatchObject({ colour: 3, owned: true });
    const n = m.entities[2]!;
    expect(n.kind).toBe("npc");
    expect(n.npc).toEqual({ look: 40123, activity: "crossing", giver: true });
  });

  it("error and pong", () => {
    expect(decode(read("server_error"))).toEqual({ type: "error", code: "unsupported_version", message: "expected 5" });
    expect(decode(read("server_pong"))).toEqual({ type: "pong", nonce: 7 });
    const ms = decode(read("server_missions")) as ServerMessage;
    if (ms.type !== "missions") throw new Error("wrong type");
    expect(ms.active?.stages[0]?.goal).toBe("interact");
    expect(ms.active?.deadlineMs).toBe(123456);
    expect(ms.earned).toBe(245);
    const d = decode(read("server_dialogue")) as ServerMessage;
    if (d.type !== "dialogue") throw new Error("wrong type");
    expect(d.offers[0]).toMatchObject({ kind: "passenger", reward: 120, timeLimitS: null });
    expect(decode(read("server_mission_notice"))).toMatchObject({ type: "missionNotice", outcome: "completed", paid: 100 });
  });
});

describe("client encoding", () => {
  const input: ClientMessage = {
    type: "input",
    seq: 42,
    moveX: -1,
    moveZ: 0.5,
    yaw: 1.25,
    jump: true,
    sprint: false,
    interact: true,
    talk: true,
  };
  const hello: ClientMessage = { type: "hello", version: PROTOCOL_VERSION, sessionTicket: "hd1.payload.sig" };

  it("Rust client fixtures decode to the same values", () => {
    expect(decode(read("client_input"))).toEqual(input);
    expect(decode(read("client_mission"))).toEqual({ type: "mission", action: "accept", offer: 2 });
    expect(decode(read("client_hello"))).toEqual(hello);
  });

  it("matches the js_* fixtures consumed by the Rust suite", () => {
    const cases: Array<[string, ClientMessage]> = [
      ["js_client_input", input],
      ["js_client_hello", hello],
    ];
    for (const [name, msg] of cases) {
      const bytes = encode(msg);
      if (process.env.UPDATE_FIXTURES) writeFileSync(dir + name + ".hex", hex(bytes) + "\n");
      expect(hex(bytes)).toBe(hex(read(name)));
    }
  });
});
