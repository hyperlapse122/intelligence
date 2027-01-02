import { runtimeTests } from "./test-runtime.mjs";
import { commandCall } from "./space-client.ts";
import { signInTests } from "../tests/sign-in.mjs";
import { authorization, createKey, registration } from "../tests/sign.mjs";
import { stripTypeScriptTypes } from "node:module";
import { Miniflare } from "miniflare";
import { readFileSync, readdirSync } from "node:fs";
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
   import {authorization} from "./sign.js";
   export default {
     async fetch(request,env) {
       const sign=call=>authorization(JSON.parse(request.headers.get("X-Identity")),call);
       const user=spaceClient(env.AGENT,sign);
       if(new URL(request.url).pathname==="/stream"){
         return new Response(await user.stream("live",0));
       }
       if (new URL(request.url).pathname === "/channel") {
         const row = await user.start("channel","test message");
         const cancelled = await user.cancel("channel",row.version);
         return Response.json(cancelled.run.status);
       }
       const command=await request.json();
       const call=commandCall(command);
       const result = await env.AGENT.execute(call ? await sign(call) : "",command);
       return Response.json(result);
     }
   }`;
const manifest = modules => ({mainModule:"index.js",modulesRoot:root,modules});
const esm = contents => ({type:"esm",contents});
const bundle = Object.fromEntries(paths.map(path=>[path,{
  type:path.endsWith(".wasm")?"wasm":"esm",contents:readFileSync(resolve(root,path))}]));
bundle["fixture.js"]=esm(readFileSync("test-index-fixture.js","utf8"));
const mf = new Miniflare({workers:[
  {config:{...flags,name:"consumer",env:{AGENT:{type:"worker",worker:"harness"}},
    manifest:manifest({"index.js":esm(consumer),"space-client.js":esm(client),
      "sign.js":esm(readFileSync("../tests/sign.mjs","utf8"))})}},
  {config:{...flags,name:"harness",manifest:{...manifest(bundle),mainModule:"fixture.js"},
    env:{AI_GATEWAY_ID:{type:"text",value:"intelligence"},AI_GATEWAY_TOKEN:{type:"text",value:"fixture"},
    CLOUDFLARE_ACCOUNT_ID:{type:"text",value:"0".repeat(32)},ARTIFACTS:{type:"r2",name:"test-artifacts"},STATE:{type:"d1",name:"test",id:"11111111-1111-4111-8111-111111111111"},
    INTELLIGENCE_ENVIRONMENT:{type:"text",value:environment},
    MODEL_ROUTES:{type:"text",value:JSON.stringify([
      {alias:"default",tenants:["*"],primary:{model:"test",max_tokens:2048},delegate:{model:"test",max_tokens:2048}},
      {alias:"plain",tenants:["alpha_home","leaver_home"],tools:[],primary:{model:"reasoner",fallback:"anthropic/fixture",max_tokens:256,reasoning_effort:"medium"},delegate:{model:"test",max_tokens:128}}
    ])},OPENAI_MODEL:{type:"text",value:"test"},OPENAI_FALLBACK_MODEL:{type:"text",value:""}},
    exports:{RunDriver:{type:"durable-object",storage:"sqlite"},ConversationTimer:{type:"durable-object",storage:"sqlite"}}}}
]});

const host = {
  name:"Worker", environment,
  async sql(text) {
    for (const statement of text.split(/;\s*(?:\n|$)/).filter(Boolean)) await host.db.prepare(statement).run();
  },
  send:(path,init)=>host.harness.fetch("https://internal"+path,init),
  async register(app) {
    const {secret,publicKey}=await createKey();
    await host.sql(registration(app,"k1",publicKey,routes));
    return {app,environment,space:"home",routes,keyId:"k1",secret};
  },
};
after(() => mf.dispose());
host.db = await mf.getD1Database("STATE","harness");
host.harness = await mf.getWorker("harness");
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

test("private streams and queued messages stay in their space", async () => {
  await call(alpha,"start",{id:"live",goal:"stream",route:"plain"});
  const live=async who=>(await consume(who,"/stream")).text();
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
  for (const changed of [command("cancel"),command("steer","replaced")]) {
    assert.equal((await host.harness.execute(token,changed)).status,401);
  }
  const done=await host.harness.execute(token,command("steer","reviewed"));
  assert.equal(done.value.run.messages[1].content,"reviewed");
});

test("an approved call takes one bounded receipt", async () => {
  const pending=await call(alpha,"start",{id:"approval",goal:"Review"});
  const run=pending.value.run;
  run.status="Approval";
  run.pending=[{id:"tool",name:"skill_list",args:{}}];
  run.messages.push({role:"assistant",content:null,tool_calls:[{id:"tool",type:"function",function:{name:"skill_list",arguments:"{}"}}]});
  await host.db.prepare("UPDATE runs SET state=? WHERE tenant=? AND id=?").bind(JSON.stringify(run),"alpha_home","approval").run();
  const claim = await call(alpha,"approve",{id:"approval",version:0});
  assert.equal(claim.value.run.status,"External");
  assert.equal((await call(alpha,"receipt",{id:"approval",version:1,output:"한".repeat(5500)})).status,413);
  const receipt = {id:"approval",version:claim.value.version,output:"완료"};
  const answered = await call(alpha,"receipt",receipt);
  assert.equal(answered.value.run.messages.at(-1).content,"완료");
  assert.equal((await call(alpha,"receipt",receipt)).status,412);
});

runtimeTests(host);
