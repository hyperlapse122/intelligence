// Miniflare-only entrypoint. Requests reach only the model in the process of the tests.
import Harness, { ConversationTimer as Timer } from "./index.js";
export { RunDriver } from "./index.js";

/** The name of a session chooses what happens to a deletion before it reaches the turn. */
export class ConversationTimer extends Timer {
  async forget(run) {
    if (this.name.endsWith("/overtaken")) {
      await this.env.STATE.prepare("UPDATE runs SET version=version+1 WHERE id=?").bind(run).run();
    }
    if (this.name.endsWith("/interrupted") && !this.interrupted) {
      this.interrupted = true;
      throw new Error("Simulated stop");
    }
    return super.forget(run);
  }
}

const network = globalThis.fetch;
// `model` is the address of the model in the process of the tests.
const upstream = model => async request => {
  const base = "https://gateway.ai.cloudflare.com/v1/" + "0".repeat(32) + "/intelligence/";
  if (request.redirect !== "manual" || !request.url.startsWith(base)) throw new Error("Unexpected upstream policy");
  return network(new Request(model + "/" + request.url.slice(base.length), request));
};

const index = model => {
  const ask = async (method, body) => {
    const response = await network(model + "/index/" + method, {method:"POST", body:JSON.stringify(body)});
    if (!response.ok) throw new Error("Simulated lost acknowledgement");
    return response.json();
  };
  return {
    upsert: vectors => ask("upsert", vectors),
    deleteByIds: ids => ask("deleteByIds", ids),
    query: (vector, options) => ask("query", {vector:[...vector], ...options}),
  };
};

export default class TestHarness extends Harness {
  constructor(ctx, env) {
    super(ctx, env);
    globalThis.fetch = upstream(env.TEST_MODEL);
  }
  async scheduled(event) {
    return super.scheduled.call({env:{...this.env,SEARCH:index(this.env.TEST_MODEL)},ctx:this.ctx},event);
  }
  async fetch(request) {
    return super.fetch.call({env:{...this.env,SEARCH:index(this.env.TEST_MODEL)},ctx:this.ctx},request);
  }
}
