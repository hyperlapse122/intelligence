import { WorkerEntrypoint } from "cloudflare:workers";
import { timerRequest } from "./timers.js";
export { ConversationTimer } from "./timers.js";
import { Agent, getAgentByName } from "agents";
import { fetch as rustFetch } from "./build/index_bg.js";
import { commandCall } from "./space-client.ts";

// A command as the HTTP request that its token was signed for.
function commandRequest(authorization, {method,path,version,body}) {
  const headers = {Authorization:authorization};
  if (version !== undefined) headers["If-Match"] = '"'+version+'"';
  if (body !== undefined) headers["Content-Length"] = String(new TextEncoder().encode(body).length);
  return new Request("https://internal"+path,{method,headers,body});
}

export class RunDriver extends Agent {
  async start(id, grant, traceId) {
    this.setState({ grant, traceId });
    await this.schedule(1, "advance", {id}, { idempotent: true });
  }

  async advance(job) {
    // Rust checks the key behind the grant again on every call.
    const env = {...this.env, GRANT:this.state.grant};
    const headers = {"X-Trace-Id":this.state.traceId};
    const url = "https://internal/runs/" + job.id;
    const snapshot = await rustFetch(new Request(url, { headers }), env, this.ctx);
    if (snapshot.status === 401) return;
    if (!snapshot.ok) throw new Error("Cannot load run");
    const { run, version } = await snapshot.json();
    if (run.status !== "Ready") {
      if (!run.status?.Completed) return;
      const pending=await rustFetch(new Request(url+"/pending",{headers}),env,this.ctx);
      if (!pending.ok || !(await pending.json()).queued) return;
    }
    headers["If-Match"] = '"' + version + '"';
    const response = await rustFetch(new Request(url + "/step", {
      method: "POST", headers
    }), env, this.ctx);
    if (response.status === 401) return;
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
    const request = new Request("https://internal/index-repair",{method:"POST"});
    const result = await rustFetch(request,{...this.env,INDEX_JOB:true},this.ctx);
    if (!result.ok) throw new Error("Index repair incomplete");
  }

  // Private Service Binding calls use the same Rust authorization as the host.
  stream(authorization, id, version) {
    const call = commandCall({kind:"step",id,version});
    if (!call) throw new TypeError("Invalid stream request");
    const {env,ctx} = this;
    const encoder = new TextEncoder();
    return new ReadableStream({
      type:"bytes",
      start(controller) {
        const send = event => controller.enqueue(encoder.encode(JSON.stringify(event)+"\n"));
        const sink = {async emit(delta) {send({delta});}};
        const request = commandRequest(authorization,call);
        ctx.waitUntil(rustFetch(request,{...env,RUN_STREAM:sink},ctx).then(response => {
          send({status:response.status});
          controller.close();
        }).catch(() => controller.error(new Error("Stream interrupted"))));
      }
    });
  }

  async execute(authorization, command) {
    const call = command && commandCall(command);
    if (!call) return {status:400};
    const response = await this.fetch(commandRequest(authorization,call));
    return {status:response.status, value:await response.json().catch(()=>null)};
  }

  async fetch(request) {
    const {env,ctx} = this;
    const {pathname} = new URL(request.url);
    const timer = /^\/conversations\/([a-zA-Z0-9_-]{1,64})\/timers\/([a-zA-Z0-9_-]{1,64})$/.exec(pathname);
    if (timer) return timerRequest(request,env,ctx,timer);
    const match = /^\/runs\/([a-zA-Z0-9_-]{1,64})\/drive$/.exec(pathname);
    const response = await rustFetch(request, env, ctx);
    if (!match || request.method !== "POST" || !response.ok) return response;
    const {space,grant} = await response.json();
    const driver = await getAgentByName(ctx.exports.RunDriver, space + "/" + match[1]);
    const traceId = response.headers.get("X-Trace-Id");
    await driver.start(match[1], grant, traceId);
    return new Response(null, { status: 202, headers: { "X-Trace-Id": traceId } });
  }
};
