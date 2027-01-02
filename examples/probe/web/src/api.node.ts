/** The API inside the company network, over the address in `API_URL`. */
export function api(path: string, init: RequestInit): Promise<Response> {
  return fetch(new URL(path, process.env.API_URL), init);
}
