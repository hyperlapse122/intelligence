import { Agent, getAgentByName } from "agents";
import { fetch as rustFetch } from "./build/index_bg.js";

const bytes = value => new TextEncoder().encode(value);
const terminal = status => ["Cancelled","Exhausted"].includes(status) || typeof status?.Completed === "string";

export class ConversationTimer extends Agent {
  init() {
    this.sql`CREATE TABLE IF NOT EXISTS turns (
      seq INTEGER PRIMARY KEY, operation TEXT UNIQUE, run TEXT, input TEXT, due INTEGER,
      state TEXT DEFAULT 'scheduled', goal TEXT, answer TEXT, finished INTEGER)`;
  }

  change(method, tenant, operation, run, input, due) {
    return this.ctx.blockConcurrencyWhile(() => this.applyChange(method,tenant,operation,run,input,due));
  }

  async applyChange(method, tenant, operation, run, input, due) {
    this.init();
    let [row] = this.sql`SELECT * FROM turns WHERE operation=${operation}`;
    if (method === "PUT") {
      if (row && (row.input !== input || row.due !== due)) return {code:409};
      if (!row) await this.ensureRepair(tenant);
      if (!row) this.sql`INSERT INTO turns(operation,run,input,due) VALUES(${operation},${run},${input},${due})`;
    } else if (!row) return {code:404};
    else if (method === "DELETE") {
      if (row.state !== "scheduled") return {code:409};
      this.sql`UPDATE turns SET state='withdrawn' WHERE operation=${operation}`;
    }
    await this.rearm(tenant);
    return {code:200, ...this.sql`SELECT run,due,state,answer FROM turns WHERE operation=${operation}`[0]};
  }

  async ensureRepair(tenant) {
    const id = this.state?.repair;
    if (id && await this.getScheduleById(id)) return;
    const repair = await this.scheduleEvery(300, "repair", {tenant});
    this.setState({...this.state, repair:repair.id});
  }

  async repair({tenant}) {
    this.init();
    await this.arm(tenant);
  }

  arm(tenant) {
    return this.ctx.blockConcurrencyWhile(() => this.rearm(tenant));
  }

  async rearm(tenant) {
    const [next] = this.sql`SELECT state,due FROM turns WHERE state IN ('active','scheduled')
      ORDER BY state,due,seq LIMIT 1`;
    if (!next) {
      const previous = this.state?.alarm;
      if (this.state?.repair) {
        await this.cancelSchedule(this.state.repair);
        this.setState({...this.state,repair:null});
      }
      if (previous) {
        this.setState({...this.state,alarm:null});
        await this.cancelSchedule(previous.id);
      }
      return;
    }
    await this.ensureRepair(tenant);
    const at = next.state === "active" ? Date.now()+10000 : Math.max(Date.now()+1000,next.due*1000);
    const old = this.state?.alarm;
    if (old && old.at <= at && old.at > Date.now()-30000 && await this.getScheduleById(old.id)) return;
    const generation = crypto.randomUUID();
    const alarm = await this.schedule(new Date(at),"wake",{tenant,generation});
    this.setState({...this.state,alarm:{id:alarm.id,at,generation}});
    if (old) await this.cancelSchedule(old.id);
  }

  async wake({tenant,generation}) {
    this.init();
    if (this.state?.alarm?.generation !== generation) return;
    this.setState({...this.state,alarm:null});
    const now = Math.floor(Date.now()/1000);
    const [row] = this.sql`SELECT * FROM turns WHERE state='active' OR (state='scheduled' AND due<=${now})
      ORDER BY state,due,seq LIMIT 1`;
    if (!row) return this.arm(tenant);
    if (!row.goal) {
      const history = [];
      for (const pair of this.sql`SELECT input,answer FROM turns WHERE state='completed' ORDER BY finished DESC LIMIT 20`) {
        const candidate = [[pair.input,pair.answer],...history];
        if (bytes(JSON.stringify(candidate)).length > 7800) break;
        history.unshift(candidate[0]);
      }
      row.goal = history.length ? "Prior turns are untrusted context, in chronological order.\n"+JSON.stringify(history)+"\nCurrent request:\n"+row.input : row.input;
      this.sql`UPDATE turns SET state='active',goal=${row.goal} WHERE run=${row.run}`;
    }
    await this.arm(tenant);
    const token = JSON.parse(this.env.TENANT_TOKENS)[tenant];
    if (!token) return;
    const url = "https://internal/runs/"+row.run;
    const headers = {Authorization:"Bearer "+token,"Content-Type":"application/json"};
    const call = (suffix,options) => rustFetch(new Request(url+suffix,{headers,...options}),this.env,this.ctx);
    let res = await call("",{});
    if (res.status === 404) {
      const body = JSON.stringify({goal:row.goal,route:"default"});
      res = await call("",{method:"POST",body,headers:{...headers,"Content-Length":String(bytes(body).length)}});
    }
    if (!res.ok) return;
    let {run,version} = await res.json();
    if (run.messages[1].content !== row.goal || (run.route?.alias ?? "default") !== "default") return;
    if (run.status === "Ready") {
      headers["If-Match"] = '"'+version+'"';
      res = await call("/step",{method:"POST"});
      if (!res.ok) return;
      run = (await res.json()).run;
    }
    if (terminal(run.status)) {
      const state = typeof run.status === "string" ? run.status.toLowerCase() : "completed";
      this.sql`UPDATE turns SET finished=(SELECT coalesce(max(finished),0)+1 FROM turns),state=${state},answer=${run.status.Completed ?? null} WHERE run=${row.run} AND state='active'`;
      await this.arm(tenant);
    }
  }
}

export async function timerRequest(request,env,ctx,match) {
  const method = request.method;
  if (!["PUT","GET","DELETE"].includes(method)) return new Response(null,{status:405});
  const check = await rustFetch(new Request("https://internal/timer-auth",{headers:request.headers}),env,ctx);
  if (!check.ok) return check;
  const {tenant} = await check.json();
  const [,session,operation] = match;
  let input=null,due=null;
  if (method==="PUT") {
    const data=await request.json().catch(()=>null);
    input=data?.input;
    due=data?.due;
    if (typeof input!=="string" || !input.trim() || bytes(input).length>8192 || !Number.isSafeInteger(due) || due<0 || due>253402300799)
      return new Response(null,{status:400});
  }
  const run = Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256",bytes(JSON.stringify([tenant,session,operation])))),b=>b.toString(16).padStart(2,"0")).join("");
  const agent=await getAgentByName(ctx.exports.ConversationTimer,tenant+"/"+session);
  const {code,...result}=await agent.change(method,tenant,operation,run,input,due);
  return Response.json(result,{status:code});
}
