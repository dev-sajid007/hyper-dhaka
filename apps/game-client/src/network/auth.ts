// Session handling against /api/v1/auth. The refresh token lives in an
// HttpOnly cookie the page never sees; this class only holds the short-lived
// session ticket that opens the WebSocket.
import type { Credentials, Session, UserInfo } from "@hyper-dhaka/game-types";

/** Renew a ticket this long before it expires (ms). */
const RENEW_MARGIN_MS = 60_000;

export class AuthFailure extends Error {
  constructor(
    readonly code: string,
    message: string,
    readonly status: number,
  ) {
    super(message);
    this.name = "AuthFailure";
  }
}

type Fetch = (input: string, init?: RequestInit) => Promise<Response>;

export class AuthClient {
  user: UserInfo | null = null;
  private ticketValue: string | null = null;
  private expiresAt = 0;

  constructor(
    private readonly apiBase: string,
    private readonly fetchFn: Fetch = (i, init) => fetch(i, init),
    private readonly now: () => number = () => Date.now(),
  ) {}

  private async post(path: string, body?: Credentials): Promise<Session | null> {
    let res: Response;
    try {
      res = await this.fetchFn(`${this.apiBase}/api/v1/auth/${path}`, {
        method: "POST",
        credentials: "include",
        headers: body ? { "content-type": "application/json" } : undefined,
        body: body ? JSON.stringify(body) : undefined,
      });
    } catch {
      throw new AuthFailure("network", "cannot reach the server", 0);
    }
    if (res.status === 204) return null;
    let json: unknown = null;
    try {
      json = await res.json();
    } catch {
      /* empty or non-JSON body */
    }
    if (!res.ok) {
      const e = (json ?? {}) as { code?: string; message?: string };
      throw new AuthFailure(e.code ?? `http_${res.status}`, e.message ?? `request failed (${res.status})`, res.status);
    }
    const session = json as Session;
    this.user = session.user;
    this.ticketValue = session.ticket;
    this.expiresAt = this.now() + session.ticketExpiresInMs;
    return session;
  }

  /** Resume a previous sign-in from the refresh cookie. */
  async restore(): Promise<boolean> {
    try {
      await this.post("refresh");
      return true;
    } catch (e) {
      if (e instanceof AuthFailure && (e.status === 401 || e.status === 503)) return false;
      throw e;
    }
  }

  async login(c: Credentials): Promise<UserInfo> {
    await this.post("login", c);
    return this.user!;
  }

  async register(c: Credentials): Promise<UserInfo> {
    await this.post("register", c);
    return this.user!;
  }

  async guest(): Promise<UserInfo> {
    await this.post("guest");
    return this.user!;
  }

  /**
   * A ticket valid for at least a minute: the current one, or a renewed one
   * (refresh cookie for accounts, a new guest session for guests). Throws
   * `AuthFailure` when the account session is gone (signed out elsewhere,
   * token revoked): the player must sign in again.
   */
  async ticket(force = false): Promise<string> {
    if (!force && this.ticketValue && this.expiresAt - this.now() > RENEW_MARGIN_MS) return this.ticketValue;
    if (!this.user) throw new AuthFailure("not_signed_in", "sign in to continue", 401);
    if (this.user.guest) await this.post("guest");
    else await this.post("refresh");
    return this.ticketValue!;
  }

  async logout(): Promise<void> {
    try {
      if (this.user && !this.user.guest) await this.post("logout");
    } finally {
      this.user = null;
      this.ticketValue = null;
      this.expiresAt = 0;
    }
  }
}

/** Client-side mirror of the server's username rule (the server decides). */
export function usernameProblem(name: string): string | null {
  if (name.length < 3 || name.length > 24) return "3–24 characters";
  if (!/^[A-Za-z]/.test(name)) return "must start with a letter";
  if (!/^[A-Za-z0-9_]+$/.test(name)) return "letters, digits and _ only";
  return null;
}

export function passwordProblem(pw: string): string | null {
  const n = [...pw].length;
  if (n < 8) return "at least 8 characters";
  if (n > 128) return "at most 128 characters";
  return null;
}

/** Reconnect delay: exponential from 0.5 s to 10 s with ±25 % jitter. */
export function backoffMs(attempt: number, random: () => number = Math.random): number {
  const base = Math.min(10_000, 500 * 2 ** Math.max(0, attempt));
  return Math.round(base * (0.75 + random() * 0.5));
}
