import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwind from "@tailwindcss/vite";

import { version } from "./package.json";

export default defineConfig({
  base: "./",
  plugins: [
    react(),
    tailwind(),
    {
      name: "deployment-version",
      generateBundle() {
        this.emitFile({ type: "asset", fileName: "version.json", source: JSON.stringify({ version }) });
      },
    },
  ],
});
