/** Exercise two genuine local App Server threads against a synthetic, loopback-only
 * Responses fixture. Use a blank CODEX_HOME, reject the single permission request,
 * and never read a user's credential files, projects or chat history. */
import { createServer } from 'node:http';
import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';
import { mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { once } from 'node:events';
import assert from 'node:assert/strict';
import { setTimeout as sleep } from 'node:timers/promises';
import { hooksFor } from './hooks.mjs';

const base=resolve('evidence/local');
mkdirSync(base,{recursive:true});
const home=mkdtempSync(resolve(base,'app-server-'));
const hooks=hooksFor('dist/HaiyuePet.exe');
// This tests discovery only. Hook approval remains a user action.
writeFileSync(resolve(home,'hooks.json'),JSON.stringify(hooks));
const provider=createServer(async(req,res)=>{
  if(!req.url.endsWith('/responses')) {res.writeHead(404).end();return}
  let data='';
  for await (const chunk of req) data+=chunk;
  const event=(type,fields)=>res.write('event: '+type+'\ndata: '+JSON.stringify({type,...fields})+'\n\n');
  res.writeHead(200,{'content-type':'text/event-stream','cache-control':'no-store'});
  const approve=data.includes('PET_APPROVAL_CASE');
  const id=approve?'resp_A':'resp_B';
  event('response.created',{response:{id,status:'in_progress',output:[]}});
  if(!approve) return; // The client will explicitly cancel this thread.
  const next=data.includes('call_pet');
  const item=next?{type:'message',id:'msg_pet',role:'assistant',content:[{type:'output_text',text:'declined'}]}:
    {type:'function_call',call_id:'call_pet',id:'fc_pet',name:'exec_command',
      arguments:JSON.stringify({cmd:'Write-Output PetApprovalProbe',sandbox_permissions:'require_escalated',justification:'Pet QA approval routing probe. Decline this request.'})};
  event('response.output_item.done',{output_index:0,item});
  event('response.completed',{response:{id,status:'completed',output:[item],usage:{input_tokens:1,output_tokens:1,total_tokens:2}}});
  res.end();
});
provider.listen(0,'127.0.0.1');
await once(provider,'listening');
const port=provider.address().port;
writeFileSync(resolve(home,'config.toml'),[
 'model_provider = "fixture"','model = "gpt-5"','check_for_update_on_startup = false',
 '[model_providers.fixture]','name = "Pet offline fixture"',
 'base_url = "http://127.0.0.1:'+port+'/v1"','wire_api = "responses"','request_max_retries = 0','stream_max_retries = 0'
].join('\n'));
const env={CODEX_HOME:home,USERPROFILE:home,HOME:home};
for(const key of ['Path','SYSTEMROOT','TEMP','TMP','COMSPEC','PATHEXT','WINDIR','LOCALAPPDATA','APPDATA','ProgramFiles','ProgramFiles(x86)']){
  if(process.env[key])env[key]=process.env[key];
}
const child=spawn('codex.exe',['app-server','--listen','stdio://'],{windowsHide:true,cwd:home,env,stdio:'pipe'});
const pending=new Map(),started=new Set(),done=new Map();
let serial=0,approvals=0;
function send(obj){child.stdin.write(JSON.stringify(obj)+'\n')}
function request(method,params){return new Promise((resolve,reject)=>{
  const id=++serial;
  pending.set(id,{resolve,reject});send({id,method,params});
})}
let logs='';
child.stderr.on('data',d=>{logs=(logs+d.toString()).slice(-1200)});
child.once('exit',code=>{for(const p of pending.values())p.reject(Error('exit '+code))});
createInterface({input:child.stdout}).on('line',line=>{
 const {id,method,params,result,error}=JSON.parse(line);
 if(method && id!=null){
    if(method==='item/commandExecution/requestApproval'){
      approvals++;console.log('approval=declined concurrent='+started.size);
      send({id,result:{decision:'decline'}});
    } else {console.log('unexpected request',method);send({id,error:{code:-32601,message:'unsupported'}})}
 }else if(id!=null){
   const p=pending.get(id);pending.delete(id);
   if(error)p.reject(Error(error.message));else p.resolve(result);
 }else if(method==='turn/started'){started.add(params.threadId)}
 else if(method==='turn/completed'){done.set(params.threadId,params.turn.status);console.log('terminal='+params.turn.status)}
 else if(method==='error')console.error('app error',params.error?.message?.slice(0,250));
});
const timeout=Date.now()+20000;
async function until(pred){while(!pred()){if(Date.now()>timeout)throw Error('probe timeout');await sleep(25)}}
const watchdog=setTimeout(()=>child.kill(),25000);
try{
 const init=await request('initialize',{clientInfo:{name:'pet_probe',title:'Pet QA',version:'0.1'},capabilities:{experimentalApi:true}});
 send({method:'initialized',params:{}});
 console.log('server',init.userAgent?.split(' ')[0]);
 const listing=await request('hooks/list',{cwds:[home]});
 const local=listing.data.flatMap(row=>row.hooks).filter(h=>h.sourcePath.startsWith(home));
 console.log('local hooks',local.map(h=>h.eventName+'='+h.trustStatus).join(', '));
 assert.equal(local.length,Object.keys(hooks.hooks).length);
 assert.ok(local.every(h=>h.trustStatus==='untrusted'));
 const thread=async()=> (await request('thread/start',{ephemeral:true,cwd:home,modelProvider:'fixture',sandbox:'read-only',approvalPolicy:'on-request',approvalsReviewer:'user'})).thread.id;
 const start=async(threadId,text)=>(await request('turn/start',{threadId,input:[{type:'text',text,text_elements:[]}]})).turn.id;
 const [a,b]=await Promise.all([thread(),thread()]);
 const second=await start(b,'PET_CANCEL_CASE');
 await start(a,'PET_APPROVAL_CASE');
 await until(()=>started.size===2 && (approvals>0||done.has(a)));
 await request('turn/interrupt',{threadId:b,turnId:second});
 await until(()=>done.size===2);
 assert.equal(approvals,1);assert.equal(done.get(b),'interrupted');assert.equal(done.get(a),'completed');
 console.log('PASS two local sessions, one rejected approval, one cancelled, no live model');
} catch(e){console.error(logs);throw e}
finally{clearTimeout(watchdog);child.stdin.end();child.kill();provider.closeAllConnections();provider.close()}
