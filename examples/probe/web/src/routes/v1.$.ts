import { createFileRoute } from '@tanstack/react-router';
import { forward } from '../forward';

export const Route = createFileRoute('/v1/$')({
  server: {
    handlers: {
      ANY: ({ request }) => {
        const { pathname, search } = new URL(request.url);
        return forward(request, pathname + search);
      },
    },
  },
});
