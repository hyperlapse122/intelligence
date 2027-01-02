import { createRootRoute, HeadContent, Outlet, Scripts } from '@tanstack/react-router';
import favicon from '../../../../../assets/logos/favicon.svg?url';
import styles from '../styles.css?url';

export const Route = createRootRoute({
  headers: ({ ssr }) => ({
    'Cache-Control': 'no-store',
    'Content-Security-Policy':
      `default-src 'self'; script-src 'self' 'nonce-${ssr?.nonce}'; img-src 'self' data:; ` +
      "object-src 'none'; base-uri 'none'; frame-ancestors 'none'",
    // The API checks the Origin of a form, and a stricter policy would hide it.
    'Referrer-Policy': 'same-origin',
    'X-Content-Type-Options': 'nosniff',
  }),
  head: () => ({
    meta: [
      { charSet: 'utf-8' },
      { name: 'viewport', content: 'width=device-width, initial-scale=1' },
      { title: 'Intelligence Probe' },
    ],
    links: [
      { rel: 'stylesheet', href: styles },
      { rel: 'icon', type: 'image/svg+xml', href: favicon },
    ],
  }),
  component: () => (
    <html lang="ko">
      <head>
        <HeadContent />
      </head>
      <body>
        <Outlet />
        <Scripts />
      </body>
    </html>
  ),
});
