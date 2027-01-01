// Invoked by monitor::tests::live_adapters with a private LOCALAPPDATA.
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { setTimeout as delay } from 'node:timers/promises';
import assert from 'node:assert/strict';

const bridge = pathToFileURL(process.env.HAIYUE_QA_STUDIO_MODULE);
const { attachPet } = await import(bridge);
const { DesktopNotificationService } = await import(new URL('./desktop-notifications.js',bridge));
const doc = { projectId:'project:fixture', documentId:'document:fixture' };
const notice = { ...doc, taskId:'task:fixture', nodeId:'node:fixture', kind:'approval', id:'n1', expiresAt:null };
let send, opened;
// Keep the production target handoff. Only the OS window port is a test double.
const effects = [];
const notifications = new DesktopNotificationService(process.env.LOCALAPPDATA,{
  focus() { effects.push('focus'); },
  navigate() { effects.push('navigate'); opened = notifications.takeTarget(); }
});
const dispose = attachPet({
  subscribeAttention(f) { send=f; return { dispose(){} }; },
  subscribe() { return { dispose(){} }; },
  replay() { return { projectId:doc.projectId, connection:'connected', taskRuns:[] }; }
}, () => doc, t => notifications.reveal(t), join(process.env.LOCALAPPDATA,'HaiyuePet'));
const lines = name => readFileSync(new URL('../tests/fixtures/'+name+'.jsonl',import.meta.url),'utf8').trim().split(/\r?\n/);
function invoke(arg,input) {
  const result = spawnSync(process.argv[2],[arg],{input,encoding:'utf8',timeout:2500,windowsHide:true});
  assert.equal(result.status,0,result.error?.message ?? result.stderr);
  if (arg==='--codex-hook') assert.deepEqual(JSON.parse(result.stdout),{});
}
try {
  await delay(250);
  send({type:'show',notice});
  for(let i=0;i<100 && !opened;i++) await delay(25);
  assert.deepEqual(opened,{...doc,taskId:notice.taskId,nodeId:notice.nodeId});
  assert.deepEqual(effects,['focus','navigate']);
  assert.equal(notifications.takeTarget(),null);
  console.log('PASS DesktopNotificationService focus, navigate and consume target once (test window port)');
  send({type:'withdraw',id:notice.id});
  await delay(250);
  send({type:'show',notice:{...notice,kind:'completed'}});
  await delay(250);
  for (const line of lines('codex')) invoke('--codex-hook',line);
  const gaps=lines('gaps');
  for (const line of [...gaps,gaps[0],gaps[0].replace('req-1','req-7'),gaps[0].replace('req-1','req-8')]) {
    invoke('--report-gap',line);
  }
  await delay(200);
} finally { dispose(); await notifications.dispose(); }
