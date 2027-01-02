import { runtimeTests } from "./test-runtime.mjs";
import { commandCall } from "./space-client.ts";
import { heldModel, until } from "../tests/model.mjs";
import { mockProviders, providerRoutes, providerTests, toolCall } from "../tests/providers.mjs";
import { memoryTests } from "../tests/memory.mjs";
import { sealedRunTests } from "../tests/sealed.mjs";
import { signInTests } from "../tests/sign-in.mjs";
import { authorization, createKey, registration, runKey } from "../tests/sign.mjs";
import { stripTypeScriptTypes } from "node:module";
import { Miniflare } from "miniflare";
import { execFileSync } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import { after, test } from "node:test";
import assert from "node:assert/strict";

const environment = "test";
const routes = ["default","plain"];
const root = resolve(".cloudflare/output/v1/workers/default/bundle");
const paths = ["index.js", ...readdirSync(root+"/assets").map(name=>"assets/"+name)];
const flags = {compatibilityDate:"2026-12-17",compatibilityFlags:["nodejs_compat"]};
const client = stripTypeScriptTypes(readFileSync("space-client.ts","utf8"));
const consumer = `import {commandCall,spaceClient} from "./space-client.js";
   import {authorization,runKey} from "./sign.js";
   export default {
     async fetch(request,env) {
       if(request.headers.has("X-Leave")){
         const signal=AbortSignal.timeout(300);
         await env.AGENT.fetch(new Request(request,{signal})).catch(()=>null);
         return new Response();
       }
       const who=JSON.parse(request.headers.get("X-Identity"));
       const sign=call=>authorization(who,call);
       const seal=async id=>id.startsWith("background")?undefined:runKey(who,id);
       const user=spaceClient(env.AGENT,sign,seal);
       const {pathname}=new URL(request.url);
       if(pathname.startsWith("/stream/")){
         return new Response(await user.stream(pathname.slice("/stream/".length),0));
       }
       if(pathname==="/leave"){
         await (await user.stream("unread",0)).cancel();
         return new Response();
       }
       if (pathname === "/channel") {
         const row = await user.start("channel","test message");
         const cancelled = await user.cancel("channel",row.version);
         await user.delete("channel",cancelled.version);
         await user.delete("channel",cancelled.version);
         return Response.json(cancelled.run.status);
       }
       const command=await request.json();
       const call=commandCall(command);
       const result = await env.AGENT.execute(call ? await sign(call) : "",command,await seal(command.id));
       return Response.json(result);
     }
   }`;
const manifest = modules => ({mainModule:"index.js",modulesRoot:root,modules});
const esm = contents => ({type:"esm",contents});
const bundle = Object.fromEntries(paths.map(path=>[path,{
  type:path.endsWith(".wasm")?"wasm":"esm",contents:readFileSync(resolve(root,path))}]));
