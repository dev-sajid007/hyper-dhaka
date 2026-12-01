import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { startGame } from "./game";
import { AuthClient } from "./network/auth";
import { clientSettings, fetchPublicConfig } from "./network/config";
import { AuthScreen } from "./ui/AuthScreen";
import { Hud } from "./ui/Hud";
import { HudStore } from "./ui/hudStore";
import "./styles.css";

const canvas = document.getElementById("game");
const hudRoot = document.getElementById("hud-root");
const nameplateLayer = document.getElementById("nameplates");
if (!(canvas instanceof HTMLCanvasElement) || !hudRoot || !nameplateLayer) {
  throw new Error("missing #game canvas, #hud-root or #nameplates");
}

const hud = new HudStore();
const root = createRoot(hudRoot);
const showHud = () =>
  root.render(
    <StrictMode>
      <Hud store={hud} />
    </StrictMode>,
  );

async function boot(): Promise<void> {
  const settings = clientSettings();
  showHud();
  const config = await fetchPublicConfig(settings.apiBase).catch((err: unknown) => {
    hud.set({ connection: "error", detail: `cannot reach server at ${settings.apiBase}` });
    throw err;
  });
  const auth = new AuthClient(settings.apiBase);
  // Resume a previous sign-in silently; otherwise ask.
  const resumed = config.auth.accounts && (await auth.restore().catch(() => false));
  if (!resumed) {
    await new Promise<void>((done) =>
      root.render(
        <StrictMode>
          <AuthScreen auth={auth} options={config.auth} onSignedIn={done} />
        </StrictMode>,
      ),
    );
    showHud();
  }
  await startGame(canvas as HTMLCanvasElement, hud, { settings, config, auth, nameplateLayer: nameplateLayer! });
}

boot().catch((err: unknown) => {
  console.error("failed to start game", err);
  if (hud.get().connection !== "error") hud.set({ connection: "error", detail: String(err) });
});
