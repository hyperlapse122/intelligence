import { bindings, defineConfig } from 'cf/config';

export default defineConfig({
  worker: {
    name: 'probe-web',
    compatibilityDate: '2026-12-17',
    compatibilityFlags: ['nodejs_compat'],
    entrypoint: '@tanstack/react-start/server-entry',
    env: { API: bindings.worker({ worker: 'probe-worker' }) },
  },
});
