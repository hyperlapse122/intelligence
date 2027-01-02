import { createRouter } from '@tanstack/react-router';
import { createIsomorphicFn } from '@tanstack/react-start';
import { routeTree } from './routeTree.gen';

const nonce = createIsomorphicFn().server(() => ({ nonce: crypto.randomUUID() }));

export function getRouter() {
  return createRouter({ routeTree, ssr: nonce() });
}
declare module '@tanstack/react-router' {
  interface Register {
    router: ReturnType<typeof getRouter>;
  }
}