bundle["fixture.js"]=esm(readFileSync("test-index-fixture.js","utf8"));
const model = heldModel();
const providers = mockProviders({
  held: model,
  // The gateway adds the stored key, so a request with a key of its own would bypass it.
  credentials(provider,headers) {
    const {authorization,"x-api-key":key,"anthropic-version":version}=headers;
    assert.deepEqual([authorization,key,version],[undefined,undefined,provider==="anthropic"?"2026-10-21":undefined]);
    assert.deepEqual(Object.entries(headers).filter(([name])=>name.startsWith("cf-aig-")).sort(),[
      ["cf-aig-authorization","Bearer gateway-token-4d1f"],["cf-aig-byok-alias","default"],
      ["cf-aig-collect-log","false"],["cf-aig-max-attempts","1"],["cf-aig-no-wholesale","true"],["cf-aig-skip-cache","true"]]);
  },
  reply: (goal,messages,body) => ({content:body.stream?"hello":"ok"}),
});
// Vectorize in this process, so that it outlives a restart of the Worker.
const index = {vectors:new Map(),upserts:[],deleted:[],waiting:[],most:50,
  // Vectorize answers first and shows a change some seconds later.
  settle() { for (const change of index.waiting.splice(0)) change(); },
  upsert([vector]) {
    assert.deepEqual([vector.values.length,vector.metadata],[768,undefined]);
    index.waiting.push(()=>index.vectors.set(vector.id,vector));
    return index.upserts.push(vector)>1;  // The acknowledgement of the first one gets lost.
  },
  deleteByIds(ids) {
    index.waiting.push(()=>ids.forEach(id=>index.vectors.delete(id)));
    return index.deleted.push(...ids)>1;
  },
  query({vector,namespace,topK}) {
    const size=v=>Math.hypot(...v);
    const near=[...index.vectors.values()].filter(v=>v.namespace===namespace).map(({id,values})=>
      ({id,score:values.reduce((sum,value,i)=>sum+value*vector[i],0)/size(values)/size(vector)}));
    near.sort((a,b)=>b.score-a.score);
    // An entry of another space and a repeated one must not reach a result.
    return {matches:[{id:"memory-999",score:0.99,metadata:{text:"foreign"}},...near.slice(0,Math.min(topK,index.most)),...near.slice(0,1)]};
  },
};
async function serve(request,response) {
  const [,service,method]=request.url.split("/");
  if (service!=="index") return providers.handle(request,response);
  let text="";
  for await (const chunk of request) text+=chunk;
  const result=index[method](JSON.parse(text));
  response.writeHead(result?200:500).end(JSON.stringify(result));
}
const provider = createServer(serve).listen(0,"127.0.0.1");
await once(provider,"listening");
const storage = mkdtempSync(tmpdir()+"/harness-worker-");
const logs = [];
const options = {resourcePersistencePath:storage,
  handleStructuredLogs:({message}) => { logs.push(message); console.log(message); },
  workers:[
  {config:{...flags,name:"consumer",env:{AGENT:{type:"worker",worker:"harness"}},
    manifest:manifest({"index.js":esm(consumer),"space-client.js":esm(client),
      "sign.js":esm(readFileSync("../tests/sign.mjs","utf8"))})}},
  {config:{...flags,name:"harness",manifest:{...manifest(bundle),mainModule:"fixture.js"},
    env:{AI_GATEWAY_ID:{type:"text",value:"intelligence"},AI_GATEWAY_TOKEN:{type:"text",value:"gateway-token-4d1f"},
    CLOUDFLARE_ACCOUNT_ID:{type:"text",value:"0".repeat(32)},ARTIFACTS:{type:"r2",name:"test-artifacts"},STATE:{type:"d1",name:"test",id:"11111111-1111-4111-8111-111111111111"},
    INTELLIGENCE_ENVIRONMENT:{type:"text",value:environment},
    MODEL_ROUTES:{type:"text",value:JSON.stringify([
      {alias:"default",tenants:["*"],primary:{provider:"openrouter",model:"test",max_tokens:2048},delegate:{provider:"openrouter",model:"test",max_tokens:2048}},
      {alias:"plain",tenants:["alpha_home","leaver_home"],tools:[],primary:{provider:"anthropic",model:"reasoner",max_tokens:256,reasoning_effort:"medium"},delegate:{provider:"openrouter",model:"test",max_tokens:128}},
      ...providerRoutes
    ])},INTELLIGENCE_EMBEDDING_MODEL:{type:"text",value:"embedder"},INDEX_REPAIR_CRON:{type:"text",value:"* * * * *"},
    TEST_MODEL:{type:"text",value:"http://127.0.0.1:"+provider.address().port}},
    exports:{RunDriver:{type:"durable-object",storage:"sqlite"},ConversationTimer:{type:"durable-object",storage:"sqlite"}}}}
]};
let mf = new Miniflare(options);

