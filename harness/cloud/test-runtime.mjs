import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { test } from "node:test";
import { until as eventually } from "../tests/model.mjs";
import { longest } from "../tests/providers.mjs";
import { authorization, createKey } from "../tests/sign.mjs";

const assistant=items=>({role:"assistant",content:null,tool_calls:items.map(({id,name,args})=>({id,type:"function",function:{name,arguments:JSON.stringify(args)}}))});
const runId=parts=>createHash("sha256").update(JSON.stringify(parts)).digest("hex");

/** Background runs, which the harness drives and these tests edit. Later tests use the fixtures and counters of earlier ones, so they run in order. */
export function runtimeTests(host) {
  async function request(path,{method="GET",body,version,status=200,who=host.alpha}={}) {
    const payload=typeof body==="string"?body:JSON.stringify(body);
    const headers={Authorization:await authorization(who,{method,path,version,body:payload}),
      "Content-Type":"application/json","X-Trace-Id":"b".repeat(32)};
    if(version!==undefined) headers["If-Match"]='"'+version+'"';
    const response=await host.send(path,{method,headers,body:payload});
    assert.equal(response.status,status,path);
    if(status===202)assert.equal(response.headers.get("X-Trace-Id"),headers["X-Trace-Id"]);
    return response.json().catch(()=>null);
  }
  const post=(path,body,version,status=200)=>request(path,{method:"POST",body,version,status});
  const create=(id,goal)=>post("/runs/"+id,{goal,route:"default",background:true},undefined,201);
  const save=(id,run)=>host.db.prepare("UPDATE runs SET state=? WHERE tenant=? AND id=?").bind(JSON.stringify(run),"alpha_home",id).run();
  const until=(path,done,who)=>eventually(async()=>{
    const view=await request(path,{who});
    return done(view)&&view;
  },path,30);

  test("revised goals, routes and compaction keep their checks", async () => {
    const original=await create("steering","first");
    const changed=await post("/runs/steering/steer","replacement",original.version);
    assert.equal(changed.run.messages[1].content,"replacement");
    await post("/runs/steering/steer","stale",original.version,412);
    await post("/runs/route",{goal:"test",route:"unlisted",background:true},undefined,403);
    const compact=await create("compact","compact");
    for(const id of ["first","second"]){
      compact.run.messages.push(assistant([{id,name:"memory_get",args:{key:"note"}}]),{role:"tool",tool_call_id:id,content:"value"});
    }
    await save("compact",compact.run);
    const updated=await post("/runs/compact/compact",undefined,compact.version);
    assert.equal(updated.run.omitted_messages,2);
    assert.equal(updated.run.messages.at(-1).tool_call_id,"second");
    updated.run.route.primary.model="stale";
    await save("compact",updated.run);
    await post("/runs/compact/step",undefined,updated.version,403);
    assert.equal((await request("/runs/compact")).version,updated.version);

  });

  test("a driven run stops at an approval and takes its receipt", async () => {
    const {run}=await create("receipt","list skills");
    run.pending=[{id:"one",name:"artifact_get",args:{key:"missing"}},{id:"two",name:"skill_list",args:{}}];
    run.messages.push(assistant(run.pending));
    await save("receipt",run);
    await post("/runs/receipt/drive",undefined,undefined,202);
    const review=await until("/runs/receipt",v=>v.run.status==="Approval");
    assert.equal(review.run.messages.at(-1).content,"Artifact not found");
    await post("/runs/receipt/compact",undefined,review.version,409);
    assert.deepEqual(await request("/runs/receipt"),review);
    const claim=await post("/runs/receipt/approve",undefined,review.version);
    const resumed=await post("/runs/receipt/receipt","[]",claim.version);
    assert.equal(resumed.run.messages.at(-1).content,"[]");
    await post("/runs/receipt/cancel",undefined,resumed.version);

  });

  test("model requests refuse redirects", async () => {
    host.providers.script("redirect",{status:307,headers:{Location:"https://invalid.example/"}});
    const initial=await post("/runs/redirect",{goal:"redirect",route:"plain",background:true},undefined,201);
    const final=await post("/runs/redirect/step",undefined,initial.version);
    assert.equal(final.run.status.Failed,"Upstream returned HTTP 307");
    assert.equal(host.providers.of("redirect").length,1);
  });

  test("index repair serves registered apps only and search stays in its space", async () => {
    const memory=await create("memory","rank");
    memory.run.pending=[{id:"write",name:"memory_put",args:{key:"memo",value:"first"}},
                        {id:"find",name:"memory_search",args:{query:"memo"}}];
    memory.run.status="Approval";
    memory.run.messages.push(assistant(memory.run.pending));
    await save("memory",memory.run);
    await host.db.prepare("INSERT INTO memory(rowid,tenant,key,value) VALUES(999,'beta_home','memo','private')").run();
    const approved=await post("/runs/memory/approve",undefined,memory.version);
    const written=await post("/runs/memory/step",undefined,approved.version);
    assert.equal(written.run.status,"Ready");
    const [lost,repeated]=host.index.upserts;
    assert.equal(repeated.id,lost.id);
    await host.db.prepare("UPDATE memory SET embedding_model=NULL,value='current' WHERE tenant='alpha_home' AND key='memo'").run();
    await host.db.prepare("UPDATE memory SET embedding_model='embedder',embedding_width=768 WHERE tenant='beta_home'").run();
    await host.db.prepare("INSERT INTO memory(tenant,key,value) VALUES('removed_home','memo','old')").run();
    for (const path of ["/index-repair","/expire"]) {
      assert.equal((await host.send(path,{method:"POST"})).status,401);
    }
    const repair=await host.harness.scheduled({scheduledTime:new Date(),cron:"* * * * *"});
    assert.equal(repair.outcome,"ok");
    assert.equal((await host.db.prepare("SELECT embedding_model FROM memory WHERE tenant='removed_home'").first()).embedding_model,null);
    assert.equal((await host.db.prepare("SELECT embedding_model FROM memory WHERE tenant='alpha_home' AND key='memo'").first()).embedding_model,"embedder");
    host.index.settle();
    const ranked=await post("/runs/memory/step",undefined,written.version);
    assert.equal(ranked.run.status,"Ready");
    const results=JSON.parse(ranked.run.messages.at(-1).content);
    assert.equal(results.count,1);
    assert.deepEqual(results.matches[0].metadata,{key:"memo",text:"current"});
  });

  test("index repair needs a registered key of the app, not the key of the writer", async t => {
    const {public_key}=await host.db.prepare("SELECT public_key FROM app_keys WHERE app='alpha'").first();
    const register=id=>host.sql(`INSERT INTO app_keys (app, id, public_key) VALUES ('alpha', '${id}', '${public_key}')`);
    const unregister=()=>host.sql("DELETE FROM app_keys WHERE app='alpha'");
    t.after(async()=>{await unregister();await register("k1");});
    const repaired=async()=>{
      await host.sql("UPDATE memory SET embedding_model=NULL WHERE tenant='alpha_home' AND key='memo'");
      const repair=await host.harness.scheduled({scheduledTime:new Date(),cron:"* * * * *"});
      assert.equal(repair.outcome,"ok");
      return (await host.db.prepare("SELECT embedding_model FROM memory WHERE tenant='alpha_home' AND key='memo'").first()).embedding_model;
    };
    await unregister();
    assert.equal(await repaired(),null);
    await register("k2");
    assert.equal(await repaired(),"embedder");
  });

  test("a conversation keeps the longest answer and goes on", async () => {
    const path="/conversations/book/timers/";
    host.providers.script("write a book",{content:longest()});
    for (const [id,input] of [["one","write a book"],["two","and then"]]) await request(path+id,{method:"PUT",body:{input,due:1}});
    await until(path+"two",view=>view.state==="completed");
    assert.ok((await request(path+"one")).answer===longest());
  });

  test("conversation timers keep their terms, owner and result", async () => {
    const path="/conversations/session/timers/";
    const put=(id,body,status=200)=>request(path+id,{method:"PUT",body,status});
    await request(path+"later",{who:{...host.alpha,keyId:"missing"},status:401});
    const later={input:"later",due:Math.floor(Date.now()/1000)+3600};
    const row=await put("later",later);
    assert.deepEqual(await put("later",later),row);
    await put("later",{...later,input:"changed"},409);
    await request(path+"routeless",{method:"PUT",body:later,who:{...host.alpha,routes:[]},status:403});
    const id=runId(["alpha_home","session","first"]);
    const first=await create(id,"first");
    await post("/runs/"+id+"/cancel",undefined,first.version);
    assert.equal((await put("first",{input:"first",due:1})).run,id);
    assert.equal((await request(path+"later",{method:"DELETE"})).state,"withdrawn");
    await until(path+"first",v=>v.state==="cancelled");
    await request(path+"first",{who:host.beta,status:404});
  });

  test("a timer path that is not stored is not found", async () => {
    const body={input:"remind",due:1900000000};
    for(const path of ["user.name/timers/remind","session/timers/daily.report","session/timers/"+"a".repeat(65),
      "a".repeat(65)+"/timers/remind","session/timers/remind/","session/timers/remind/more","session/timers/","session/timers"]) {
      for(const init of [{method:"PUT",body},{method:"GET"},{method:"DELETE"}]) {
        assert.deepEqual(await request("/conversations/"+path,{...init,status:404}),{error:"Route not found"});
      }
    }
  });

  test("a timer accepts a body without a length", async () => {
    const path="/conversations/streamed/timers/later";
    const body=JSON.stringify({input:"later",due:1900000000});
    const response=await host.send(path,{method:"PUT",body:new Blob([body]).stream(),duplex:"half",
      headers:{Authorization:await authorization(host.alpha,{method:"PUT",path,body})}});
    assert.equal(response.status,200);
    assert.equal((await response.json()).state,"scheduled");
  });

  test("a timer of a removed key frees its session", async () => {
    const old=await host.register("leaked");
    const {secret,publicKey}=await createKey();
    const next={...old,keyId:"k2",secret};
    await host.sql(`INSERT INTO app_keys (app, id, public_key) VALUES ('leaked', 'k2', '${publicKey}')`);
    const timers="/conversations/session/timers/";
    const due=Math.floor(Date.now()/1000)+5;
    const run="/runs/"+runId(["leaked_home","session","mine"]);
    const settled=await request(run,{method:"POST",body:{goal:"mine",route:"default",background:true},who:next,status:201});
    await request(run+"/cancel",{method:"POST",version:settled.version,who:next});
    await request(timers+"stolen",{method:"PUT",body:{input:"stolen",due},who:old});
    await request(timers+"mine",{method:"PUT",body:{input:"mine",due},who:next});
    await host.sql("DELETE FROM app_keys WHERE app = 'leaked' AND id = 'k1'");

    await until(timers+"mine",view=>view.state==="cancelled",next);
    assert.equal((await request(timers+"stolen",{who:next})).state,"stopped");
    assert.equal((await request(timers+"stolen",{method:"DELETE",who:next})).state,"withdrawn");
  });

  test("deleting the run of a timer clears its turn and an expired run frees the next turn", async () => {
    const path="/conversations/ended/timers/";
    const put=(id,due)=>request(path+id,{method:"PUT",body:{input:"held "+id,due}});
    const {run}=await put("first",1);
    host.model.answer("held first","first answer");
    await until(path+"first",v=>v.answer==="first answer");
    const {version}=await request("/runs/"+run);
    await request("/runs/"+run,{method:"DELETE",version:version-1,status:412});
    assert.equal((await request(path+"first")).answer,"first answer");
    await request("/runs/"+run,{method:"DELETE",version,status:204});
    await request("/runs/"+run,{status:404});
    const cleared=await request(path+"first");
    assert.deepEqual([cleared.state,cleared.answer],["deleted",null]);

    const expired=await put("second",1);
    await host.model.arrived("held second");
    await put("third",2);
    await host.sql(`UPDATE runs SET expires=1 WHERE id='${expired.run}'`);
    host.model.answer("held second","too late");
    host.model.answer("held third","third answer");
    await until(path+"third",v=>v.answer==="third answer");
    assert.equal((await request(path+"second")).state,"expired");
    await request("/runs/"+expired.run,{method:"DELETE",version:0,status:204});
    assert.equal((await request(path+"second")).state,"deleted");
  });

  const answered=async(session)=>{
    const turn="/conversations/"+session+"/timers/only";
    const {run}=await request(turn,{method:"PUT",body:{input:"held "+session,due:1}});
    host.model.answer("held "+session,"the answer");
    await until(turn,v=>v.answer==="the answer");
    return {turn,run:"/runs/"+run,version:(await request("/runs/"+run)).version};
  };

  test("a change of a timer run cannot overtake its deletion", async () => {
    const {turn,run,version}=await answered("overtaken");
    await request(run,{method:"DELETE",version,status:204});
    await request(run,{status:404});
    assert.equal((await request(turn)).state,"deleted");
  });

  test("a repeated delete finishes one that stopped before the turn was cleared", async () => {
    const {turn,run,version}=await answered("interrupted");
    await assert.rejects(request(run,{method:"DELETE",version}),/Simulated stop/);
    await request(run,{status:404});
    assert.equal((await request(turn)).state,"completed");
    await request(run,{method:"DELETE",version,status:204});
    const {state,answer}=await request(turn);
    assert.deepEqual([state,answer],["deleted",null]);
  });

  test("deleting the run of a stopped timer clears its turn", async () => {
    const old=await host.register("quitter");
    const {secret,publicKey}=await createKey();
    const next={...old,keyId:"k2",secret};
    await host.sql(`INSERT INTO app_keys (app, id, public_key) VALUES ('quitter', 'k2', '${publicKey}')`);
    const path="/conversations/session/timers/stuck";
    const turn={method:"PUT",body:{input:"held stuck",due:1}};
    const run="/runs/"+(await request(path,{...turn,who:old})).run;
    await host.model.arrived("held stuck");
    host.model.lose("held stuck");
    await until(run,view=>view.run.status==="Unknown",next);
    await host.sql("DELETE FROM app_keys WHERE app = 'quitter' AND id = 'k1'");
    await until(path,view=>view.state==="stopped",next);
    const {version}=await request(run,{who:next});
    await request(run,{method:"DELETE",version,who:next,status:204});
    assert.equal((await request(path,{who:next})).state,"deleted");
    await request(path,{...turn,who:next,status:409});
    assert.equal(host.model.count("held stuck"),1);
  });

  test("a removed key stops saved work until a new key renews it", async () => {
    const old=await host.register("leaver");
    const {secret,publicKey}=await createKey();
    const next={...old,keyId:"k2",secret};
    await host.sql(`INSERT INTO app_keys (app, id, public_key) VALUES ('leaver', 'k2', '${publicKey}')`);
    const timers="/conversations/session/timers/";
    const turn={method:"PUT",body:{input:"first",due:Math.floor(Date.now()/1000)+5}};
    const timerRun="/runs/"+runId(["leaver_home","session","first"]);
    const goal=body=>({method:"POST",body:{...body,background:true},who:next,status:201});
    // The run of the timer is settled already, so that a wake only has to read it.
    const settled=await request(timerRun,goal({goal:"first",route:"default"}));
    await request(timerRun+"/cancel",{method:"POST",version:settled.version,who:next});
    const driven=await request("/runs/driven",goal({goal:"answer",route:"plain"}));
    await request("/runs/alive",goal({goal:"answer",route:"plain"}));
    // A lease keeps both drivers waiting until the key is gone, however slow the machine is.
    const lease=until=>host.sql(`UPDATE runs SET lease_until=${until} WHERE id IN ('driven','alive')`);
    await lease("unixepoch()+600");
    const drive={method:"POST",status:202};
    await request(timers+"first",{...turn,who:old});
    await request("/runs/driven/drive",{...drive,who:old});
    await request("/runs/alive/drive",{...drive,who:next});
    await host.sql("DELETE FROM app_keys WHERE app = 'leaver' AND id = 'k1'");
    await lease("NULL");

    // The driver that started later has a live key and finishes. The earlier one does nothing.
    await until("/runs/alive",view=>view.run.status.Completed==="ok",next);
    await until(timers+"first",view=>view.state==="stopped",next);
    assert.deepEqual(await request("/runs/driven",{who:next}),driven);

    await request("/runs/driven/drive",{...drive,who:next});
    await until("/runs/driven",view=>view.run.status.Completed==="ok",next);
    assert.equal((await request(timers+"first",{who:next})).state,"stopped");
    await request(timers+"first",{...turn,who:next});
    await until(timers+"first",view=>view.state==="cancelled",next);
  });
}
