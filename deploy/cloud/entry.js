import { WorkerEntrypoint } from "cloudflare:workers";
import { timerRequest } from "./timers.js";
export { ConversationTimer } from "./timers.js";
import { Agent, getAgentByName } from "agents";
import { fetch as rustFetch } from "./build/index_bg.js";

export class RunDriver extends Agent {
  async start(job, traceId) {
    this.setState({ traceId });
    await this.schedule(1, "advance", job, { idempotent: true });
  }

  async advance(job) {
    const { tenant, id } = job;
    const token = JSON.parse(this.env.TENANT_TOKENS)[tenant];
    if (typeof token !== "string") {
      return;
    }
    const headers = { Authorization: "Bearer " + token };
    if (this.state?.traceId) headers["X-Trace-Id"] = this.state.traceId;
    const url = "https://internal/runs/" + id;
    const snapshot = await rustFetch(new Request(url, { headers }), this.env, this.ctx);
    if (!snapshot.ok) throw new Error("Cannot load run");
    const { run, version } = await snapshot.json();
    if (run.status !== "Ready") {
      if (!run.status?.Completed) return;
      const pending=await rustFetch(new Request(url+"/pending",{headers}),this.env,this.ctx);
      if (!pending.ok || !(await pending.json()).queued) return;
    }
    headers["If-Match"] = '"' + version + '"';
    const response = await rustFetch(new Request(url + "/step", {
      method: "POST", headers
    }), this.env, this.ctx);
    if (!response.ok && ![409, 412].includes(response.status)) throw new Error("Step failed");
    if (response.ok) {
      const {run}=await response.json();
      if (run.status!=="Ready" && !run.status?.Completed) return;
    }
    await this.schedule(response.ok ? 1 : 10, "advance", job);
  }
}

export default class Intelligence extends WorkerEntrypoint {
  async scheduled() {
    const tokens = Object.values(JSON.parse(this.env.TENANT_TOKENS));
    let failures = 0;
    // One row per space per tick, with at most four embedding requests in flight.
    for (let i = 0; i < tokens.length; i += 4) {
      const jobs = tokens.slice(i, i+4).map(async token => {
        const request = new Request("https://internal/index-repair", {
          method:"POST",headers:{Authorization:"Bearer "+token}
        });
        const result = await rustFetch(request,{...this.env,INDEX_JOB:true},this.ctx);
        if (!result.ok) throw new Error("Index repair failed");
      });
      const results = await Promise.allSettled(jobs);
      failures += results.filter(r => r.status === "rejected").length;
    }
    if (failures) throw new Error("Index repair incomplete");
  }

  // Private Service Binding calls use the same Rust authorization as the host.
  stream(authorization, id, version) {
    if (typeof id !== "string" || !/^[a-zA-Z0-9_-]{1,64}$/.test(id) ||
        !Number.isSafeInteger(version) || version < 0 || version > 0xffffffff) {
      throw new TypeError("Invalid stream request");
    }
    const {env,ctx} = this;
    const encoder = new TextEncoder();
    return new ReadableStream({
      type:"bytes",
      start(controller) {
        const send = event => controller.enqueue(encoder.encode(JSON.stringify(event)+"\n"));
        const sink = {async emit(delta) {send({delta});}};
        const request = new Request("https://internal/runs/"+id+"/step", {
          method:"POST",headers:{Authorization:authorization,"If-Match":'"'+version+'"'}
        });
        ctx.waitUntil(rustFetch(request,{...env,RUN_STREAM:sink},ctx).then(response => {
          send({status:response.status});
          controller.close();
        }).catch(() => controller.error(new Error("Stream interrupted"))));
      }
    });
  }

  async execute(authorization, command) {
    const id = command?.id;
    if (typeof id !== "string" || !/^[a-zA-Z0-9_-]{1,64}$/.test(id)) {
      return {status:400};
    }
    const headers = {Authorization:authorization, "Content-Type":"application/json"};
    let path = "/runs/"+id;
    let method = "POST";
    let body;
    switch (command.kind) {
      case "enqueue":
        path += "/enqueue";
        body=JSON.stringify({message_id:command.messageId,content:command.content});
        break;
      case "start":
        body = JSON.stringify({goal:command.goal, route:command.route ?? "default"});
        break;
      case "read": method = "GET"; break;
      case "drive": path += "/drive"; break;
      case "step": case "approve":
      case "reject":
      case "retry":
      case "compact":
      case "steer": case "receipt":
      case "cancel":
        if (!Number.isSafeInteger(command.version) || command.version < 0 || command.version > 0xffffffff) return {status:400};
        if (command.kind === "receipt" || command.kind === "steer") {
          if (typeof command.output !== "string") return {status:400};
          if (new TextEncoder().encode(command.output).length > 16384) return {status:413};
          body = command.output;
          headers["Content-Type"] = "text/plain;charset=UTF-8";
        }
        headers["If-Match"] = '"'+command.version+'"';
        path += "/" + command.kind;
        break;
      default: return {status:400};
    }
    if (body !== undefined) headers["Content-Length"] = String(new TextEncoder().encode(body).length);
    const response = await this.fetch(new Request("https://internal"+path,{method,headers,body}));
    return {status:response.status, value:await response.json().catch(()=>null)};
  }

  async fetch(request) {
    const {env,ctx} = this;
    const timer = /^\/conversations\/([a-zA-Z0-9_-]{1,64})\/timers\/([a-zA-Z0-9_-]{1,64})$/.exec(new URL(request.url).pathname);
    if (timer) return timerRequest(request,env,ctx,timer);
    const match = /^\/runs\/([a-zA-Z0-9_-]{1,64})\/drive$/.exec(new URL(request.url).pathname);
    if (!match || request.method !== "POST") return rustFetch(request, env, ctx);
    const id = match[1];
    const check = await rustFetch(new Request("https://internal/runs/" + id, {
      headers: request.headers
    }), env, ctx);
    if (!check.ok) return check;
    const auth = request.headers.get("Authorization");
    const [tenant] = Object.entries(JSON.parse(env.TENANT_TOKENS))
      .find(([, token]) => "Bearer " + token === auth);
    const driver = await getAgentByName(ctx.exports.RunDriver, tenant + "/" + id);
    const traceId = check.headers.get("X-Trace-Id");
    await driver.start({ tenant, id }, traceId);
    return new Response(null, { status: 202, headers: { "X-Trace-Id": traceId } });
  }
};
