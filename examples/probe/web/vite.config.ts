import { cloudflare } from '@cloudflare/vite-plugin';
import { tanstackStart } from '@tanstack/react-start/plugin/vite';
import react from '@vitejs/plugin-react';
import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';

// One app, built once for each host.
const target = process.env.TARGET;
if (target !== 'node' && target !== 'cloudflare') throw new Error('Set TARGET to node or cloudflare');
const api = target === 'node' ? './src/api.node.ts' : './src/api.cloudflare.ts';

export default defineConfig({
  resolve: { alias: { '#api': fileURLToPath(new URL(api, import.meta.url)) } },
  build: { outDir: `dist/${target}` },
  // The Node server then needs nothing but its own folder.
  ssr: target === 'node' ? { noExternal: true } : undefined,
  plugins: [target === 'cloudflare' && cloudflare({ viteEnvironment: { name: 'ssr' } }), tanstackStart(), react()],
});