const host = {
  name:"Worker", environment, model, providers, index, secrets:["gateway-token-4d1f"],
  async connect() {
    host.db = await mf.getD1Database("STATE","harness");
    host.harness = await mf.getWorker("harness");
  },
  async restart() {
    execFileSync("pkill",["-KILL","-P",String(process.pid),"workerd"]);
    await mf.dispose();
    mf = new Miniflare(options);
    await host.connect();
  },
  async embedding(model="embedder") {
    options.workers[1].config.env.INTELLIGENCE_EMBEDDING_MODEL.value=model;
    await host.restart();
  },
  found: ({matches}) => matches.map(({metadata})=>metadata.key),
  repair: () => host.harness.scheduled({scheduledTime:new Date(),cron:"* * * * *"}),
  stream: async (who,id) => (await consume(who,"/stream/"+id)).text(),
  async expire() {
    const {outcome} = await host.harness.scheduled({scheduledTime:new Date(),cron:"*/5 * * * *"});
    assert.equal(outcome,"ok");
  },
  value: async sql => Object.values(await host.db.prepare(sql).first() ?? {})[0],
  async dump() {
    const {results} = await host.db.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE '\\_%' ESCAPE '\\'").all();
    const tables = results.map(({name}) => host.db.prepare(`SELECT * FROM "${name}"`).all());
    return JSON.stringify(await Promise.all(tables));
  },
  logs: () => logs.join("\n"),
  async sql(text) {
    for (const statement of text.split(/;\s*(?:\n|$)/).filter(Boolean)) await host.db.prepare(statement).run();
  },
  // The local runtime does not pass on a closed connection, so a Worker in between leaves instead.
  send:(path,init)=>init.signal ? mf.dispatchFetch("https://local"+path,{...init,headers:{...init.headers,"X-Leave":"1"}})
    : host.harness.fetch("https://internal"+path,init),
  async register(app) {
    const {secret,publicKey,seal}=await createKey();
    await host.sql(registration(app,"k1",publicKey,routes));
    return {app,environment,space:"home",routes,keyId:"k1",secret,seal};
  },
};
after(async () => {
  provider.close();
  await mf.dispose();
  rmSync(storage,{recursive:true});
});
await host.connect();
for (const file of readdirSync("migrations").sort()) {
  await host.sql(readFileSync("migrations/"+file,"utf8"));
}
const alpha = host.alpha = await host.register("alpha");
const beta = host.beta = await host.register("beta");

const consume = (who,path="/",init={}) =>
  mf.dispatchFetch("https://local"+path,{...init,headers:{"X-Identity":JSON.stringify(who)}});
const call = async (who,kind,params={}) =>
  (await consume(who,"/",{method:"POST",body:JSON.stringify({id:"same",kind,...params})})).json();

signInTests(host);
sealedRunTests(host);
providerTests(host);

test("private streams and queued messages stay in their space", async () => {
  await call(alpha,"start",{id:"live",goal:"stream",route:"plain"});
  const live=async who=>(await consume(who,"/stream/live")).text();
  assert.deepEqual(JSON.parse(await live(beta)),{status:404});
  assert.deepEqual((await live(alpha)).trim().split("\n").map(JSON.parse),[{delta:"hello"},{status:200}]);
  assert.equal((await call(alpha,"read",{id:"live"})).value.run.status.Completed,"hello");
  const queued={id:"live",messageId:"follow",content:"next"};
  assert.equal((await call(beta,"enqueue",queued)).status,404);
  assert.equal((await call(alpha,"enqueue",queued)).value.position,0);
  assert.equal((await call(alpha,"enqueue",queued)).value.position,0);
  assert.equal((await call(alpha,"enqueue",{...queued,content:"edited"})).status,409);
  const prior=await call(alpha,"read",{id:"live"});
  const resumed=await call(alpha,"step",{id:"live",version:prior.value.version});
  assert.equal(resumed.value.run.inbox_cursor,1);
  assert.equal(resumed.value.run.messages.at(-1).content,"next");

  // The reader leaves before the answer.
  const goal="held unread";
  await call(alpha,"start",{id:"unread",goal,route:"plain"});
  await consume(alpha,"/leave");
  await model.arrived(goal);
  model.answer(goal,"saved");
  await until(async()=>(await call(alpha,"read",{id:"unread"})).value.run.status.Completed==="saved","the unread answer");
});

test("private commands check the token, the space and the version", async () => {
  const a=await call(alpha,"start",{goal:"private"});
  assert.equal(a.status,201);
  assert.equal((await call({...alpha,keyId:"missing"},"read")).status,401);
  assert.equal((await call(beta,"read",{tenant:"alpha_home"})).status,404);
  assert.equal((await call(beta,"cancel",{version:a.value.version})).status,404);
  for (const kind of ["approve","reject","retry","receipt","compact"]) {
    assert.equal((await call(beta,kind,{version:a.value.version,output:"answer"})).status,404);
    assert.equal((await call(alpha,kind,{version:-1,output:"answer"})).status,400);
    assert.equal((await call(alpha,kind,{version:1,output:"answer"})).status,412);
  }
  const b=await call(beta,"start",{goal:"other"});
  assert.equal(b.status,201);
  assert.equal((await call(beta,"cancel",{version:b.value.version})).value.run.status,"Cancelled");
  assert.deepEqual((await call(alpha,"read")).value,a.value);
  for (const who of [alpha,beta]) {
    assert.equal(await (await consume(who,"/channel")).json(),"Cancelled");
  }
});

