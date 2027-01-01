// Run via check-studio.ps1 from a built AIStudio workspace. One live read-only
// turn using the normal AIStudio controller, durable log, runtime and Codex backend.
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as pause } from 'node:timers/promises';
import { randomUUID } from 'node:crypto';
import assert from 'node:assert/strict';
import { AgentBackendRegistry, AgentTurnRuntime, DurableSessionRuntime, TaskAccountingRegistry, PromptContextRuntime } from '@haiyue/ai-studio-agent-runtime';
import { OperationLog, ProjectAgentHistory } from '@haiyue/ai-studio-operation-log';
import { CodexAppServerBackend } from '@haiyue/ai-studio-agent-backends';
import { ProjectConversationController } from '@haiyue/ai-studio-agent-orchestration';
import { attachPet } from './apps/ai-studio/dist/pet-bridge.js';

const count=process.env.PET_LIVE_TRIPLE==='1'?3:1;
let ready=0;
async function check(index){
const cancel=index===2;
const base=await mkdtemp(join(tmpdir(),'haiyue-pet-live-'));
const project={projectId:'project:'+randomUUID(),documentId:'document:'+randomUUID(),storageKey:null};
const source=await OperationLog.open({rootDirectory:join(base,'log'),appVersion:'pet-live'});
const registry=new AgentBackendRegistry();
const backend=new CodexAppServerBackend();
registry.register(backend);
const sessions=new DurableSessionRuntime(source);
const context=new PromptContextRuntime(source);
await context.initialize();
const turns=new AgentTurnRuntime(registry,source,context,sessions);
const runtime={registry,sessions,turns,context,usage:turns.usage,accounting:new TaskAccountingRegistry(turns.usage)};
const controller=new ProjectConversationController({
  resolveProject:()=>project,
  async openHistory(){
    const h=await ProjectAgentHistory.open({source,projectId:project.projectId,directory:join(base,'history'),storage:'unsaved'});
    return {log:h.log,query:q=>h.query(q),detail:id=>h.detail(id),flush:()=>h.flush(),dispose:()=>h.dispose(),relocate:()=>{throw Error('read only')}};
  },
  hostOptions:(_,operationLog)=>({runtime,operationLog,isProjectOpen:()=>true,tools:{definitions:()=>[]},
    projectContext:()=>({...project,revision:1,manifest:{name:'Pet QA'}})})
});
let opened=false;
const open=t=>{opened=controller.replay().taskRuns.some(r=>r.taskId===t.taskId)&&t.documentId===project.documentId};
const close=attachPet(controller,()=>project,open,process.env.PET_QA_PIPE);
const live=process.env.PET_FEED_ONLY==="1"?()=>{}:attachPet(controller,()=>project,()=>{},join(process.env.LOCALAPPDATA,'HaiyuePet'));
const changes=controller.subscribeAttention(c=>console.log('attention',c.type,c.notice?.kind??''));
const states=new Set();
const sub=controller.subscribe(()=>{const s=controller.replay().taskRuns.at(-1)?.status;if(s&&!states.has(s)){states.add(s);console.log('studio',s)}});
try {
  const status=await backend.status();
  console.log('backend',status.state,status.diagnostic?.code??'');
  assert.equal(status.state,'ready');
  await controller.initialize();
  ready++;
  const startup=AbortSignal.timeout(30000);
  while(ready<count){startup.throwIfAborted();await pause(100)}
  await pause(500);
  const token='PET-'+randomUUID().slice(0,8);
  const signal=AbortSignal.timeout(90000);
  const dispatch=controller.dispatch({type:'conversation/send',backendId:backend.backendId,prompt:'Read-only connection check. Reply with only '+token+'. Do not create, modify or inspect anything. Do not use tools or propose a plan.'},signal);
  if(cancel){
    const interrupt=async()=>{
      let current;
      do {
        signal.throwIfAborted();
        await pause(30);
        current=controller.replay().taskRuns.at(-1);
      } while(!current?.sessionId||!current.turnId||!opened);
      await controller.dispatch({type:'conversation/cancel',backendId:backend.backendId,sessionId:current.sessionId,turnId:current.turnId});
    };
    await Promise.all([dispatch,interrupt()]);
  } else await dispatch;
  while(controller.replay().busy){signal.throwIfAborted();await pause(100)}
  await pause(1000);
  const current=controller.replay(), task=current.taskRuns.at(-1);
  console.log('task',task?.status,task?.terminalDiagnostic,'navigate',opened);
  const nodes=current.events.map(e=>e.node);
  console.log('nodes',Array.from(new Set(nodes.map(n=>n.kind+':'+n.status))).join(' '));
  for(const n of nodes.filter(n=>n.kind==='diagnostic')) console.log('diagnostic',n.content.code);
  const reply=nodes.some(n=>!['user','user-message','prompt'].includes(n.kind) && JSON.stringify(n.content).includes(token) && !JSON.stringify(n.content).includes('Read-only connection check.'));
  assert(opened,'missing navigation');
  if(cancel){
    assert.equal(task.status,'cancelled');
    console.log('PASS live interruption, no celebration');
    return;
  }
  assert(reply,'no verified live reply');
  assert.equal(task.status,'blocked');
  assert.equal(task.terminalDiagnostic,'task.acceptance-criteria-missing');
  console.log('PASS live Codex reply, no approved acceptance, no celebration');
} catch(e) {
  console.error('check failed',e.code??e.name,e.stack?.split('\n').slice(1,3).join(' '));
  process.exitCode=1;
} finally {
  changes.dispose();sub.dispose();close();live();
  await controller.dispose();await turns.dispose();await sessions.dispose();await registry.dispose();await source.close();
  await rm(base,{recursive:true,force:true,maxRetries:3,retryDelay:100});
}
}
await Promise.all(Array.from({length:count},(_,i)=>check(i)));
