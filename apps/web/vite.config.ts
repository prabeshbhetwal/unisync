import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwind from "@tailwindcss/vite";

import { version } from "./package.json";

// The relay is user-hosted, so any HTTPS origin and local HTTP must stay reachable.
const csp = [
  "default-src 'self'",
  "script-src 'self'",
  "style-src 'self' 'unsafe-inline'",
  "img-src 'self' data: blob:",
  "media-src 'self' blob:",
  "font-src 'self' data:",
  "connect-src 'self' https: http://localhost:* http://127.0.0.1:* http://[::1]:*",
  "object-src 'none'",
  "base-uri 'none'",
  "form-action 'self'",
].join("; ");

export default defineConfig({
  base: "./",
  plugins: [
    react(),
    tailwind(),
    {
      name: "appearance-before-paint",
      transformIndexHtml: {
        // Keep this classic script out of the module bundle so it can run before styles.
        order: "post",
        handler: (_html, { server }) => {
          const themeScript = {
            tag: "script",
            attrs: { src: "./theme.js" },
            injectTo: "head-prepend" as const,
          };
          // The dev server needs inline scripts.
          if (server) return [themeScript];
          return [
            {
              tag: "meta",
              attrs: { "http-equiv": "Content-Security-Policy", content: csp },
              injectTo: "head-prepend",
            },
            themeScript,
          ];
        },
      },
    },
    {
      name: "deployment-version",
      generateBundle() {
        this.emitFile({ type: "asset", fileName: "version.json", source: JSON.stringify({ version }) });
      },
    },
  ],
});
