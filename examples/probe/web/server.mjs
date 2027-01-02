// The Node.js host of the page, on HOST and PORT. The `srvx` command would log every address, and
// that of a finished sign-in holds its code.
import { serve } from 'srvx';
import { staticMiddleware } from 'srvx/static';
import page from './dist/node/server/server.js';

serve({
  fetch: request => page.fetch(request),
  middleware: [staticMiddleware({ dir: new URL('dist/node/client', import.meta.url).pathname })],
});
