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
  const base = "https://gateway.ai.cloudflare.com/v1/" + "0".repeat(32) + "/intelligence/openai/";
  if (request.redirect !== "manual" || request.headers.get("cf-aig-byok-alias") !== "default" ||
      request.headers.get("cf-aig-authorization") !== "Bearer fixture") {
    throw new Error("Unexpected upstream policy");
  }
  if (request.url === base.replace("/openai/", "/compat/") + "chat/completions") {
    const body=await request.json();
    if(body.model!=="anthropic/fixture" || "tools" in body) throw new Error("Invalid fallback");
    return Response.json({model:body.model,choices:[{message:{role:"assistant",content:"ok"}}]});
  }
  if (request.url === base + "chat/completions") {
    const body = await request.json();
    if (body.messages[1].content.startsWith("held ")) {
      return network(model,{method:"POST",body:JSON.stringify(body)});
    }
    if (body.stream) return new Response('data: {"choices":[{"delta":{"content":"hello"}}]}\n\ndata: {"choices":[{"delta":{},"finish_reason":"stop"}]}\n\ndata: [DONE]\n\n',{headers:{"Content-Type":"text/event-stream"}});
    if(body.messages[1].content==="switch") return new Response(null,{status:503});
    if (body.messages.at(-1).content === "redirect") {
      return Response.redirect("https://invalid.example/", 307);
    }
    if (body.model !== "reasoner" || body.reasoning_effort !== "medium" ||
        body.max_completion_tokens !== 256 || "tools" in body || "max_tokens" in body) {
      throw new Error("Unexpected completion settings");
    }
    return Response.json({model:body.model,choices:[{message:{role:"assistant",content:"ok"}}],usage:{total_tokens:8}});
  }
  if (request.url !== base + "embeddings") throw new Error("Unexpected upstream call");
  return Response.json({data: [{embedding: Array(768).fill(0.25)}]});
};

let attempts = 0;
let written;
const SEARCH = {
  async upsert([vector]) {
    attempts++;
    if (vector.namespace !== "alpha_home" || vector.values.length !== 768 || vector.metadata) {
      throw new Error("Unexpected vector payload");
    }
    if (attempts === 1) {
      written = vector.id;
      throw new Error("Simulated lost acknowledgement");
    }
    if (vector.id !== written) throw new Error("Changed vector ID on retry");
  },
  async query(_, options) {
    if (attempts !== 3 || options.namespace !== "alpha_home") throw new Error("Invalid index retry");
    return {matches: [
      {id:"memory-999",score:0.99,metadata:{text:"foreign"}},
      {id:written,score:0.8,metadata:{text:"stale"}},
      {id:written,score:0.7}
    ]};
  }
};

export default class TestHarness extends Harness {
  constructor(ctx, env) {
    super(ctx, env);
    globalThis.fetch = upstream(env.TEST_MODEL);
  }
  async scheduled(event) {
    return super.scheduled.call({env:{...this.env,SEARCH},ctx:this.ctx},event);
  }
  async fetch(request) {
    return super.fetch.call({env:{...this.env, SEARCH},ctx:this.ctx},request);
  }
}
