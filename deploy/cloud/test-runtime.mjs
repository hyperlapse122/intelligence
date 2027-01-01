import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { setTimeout as delay } from "node:timers/promises";

export async function verifyRuntime(mf,db) {
  const harness=await mf.getWorker("harness");
  async function request(path,{method="GET",body,version,status=200,token="a"}={}) {
    const headers={Authorization:"Bearer "+token.repeat(32),"Content-Type":"application/json","X-Trace-Id":"b".repeat(32)};
    if(version!==undefined) headers["If-Match"]='"'+version+'"';
    const payload=typeof body==="string"?body:JSON.stringify(body);
    if(payload) headers["Content-Length"]=String(Buffer.byteLength(payload));
    const response=await harness.fetch("https://internal"+path,{method,headers,body:payload});
    assert.equal(response.status,status,path);
    if(status===202)assert.equal(response.headers.get("X-Trace-Id"),headers["X-Trace-Id"]);
    return response.json().catch(()=>null);
  }
  const post=(path,body,version,status=200)=>request(path,{method:"POST",body,version,status});
  const create=(id,goal)=>post("/runs/"+id,{goal,route:"default"},undefined,201);
  const save=(id,run)=>db.prepare("UPDATE runs SET state=? WHERE tenant=? AND id=?").bind(JSON.stringify(run),"alice",id).run();
  const original=await create("steering","first");
  const changed=await post("/runs/steering/steer","replacement",original.version);
  assert.equal(changed.run.messages[1].content,"replacement");
  await post("/runs/steering/steer","stale",original.version,412);
  async function until(path,done) {
    const deadline=Date.now()+15000;
    while(Date.now()<deadline){
      const view=await request(path);
      if(done(view)) return view;
      await delay(100);
    }
    throw new Error("Timed out waiting for "+path);
  }
  await post("/runs/route",{goal:"test",route:"unlisted"},undefined,403);
  const compact=await create("compact","compact");
  const assistant=items=>({role:"assistant",content:null,tool_calls:items.map(({id,name,args})=>({id,type:"function",function:{name,arguments:JSON.stringify(args)}}))});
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

  for (const goal of ["answer","switch","redirect"]) {
    const path="/runs/"+goal;
    const initial=await post(path,{goal,route:"plain"},undefined,201);
    const final=await post(path+"/step",undefined,initial.version);
    if (goal!=="redirect") assert.equal(final.run.status.Completed,"ok");
    else assert.equal(final.run.status.Failed,"Run effect failed");
  }
  console.log("BYOK request policy, tool-free routing and redirect handling passed");

  const memory=await create("memory","rank");
  memory.run.pending=[{id:"write",name:"memory_put",args:{key:"memo",value:"first"}},
                      {id:"find",name:"memory_search",args:{query:"memo"}}];
  memory.run.status="Approval";
  memory.run.messages.push(assistant(memory.run.pending));
  await save("memory",memory.run);
  await db.prepare("INSERT INTO memory(rowid,tenant,key,value) VALUES(999,'bob','memo','private')").run();
  const approved=await post("/runs/memory/approve",undefined,memory.version);
  const written=await post("/runs/memory/step",undefined,approved.version);
  assert.equal(written.run.status,"Ready");
  await db.prepare("UPDATE memory SET indexed=0,value='current' WHERE tenant='alice' AND key='memo'").run();
  await db.prepare("UPDATE memory SET indexed=1 WHERE tenant='bob'").run();
  await harness.scheduled({scheduledTime:Date.now(),cron:"* * * * *"});
  assert.equal((await db.prepare("SELECT indexed FROM memory WHERE tenant='alice' AND key='memo'").first()).indexed,1);
  const ranked=await post("/runs/memory/step",undefined,written.version);
  assert.equal(ranked.run.status,"Ready");
  const results=JSON.parse(ranked.run.messages.at(-1).content);
  assert.equal(results.count,1);
  assert.deepEqual(results.matches[0].metadata,{key:"memo",text:"current"});
  console.log("D1 memory recovery and tenant-scoped ranking passed");

  const path="/conversations/session/timers/";
  const put=(id,body,status=200)=>request(path+id,{method:"PUT",body,status});
  await request(path+"later",{token:"x",status:401});
  const later={input:"later",due:Math.floor(Date.now()/1000)+3600};
  const row=await put("later",later);
  assert.deepEqual(await put("later",later),row);
  await put("later",{...later,input:"changed"},409);
  const id=createHash("sha256").update(JSON.stringify(["alice","session","first"])).digest("hex");
  const first=await create(id,"first");
  await post("/runs/"+id+"/cancel",undefined,first.version);
  assert.equal((await put("first",{input:"first",due:1})).run,id);
  assert.equal((await request(path+"later",{method:"DELETE"})).state,"withdrawn");
  await until(path+"first",v=>v.state==="cancelled");
  await request(path+"first",{token:"b",status:404});
  console.log("Compaction, approval, receipt and timer contracts passed");
}
