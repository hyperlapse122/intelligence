import { env } from 'cloudflare:workers';

/** The API Worker, over its service binding. */
export function api(path: string, init: RequestInit): Promise<Response> {
  return env.API.fetch(new URL(path, 'https://api'), init);
}
