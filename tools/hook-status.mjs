import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';
import { randomUUID } from 'node:crypto';
import assert from 'node:assert/strict';
const child=spawn('codex.exe',['app-server','--listen','stdio://'],{windowsHide:true,stdio:['pipe','pipe','ignore']});
const live=process.argv[2]==='--live';
const project=process.env.PET_HOOK_PROJECT;
if(live)assert(project,'Run the scoped hooks_live test to select an isolated QA project');
const timer=setTimeout(()=>child.kill(),live?95000:15000);
const runs=[];
let ended=false;
const lines=createInterface({input:child.stdout})[Symbol.asyncIterator]();
const send=msg=>child.stdin.write(JSON.stringify(msg)+'\n');
async function read() {
    const {done,value}=await lines.next();assert(!done,'App Server exited');
    const msg=JSON.parse(value);
    if (msg.method==='hook/completed') runs.push(msg.params.run);
    if (msg.method==='turn/completed') {
      assert.equal(msg.params.turn.status,'completed');
      ended=true;
    }
    if (msg.method && msg.id!=null) {
      send({id:msg.id,error:{code:-32601,message:'No tools or approvals in Pet check'}});
    }
    return msg;
}
async function call(id,method,params) {
  send({id,method,params});
  for(;;) {
    const msg=await read();
    if(msg.id===id){assert(!msg.error,'RPC failed: '+method);return msg.result}
  }
}
try {
  await call(1,'initialize',{clientInfo:{name:'haiyue_pet_check',version:'1.0'},capabilities:{experimentalApi:true}});
  send({method:'initialized',params:{}});
  const {data}=await call(2,'hooks/list',{cwds:[live?project:process.cwd()]});
  const all=data.flatMap(row=>row.hooks);
  const pet=all.filter(h=>h.command?.endsWith(' --codex-hook'));
  for(const h of pet) console.log(h.eventName,h.trustStatus,'enabled='+h.enabled,'timeout='+h.timeoutSec);
  console.log('Pet hooks:',pet.length);
  assert.equal(pet.length,6);
  if(live){
    if(!pet.every(h=>h.enabled && h.trustStatus==='trusted')){
      console.log('PENDING review in /hooks. No turn submitted.');process.exitCode=3;
    } else {
      const {thread}=await call(3,'thread/start',{ephemeral:true,cwd:project,sandbox:'read-only',approvalPolicy:'never',environments:[]});
      await call(4,'turn/start',{threadId:thread.id,input:[{type:'text',text:'Reply only with '+randomUUID().slice(0,8)+'. No tools, no files.',text_elements:[]}]});
      while(!ended) await read();
      console.log('Hook notifications',runs.map(r=>r.eventName+'='+r.status).join(', '));
      await delay(750);
    }
  }
} finally {clearTimeout(timer); child.stdin.end(); child.kill()}
