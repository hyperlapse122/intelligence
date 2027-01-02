import { api } from '#api';

// What proves who asks, and where from. A device talks to the API itself, so its headers stop here.
const CARRIED = ['cookie', 'origin', 'content-type', 'cf-access-jwt-assertion', 'cf-connecting-ip', 'x-forwarded-for'];

/** Sends a request of the browser on to the API, which decides everything. */
export async function forward(request: Request, path: string): Promise<Response> {
  const headers = new Headers();
  for (const name of CARRIED) {
    const value = request.headers.get(name);
    if (value !== null) headers.set(name, value);
  }
  const reads = request.method === 'GET' || request.method === 'HEAD';
  const body = reads ? undefined : await request.arrayBuffer();
  return api(path, { method: request.method, headers, body, redirect: 'manual' });
}
