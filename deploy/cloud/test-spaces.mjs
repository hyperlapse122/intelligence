import { verifyRuntime } from "./test-runtime.mjs";
import { stripTypeScriptTypes } from "node:module";
import { Miniflare } from "miniflare";
import { readFileSync, readdirSync } from "node:fs";
import { resolve } from "node:path";
import assert from "node:assert/strict";

const root = resolve(".cloudflare/output/v1/workers/default/bundle");
const paths = ["index.js", ...readdirSync(root+"/assets").map(name=>"assets/"+name)];
const flags = {compatibilityDate:"2026-12-17",compatibilityFlags:["nodejs_compat"]};
const client = stripTypeScriptTypes(readFileSync("space-client.ts","utf8"));
const consumer = `import {spaceClient} from "./space-client.js";
   export default {
     async fetch(request,env) {
       if(new URL(request.url).pathname==="/stream"){
         const user=spaceClient(env.AGENT,request.headers.get("Authorization"));
         return new Response(await user.stream("live",0));
       }
       if (new URL(request.url).pathname === "/channel") {
         const user = spaceClient(env.AGENT,request.headers.get("Authorization"));
         const row = await user.start("channel","test message");
         const cancelled = await user.cancel("channel",row.version);
         return Response.json(cancelled.run.status);
       }
       const result = await env.AGENT.execute(request.headers.get("Authorization"),await request.json());
       return Response.json(result);
     }
   }`;
const manifest = modules => ({mainModule:"index.js",modulesRoot:root,modules});
const bundle = Object.fromEntries(paths.map(path=>[path,{
  type:path.endsWith(".wasm")?"wasm":"esm",contents:readFileSync(resolve(root,path))}]));
bundle["fixture.js"]={type:"esm",contents:readFileSync("test-index-fixture.js","utf8")};
const mf = new Miniflare({workers:[
  {config:{...flags,name:"consumer",env:{AGENT:{type:"worker",worker:"harness"}},
    manifest:manifest({"index.js":{type:"esm",contents:consumer},"space-client.js":{type:"esm",contents:client}})}},
  {config:{...flags,name:"harness",manifest:{...manifest(bundle),mainModule:"fixture.js"},
    env:{AI_GATEWAY_ID:{type:"text",value:"intelligence"},AI_GATEWAY_TOKEN:{type:"text",value:"fixture"},
    CLOUDFLARE_ACCOUNT_ID:{type:"text",value:"0".repeat(32)},ARTIFACTS:{type:"r2",name:"test-artifacts"},STATE:{type:"d1",name:"test",id:"11111111-1111-4111-8111-111111111111"},
    TENANT_TOKENS:{type:"text",value:JSON.stringify({alice:"a".repeat(32),bob:"b".repeat(32)})},
    MODEL_ROUTES:{type:"text",value:JSON.stringify([
      {alias:"default",tenants:["*"],primary:{model:"test",max_tokens:2048},delegate:{model:"test",max_tokens:2048}},
      {alias:"plain",tenants:["alice"],tools:[],primary:{model:"reasoner",fallback:"anthropic/fixture",max_tokens:256,reasoning_effort:"medium"},delegate:{model:"test",max_tokens:128}}
    ])},OPENAI_MODEL:{type:"text",value:"test"},OPENAI_FALLBACK_MODEL:{type:"text",value:""}},
    exports:{RunDriver:{type:"durable-object",storage:"sqlite"},ConversationTimer:{type:"durable-object",storage:"sqlite"}}}}
]});
try {
  const db = await mf.getD1Database("STATE","harness");
  await db.exec(readFileSync("migrations/0001_m20270101_000001_baseline.sql","utf8").replaceAll("\n"," ").replaceAll(";",";\n").trim());
  const call = async (user,kind,params={}) => (await mf.dispatchFetch("https://local/",{
    method:"POST",headers:{Authorization:"Bearer "+user.repeat(32)},
    body:JSON.stringify({id:"same",kind,...params})
  })).json();
  await call("a","start",{id:"live",goal:"stream",route:"plain"});
  const live=async who=>(await mf.dispatchFetch("https://local/stream",{headers:{Authorization:"Bearer "+who.repeat(32)}})).text();
  assert.deepEqual(JSON.parse(await live("b")),{status:404});
  assert.deepEqual((await live("a")).trim().split("\n").map(JSON.parse),[{delta:"hello"},{status:200}]);
  assert.equal((await call("a","read",{id:"live"})).value.run.status.Completed,"hello");
  const queued={id:"live",messageId:"follow",content:"next"};
  assert.equal((await call("b","enqueue",queued)).status,404);
  assert.equal((await call("a","enqueue",queued)).value.position,0);
  assert.equal((await call("a","enqueue",queued)).value.position,0);
  assert.equal((await call("a","enqueue",{...queued,content:"edited"})).status,409);
  const prior=await call("a","read",{id:"live"});
  const resumed=await call("a","step",{id:"live",version:prior.value.version});
  assert.equal(resumed.value.run.inbox_cursor,1);
  assert.equal(resumed.value.run.messages.at(-1).content,"next");
  const a=await call("a","start",{goal:"private"});
  assert.equal(a.status,201);
  assert.equal((await call("x","read")).status,401);
  assert.equal((await call("b","read",{tenant:"alice"})).status,404);
  assert.equal((await call("b","cancel",{version:a.value.version})).status,404);
  for (const kind of ["approve","reject","retry","receipt","compact"]) {
    assert.equal((await call("b",kind,{version:a.value.version,output:"answer"})).status,404);
    assert.equal((await call("a",kind,{version:-1,output:"answer"})).status,400);
    assert.equal((await call("a",kind,{version:1,output:"answer"})).status,412);
  }
  const pending=await call("a","start",{id:"approval",goal:"Review"});
  const run=pending.value.run;
  run.status="Approval";
  run.pending=[{id:"tool",name:"skill_list",args:{}}];
  run.messages.push({role:"assistant",content:null,tool_calls:[{id:"tool",type:"function",function:{name:"skill_list",arguments:"{}"}}]});
  await db.prepare("UPDATE runs SET state=? WHERE tenant=? AND id=?").bind(JSON.stringify(run),"alice","approval").run();
  const claim = await call("a","approve",{id:"approval",version:0});
  assert.equal(claim.value.run.status,"External");
  assert.equal((await call("a","receipt",{id:"approval",version:1,output:"한".repeat(5500)})).status,413);
  const receipt = {id:"approval",version:claim.value.version,output:"완료"};
  const answered = await call("a","receipt",receipt);
  assert.equal(answered.value.run.messages.at(-1).content,"완료");
  assert.equal((await call("a","receipt",receipt)).status,412);
  const b=await call("b","start",{goal:"other"});
  assert.equal(b.status,201);
  assert.equal((await call("b","cancel",{version:b.value.version})).value.run.status,"Cancelled");
  assert.deepEqual((await call("a","read")).value,a.value);
  for (const key of ["a","b"]) {
    const channel = await mf.dispatchFetch("https://local/channel",{headers:{Authorization:"Bearer "+key.repeat(32)}});
    assert.equal(await channel.json(),"Cancelled");
  }
  console.log("Private Worker RPC and D1 isolation passed");
  await verifyRuntime(mf,db);
} finally { await mf.dispose(); }