test("a command token does not fit another command", async () => {
  const {version}=(await call(alpha,"start",{id:"swapped",goal:"private"})).value;
  const command=(kind,output)=>({id:"swapped",kind,version,output});
  const token=await authorization(alpha,commandCall(command("steer","reviewed")));
  const key=await runKey(alpha,"swapped");
  for (const changed of [command("cancel"),command("steer","replaced")]) {
    assert.equal((await host.harness.execute(token,changed,key)).status,401);
  }
  const done=await host.harness.execute(token,command("steer","reviewed"),key);
  assert.equal(done.value.run.messages[1].content,"reviewed");
});

test("a sealed run cannot be driven without its app", async () => {
  await call(alpha,"start",{id:"sealed",goal:"private"});
  assert.equal((await call(alpha,"drive",{id:"sealed"})).status,409);
});

test("an approved call takes one bounded receipt", async () => {
  const pending=await call(alpha,"start",{id:"background",goal:"Review",background:true});
  const run=pending.value.run;
  run.status="Approval";
  run.pending=[{id:"tool",name:"skill_list",args:{}}];
  run.messages.push({role:"assistant",content:null,tool_calls:[{id:"tool",type:"function",function:{name:"skill_list",arguments:"{}"}}]});
  await host.db.prepare("UPDATE runs SET state=? WHERE tenant=? AND id=?").bind(JSON.stringify(run),"alpha_home","background").run();
  const claim = await call(alpha,"approve",{id:"background",version:0});
  assert.equal(claim.value.run.status,"External");
  assert.equal((await call(alpha,"receipt",{id:"background",version:1,output:"한".repeat(5500)})).status,413);
  const receipt = {id:"background",version:claim.value.version,output:"완료"};
  const answered = await call(alpha,"receipt",receipt);
  assert.equal(answered.value.run.messages.at(-1).content,"완료");
  assert.equal((await call(alpha,"receipt",receipt)).status,412);
});

runtimeTests(host);
memoryTests(host);

test("memory without an embedding model is found by its words", async () => {
  await host.embedding("");
  const embeddings=()=>providers.calls.filter(({path})=>path==="embeddings").length;
  const before=embeddings();
  assert.ok(before>0);
  providers.script("words",{tool_calls:[toolCall("memory_put",{key:"plain",value:"A red Orchid"}),
    toolCall("memory_search",{query:"red ORCHID"})]},{content:"done"});
  await host.sql("INSERT INTO memory(tenant,key,value) VALUES('beta_home','foreign','red orchid')");
  const {version}=(await call(alpha,"start",{id:"words",goal:"words"})).value;
  const step=async (kind,version)=>(await call(alpha,kind,{id:"words",version})).value;
  const waiting=await step("step",version);
  const approved=await step("approve",waiting.version);
  const written=await step("step",approved.version);
  const found=await step("step",written.version);
  const {count,matches}=JSON.parse(found.run.messages.at(-1).content);
  assert.equal(count,1);
  assert.deepEqual([matches[0].score,matches[0].metadata],[1,{key:"plain",text:"A red Orchid"}]);
  const repair=await host.repair();
  assert.equal(repair.outcome,"ok");
  assert.equal(embeddings(),before);
});

test("wrong model routes name their variable in the log", async t => {
  const setting=options.workers[1].config.env.MODEL_ROUTES, {value}=setting;
  t.after(()=>{setting.value=value;return host.restart();});
  setting.value="nonsense-5e";
  await host.restart();
  assert.equal((await call(alpha,"start",{id:"unrouted",goal:"private"})).status,500);
  assert.match(host.logs(),/MODEL_ROUTES/);
  assert.doesNotMatch(host.logs(),/nonsense-5e/);
});
