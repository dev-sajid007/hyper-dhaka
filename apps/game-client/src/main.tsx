import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { startGame } from "./game";
import { Hud } from "./ui/Hud";
import { HudStore } from "./ui/hudStore";
import "./styles.css";

const canvas = document.getElementById("game");
const hudRoot = document.getElementById("hud-root");
if (!(canvas instanceof HTMLCanvasElement) || !hudRoot) throw new Error("missing #game canvas or #hud-root");

const hud = new HudStore();
createRoot(hudRoot).render(
  <StrictMode>
    <Hud store={hud} />
  </StrictMode>,
);

startGame(canvas, hud).catch((err: unknown) => {
  console.error("failed to start game", err);
  if (hud.get().connection !== "error") hud.set({ connection: "error", detail: String(err) });
});
