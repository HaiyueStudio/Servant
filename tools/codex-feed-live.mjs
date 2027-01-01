// Isolated read-only live task. Forward only verified lifecycle metadata from this App Server.
import {spawn,spawnSync} from 'node:child_process';
import {createInterface} from 'node:readline';
import {randomUUID} from 'node:crypto';
import {realpathSync} from 'node:fs';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import assert from 'node:assert/strict';

const root=process.env.PET_FEED_LIVE_ROOT;
const exe=process.env.PET_FEED_LIVE_BIN;
assert(root && exe);
const project=join(root,'A');
const child=spawn('codex.exe',['app-server','--listen','stdio://'],{windowsHide:true,cwd:project,stdio:['pipe','pipe','ignore']});
const pending=new Map(), threads=new Map(), done=new Map(), active=new Set();
let seq=0, peak=0, verified=false;
const marker=randomUUID().slice(0,8);
const deadline=AbortSignal.timeout(95000);
deadline.addEventListener('abort',()=>child.kill());
const send=m=>child.stdin.write(JSON.stringify(m)+'\n');
function call(method,params) {
  const id=++seq;
  return new Promise((resolve,reject)=>{
    pending.set(id,{resolve,reject,method});send({method,id,params});
  });
}
function relay(key,turn,hook_event_name){
  const cwd=threads.get(key); assert(cwd && turn);
  const r=spawnSync(exe,['--codex-hook'],{cwd,windowsHide:true,timeout:4000,encoding:'utf8',
    env:{...process.env,LOCALAPPDATA:root},input:JSON.stringify({cwd,session_id:key,turn_id:turn,hook_event_name})});
  assert(r.status===0&&r.stdout.trim()==='{}');
}
child.once('exit',()=>{for(const p of pending.values())p.reject(new Error('App Server closed'));});
createInterface({input:child.stdout}).on('line',line=>{
  const {id,method,params:p,result,error}=JSON.parse(line);
  if(id!=null){
    if(method){send({id,error:{code:-32601,message:'No tools or approvals'}});return}
    const req=pending.get(id);if(!req)return;
    pending.delete(id);if(error)req.reject(new Error(req.method+' failed '+error.code));else req.resolve(result);
    return;
  }
  if(!threads.has(p?.threadId))return;
  const k=p.threadId;
  if(method==='turn/started'){
    active.add(k);peak=Math.max(peak,active.size);relay(k,p.turn.id,'TurnStarted');
  }else if(method==='turn/completed'){
    const status=p.turn.status;
    relay(k,p.turn.id,({completed:'Stop',interrupted:'Interrupt'})[status]??'TurnFailed');
    done.set(k,status);active.delete(k);console.log('Codex terminal',status);
  }else if(method==='item/completed'&&p.item?.type==='agentMessage'&&p.item.text?.includes(marker))verified=true;
});
async function open(){
  const {thread}=await call('thread/start',{cwd:project,ephemeral:true,sandbox:'read-only',approvalPolicy:'never',
    environments:[],isolatedDynamicTools:true,dynamicTools:[],developerInstructions:'Use plain text only and no tools.',baseInstructions:'Reply with only the requested short marker. Never inspect or change files. Never call tools.'});
  assert(realpathSync.native(thread.cwd)===realpathSync.native(project));threads.set(thread.id,thread.cwd);return thread.id;
}
const start=(threadId,text)=>call('turn/start',{threadId,input:[{type:'text',text,text_elements:[]}]});
try{
  await call('initialize',{clientInfo:{name:'pet_work_feed_check',title:'Pet work feed',version:'1.0'},capabilities:{experimentalApi:true}});
  send({method:'initialized',params:{}});
  const [a,b]=await Promise.all([open(),open()]);
  const [,second]=await Promise.all([start(a,'Reply only with '+marker+'. No tools.'),start(b,'Reply only with OK. No tools.')]);
  while(peak<2&&!done.size)await delay(15,null,{signal:deadline});
  assert.equal(peak,2);
  await call('turn/interrupt',{threadId:b,turnId:second.turn.id});
  while(done.size<2)await delay(40,null,{signal:deadline});
  assert(done.get(a)==='completed'&&done.get(b)==='interrupted'&&verified);
  console.log('PASS App Server live turns=2 concurrent=2 marker=true interrupted=1 metadata relay only');
}finally{child.stdin.end();child.kill()}
