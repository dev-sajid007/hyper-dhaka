import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [react()],
  server: {
    host: process.env.VITE_HOST ?? "localhost",
    port: 5173,
    strictPort: true,
  },
  preview: { port: 4173 },
  build: {
    target: "es2022",
    chunkSizeWarningLimit: 6000,
  },
});
