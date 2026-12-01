// Sign-in / registration form shown before the game starts.
import { useState, type FormEvent } from "react";
import type { AuthConfig } from "@hyper-dhaka/game-types";
import { AuthFailure, passwordProblem, usernameProblem, type AuthClient } from "../network/auth";

type Mode = "login" | "register";

export function AuthScreen({ auth, options, onSignedIn }: { auth: AuthClient; options: AuthConfig; onSignedIn: () => void }) {
  const [mode, setMode] = useState<Mode>("login");
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const run = async (fn: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await fn();
      onSignedIn();
    } catch (e) {
      setError(e instanceof AuthFailure ? e.message : "something went wrong; try again");
      setBusy(false);
    }
  };

  const submit = (ev: FormEvent) => {
    ev.preventDefault();
    if (mode === "register") {
      const problem = usernameProblem(username) ?? passwordProblem(password);
      if (problem) {
        setError(`${usernameProblem(username) ? "Username" : "Password"}: ${problem}`);
        return;
      }
    }
    const creds = { username: username.trim(), password };
    void run(() => (mode === "login" ? auth.login(creds) : auth.register(creds)));
  };

  return (
    <div className="auth">
      <div className="auth-card">
        <h1>Hyper Dhaka</h1>
        {options.accounts ? (
          <>
            <div className="tabs" role="tablist">
              {(["login", "register"] as const).map((m) => (
                <button
                  key={m}
                  type="button"
                  role="tab"
                  aria-selected={mode === m}
                  className={mode === m ? "active" : ""}
                  onClick={() => {
                    setMode(m);
                    setError(null);
                  }}
                >
                  {m === "login" ? "Sign in" : "Create account"}
                </button>
              ))}
            </div>
            <form onSubmit={submit}>
              <label>
                Username
                <input
                  name="username"
                  autoComplete="username"
                  value={username}
                  maxLength={24}
                  required
                  autoFocus
                  onChange={(e) => setUsername(e.target.value)}
                />
              </label>
              <label>
                Password
                <input
                  name="password"
                  type="password"
                  autoComplete={mode === "login" ? "current-password" : "new-password"}
                  value={password}
                  maxLength={128}
                  required
                  onChange={(e) => setPassword(e.target.value)}
                />
              </label>
              {mode === "register" ? <p className="rules">3–24 letters, digits or _ · password of 8+ characters</p> : null}
              <button type="submit" className="primary" disabled={busy}>
                {busy ? "…" : mode === "login" ? "Sign in" : "Create account"}
              </button>
            </form>
          </>
        ) : (
          <p className="rules">Accounts are not enabled on this server.</p>
        )}
        {options.guests ? (
          <button type="button" className="guest" disabled={busy} onClick={() => void run(() => auth.guest())}>
            Play as guest <span>(development)</span>
          </button>
        ) : null}
        {!options.accounts && !options.guests ? <p className="error">This server accepts no sign-ins.</p> : null}
        {error ? (
          <p className="error" role="alert">
            {error}
          </p>
        ) : null}
      </div>
    </div>
  );
}
