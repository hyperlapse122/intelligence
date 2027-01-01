import { cloudflare } from "@cloudflare/vite-plugin";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [
    {
      name: "workers-rs-wasm-module",
      enforce: "pre",
      transform(source, id) {
        if (id.endsWith("/build/index_bg.js")) {
          // Cloudflare's Vite plugin bundles WASM modules through a default import.
          return source.replace("import source wasmModule", "import wasmModule");
        }
      },
    },
    cloudflare({
      remoteBindings: process.env.INTELLIGENCE_REMOTE_BINDINGS === "1",
    }),
  ],
});
