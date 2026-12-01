import { describe, expect, it } from "vitest";
import { AuthClient, AuthFailure, backoffMs, passwordProblem, usernameProblem } from "./auth";

interface Call {
  url: string;
  init?: RequestInit;
}

function fakeServer(responses: Array<[number, unknown]>) {
  const calls: Call[] = [];
  const fetchFn = async (url: string, init?: RequestInit) => {
    calls.push({ url, init });
    const [status, body] = responses.shift() ?? [500, { code: "unexpected" }];
    return new Response(status === 204 ? null : JSON.stringify(body), { status });
  };
  return { calls, fetchFn };
}

const session = (name: string, guest: boolean, ticket: string) => ({
  user: { id: guest ? `guest:${name}` : "u-1", username: name, guest },
  ticket,
  ticketExpiresInMs: 600_000,
});

describe("AuthClient", () => {
  it("restores a session from the refresh cookie and reuses the ticket until it nears expiry", async () => {
    let now = 1_000_000;
    const { calls, fetchFn } = fakeServer([
      [200, session("rahim", false, "t1")],
      [200, session("rahim", false, "t2")],
    ]);
    const auth = new AuthClient("http://api", fetchFn, () => now);
    expect(await auth.restore()).toBe(true);
    expect(calls[0]!.url).toBe("http://api/api/v1/auth/refresh");
    expect(calls[0]!.init?.credentials).toBe("include");
    expect(await auth.ticket()).toBe("t1");
    now += 9.5 * 60_000; // within a minute of expiry
    expect(await auth.ticket()).toBe("t2");
    expect(calls).toHaveLength(2);
  });

  it("reports no session when the cookie is missing or accounts are off", async () => {
    const { fetchFn } = fakeServer([
      [401, { code: "not_signed_in", message: "sign in" }],
      [503, { code: "accounts_disabled", message: "off" }],
    ]);
    const auth = new AuthClient("http://api", fetchFn);
    expect(await auth.restore()).toBe(false);
    expect(await auth.restore()).toBe(false);
  });

  it("surfaces server error codes on login", async () => {
    const { calls, fetchFn } = fakeServer([[401, { code: "invalid_credentials", message: "wrong username or password" }]]);
    const auth = new AuthClient("http://api", fetchFn);
    const err = await auth.login({ username: "rahim", password: "nope nope" }).catch((e: unknown) => e);
    expect(err).toBeInstanceOf(AuthFailure);
    expect((err as AuthFailure).code).toBe("invalid_credentials");
    expect(JSON.parse(String(calls[0]!.init?.body))).toEqual({ username: "rahim", password: "nope nope" });
    expect(auth.user).toBeNull();
  });

  it("renews guests with a new guest session and fails over to sign-in when refresh is refused", async () => {
    let now = 0;
    const { calls, fetchFn } = fakeServer([
      [200, session("guest-1", true, "g1")],
      [200, session("guest-2", true, "g2")],
      [200, session("rahim", false, "a1")],
      [401, { code: "not_signed_in", message: "sign in to continue" }],
    ]);
    const auth = new AuthClient("http://api", fetchFn, () => now);
    await auth.guest();
    expect(await auth.ticket(true)).toBe("g2");
    expect(calls[1]!.url).toMatch(/\/guest$/);
    await auth.login({ username: "rahim", password: "correct horse" });
    now += 600_000;
    await expect(auth.ticket()).rejects.toMatchObject({ code: "not_signed_in" });
  });

  it("logout clears the session and only calls the server for accounts", async () => {
    const { calls, fetchFn } = fakeServer([
      [200, session("rahim", false, "a1")],
      [204, null],
    ]);
    const auth = new AuthClient("http://api", fetchFn);
    await auth.login({ username: "rahim", password: "correct horse" });
    await auth.logout();
    expect(calls[1]!.url).toMatch(/\/logout$/);
    expect(auth.user).toBeNull();
    await expect(auth.ticket()).rejects.toBeInstanceOf(AuthFailure);
  });

  it("maps network failures to a readable error", async () => {
    const auth = new AuthClient("http://api", async () => {
      throw new TypeError("Failed to fetch");
    });
    await expect(auth.guest()).rejects.toMatchObject({ code: "network" });
  });
});

describe("validation and backoff", () => {
  it("mirrors the server's username and password rules", () => {
    expect(usernameProblem("rahim_10")).toBeNull();
    expect(usernameProblem("ab")).not.toBeNull();
    expect(usernameProblem("1abc")).not.toBeNull();
    expect(usernameProblem("has space")).not.toBeNull();
    expect(passwordProblem("12345678")).toBeNull();
    expect(passwordProblem("short")).not.toBeNull();
  });

  it("backs off exponentially with jitter and a 10 s cap", () => {
    expect(backoffMs(0, () => 0.5)).toBe(500);
    expect(backoffMs(3, () => 0.5)).toBe(4000);
    expect(backoffMs(20, () => 0.5)).toBe(10_000);
    expect(backoffMs(0, () => 0)).toBe(375);
    expect(backoffMs(0, () => 1)).toBe(625);
  });
});
