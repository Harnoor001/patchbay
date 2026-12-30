import { describe, expect, it } from "vitest";
import { ago, duration, list } from "./format";
import { NO_FILTERS, address, byUse, filterHosts, rank, statusOf } from "./hosts";
import { parseDestination, parsePasted } from "./sshCommand";
import type { Host, Profile } from "./types";

const profile = (p: Partial<Profile>): Profile => ({
  id: "p", name: "Direct", hostname: "h", port: 22, username: "u", auth: "key", keyId: null, jumps: [], hasSavedPassword: false,
  advanced: { connectTimeoutSecs: 15, keepaliveSecs: 30, term: "xterm", startupCommand: "", env: [] }, ...p,
});
const host = (h: Partial<Host>): Host => ({
  id: h.name ?? "x", name: "x", description: "", notes: "", tags: [], workspaceId: null, pinned: false, profiles: [profile({})],
  defaultProfileId: "p", createdAt: 0, updatedAt: 0, lastConnectedAt: null, lastResult: null, configOrigin: null, ...h,
});

describe("pasted addresses", () => {
  it("reads a full command", () => {
    expect(parsePasted('ssh -i "~/.ssh/lab dgx" -p2222 -J ops@gate,hop:2200 -o Foo=bar -v ubuntu@dgx.example.edu uptime -p 9')).toEqual({
      identityFile: "~/.ssh/lab dgx", port: 2222, username: "ubuntu", hostname: "dgx.example.edu",
      jumps: [{ hostname: "gate", port: 22, username: "ops" }, { hostname: "hop", port: 2200, username: null }],
    });
    expect(parsePasted("ssh -l root 10.0.0.4")).toEqual({ username: "root", hostname: "10.0.0.4" });
  });
  it("reads short forms and leaves plain names alone", () => {
    expect(parsePasted("me@box:2200")).toEqual({ hostname: "box", port: 2200, username: "me" });
    expect(parsePasted("ssh://me@box/")).toEqual({ hostname: "box", port: 22, username: "me" });
    for (const s of ["box", "10.0.0.4", "::1", "ssh ", ""]) expect(parsePasted(s)).toBeNull();
  });
  it("handles IPv6 and rubbish", () => {
    expect(parseDestination("[::1]:22")).toEqual({ hostname: "::1", port: 22, username: null });
    expect(parseDestination("fe80::1")).toEqual({ hostname: "fe80::1", port: 22, username: null });
    for (const s of ["a:b", "a:99999", "a b", ""]) expect(parseDestination(s)).toBeNull();
  });
});

describe("hosts", () => {
  const hosts = [
    host({ name: "DGX H100", tags: ["gpu", "lab"], description: "Research server" }),
    host({ name: "VPS", profiles: [profile({ auth: "password", hostname: "vps.example" })], lastResult: { ok: false, at: 1, message: "no" } }),
  ];
  const names = (f: object) => filterHosts(hosts, { ...NO_FILTERS, ...f }, [], [], { VPS: "connected" }).map((h) => h.name);
  it("filters", () => {
    expect(names({ text: "research dgx" })).toEqual(["DGX H100"]);
    expect(names({ text: "vps.exa" })).toEqual(["VPS"]);
    expect(names({ tags: ["gpu", "lab"] })).toEqual(["DGX H100"]);
    expect(names({ auth: "password" })).toEqual(["VPS"]);
    expect(names({ status: "connected" })).toEqual(["VPS"]);
    expect(names({ status: "never" })).toEqual(["DGX H100"]);
  });
  it("knows a host's status", () => {
    expect(statusOf(hosts[1], {})).toBe("failed");
    expect(statusOf(host({ lastConnectedAt: 5, lastResult: { ok: true, at: 5, message: null } }), {})).toBe("idle");
  });
  it("orders and ranks", () => {
    expect([host({ name: "b" }), host({ name: "a" }), host({ name: "z", pinned: true })].sort(byUse).map((h) => h.name)).toEqual(["z", "a", "b"]);
    expect([rank("DGX H100", "dg"), rank("DGX H100", "h1"), rank("DGX H100", "00"), rank("DGX", "q")]).toEqual([3, 2, 1, 0]);
  });
  it("writes addresses", () => {
    expect(address(profile({ hostname: "::1", port: 23 }))).toBe("u@[::1]:23");
    expect(address(profile({}))).toBe("u@h");
  });
});

describe("words", () => {
  it("tells time", () => {
    const now = new Date(2026, 5, 10, 15, 0).getTime();
    expect(ago(null, now)).toBe("Never");
    expect(ago(now - 5 * 60_000, now)).toBe("5 min ago");
    expect(ago(now - 3 * 3_600_000, now)).toBe("3 h ago");
    expect(ago(now - 20 * 3_600_000, now)).toBe("Yesterday");
    expect(ago(new Date(2025, 0, 2).getTime(), now)).toBe("2 Jan 2025");
    expect([duration(4000), duration(125_000), duration(3_700_000)]).toEqual(["4 s", "2 min", "1 h 1 min"]);
    expect(list(["a", "b", "c"])).toBe("a, b and c");
  });
});
