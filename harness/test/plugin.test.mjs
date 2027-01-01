import {test} from 'node:test';
import assert from 'node:assert/strict';
import {setTimeout as delay} from 'node:timers/promises';
import {readFile,writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import {receiver} from '../fixture.mjs';
import {run,host} from '../demo.mjs';
import {createPetPlugin,manifest,catalog} from '../index.mjs';
import {presentation} from '../catalog.mjs';
import {connectPet} from '../link.mjs';

async function until(predicate){
  const end=Date.now()+4600;
  while(!predicate()){
    assert(Date.now()<end,'timed out waiting for lifecycle state');
    await delay(16);
  }
}
test('version, memory, hardware and data-only skins fail closed',()=>{
  for(const request of [
    {...manifest,protocol:2},{...manifest,kind:'skin'},{...manifest,permissions:['computer.click']},
    {...manifest,permissions:['memory.read']},{...manifest,permissions:['events.approval']},
    {...manifest,permissions:['task.completed']},{...manifest,script:'code'}
  ])assert.throws(()=>createPetPlugin({request}));
  for(const t of catalog){
    assert.equal(presentation(t.name,t.sample).tool,t.name.slice(4));
    assert.throws(()=>presentation(t.name,{...t.sample,completed:true}));
  }
  for(const pair of [['read_memory',{}],['computer.click',{}],['pet_say',{text:'x\ninvalid'}],
    ['pet_say',{text:' '.repeat(73)}],['pet_point',{direction:'invalid'}]])
    assert.throws(()=>presentation(...pair));
});

test('20 live install/dispose cycles, exact permissions and no orphan subscriptions',async t=>{
  const stub=await receiver();
  const ctx=await host('http://127.0.0.1:1');
  t.after(async()=>{await ctx.fiber.dispose();await stub.dispose()});
  const scoped=createPetPlugin({directory:stub.directory,project:'private-project',
    request:{...manifest,permissions:['events.turn','present.wave']}});
  for(let i=0;i<20;i++){
    const mounted=ctx.plugin(scoped);await mounted;
    await until(()=>stub.peers.size===1 && stub.frames.length>0);
    assert(ctx.tools.get('pet_wave'));assert(!ctx.tools.get('pet_say')&&!ctx.tools.get('pet_point'));
    const session=ctx.sessions.create('private-session-'+i);
    const emit=(type,data)=>session.append(type,data);
    emit('turn/start',{turn:i+1,raw:'private-body'});
    emit('approval/asked',{id:'private-call'});
    emit('turn/end',{turn:i+1,reason:{kind:'completed'}});
    await until(()=>stub.frames.at(-1)?.rows[0]?.state==='ended');
    assert.deepEqual(stub.frames.flatMap(f=>f.rows.map(r=>r.state)),['running','ended']);
    assert(!JSON.stringify(stub.frames).includes('private'));
    await mounted.dispose();await mounted.dispose();
    await until(()=>stub.peers.size===0);
    assert(!ctx.tools.get('pet_wave'));
    stub.frames.length=0;
  }
});

test('fresh pipe discovery restores snapshots but never replays effects or task success',async t=>{
  const first=await receiver(),second=await receiver();
  const pet=connectPet({directory:first.directory});
  t.after(async()=>{pet.dispose();await first.dispose();await second.dispose()});
  await until(()=>pet.connected());
  const session={id:'qa'};
  pet.event(session,{type:'turn/start',data:{turn:1}});
  assert((await pet.show({tool:'wave'})).accepted);
  await writeFile(join(first.directory,'listener.json'),await readFile(join(second.directory,'listener.json')));
  for(const socket of first.peers)socket.destroy();
  await until(()=>!pet.connected());
  assert(!(await pet.show({tool:'wave'})).accepted);
  await until(()=>second.frames.length>0);
  assert.equal(second.frames[0].rows[0].state,'running');
  assert(second.frames.every(f=>!f.show));
  pet.event(session,{type:'turn/end',data:{turn:1,reason:{kind:'aborted'}}});
  pet.event(session,{type:'turn/end',data:{turn:1,reason:{kind:'completed'}}});
  await until(()=>second.frames.at(-1)?.rows[0]?.state==='cancelled');
  pet.dispose();assert(!(await pet.show({tool:'wave'})).accepted);
});
test('real Harness execution and approval reject a denied call without leaking arguments',async t=>{
  const stub=await receiver();
  t.after(()=>stub.dispose());
  const {events,receipts}=await run({directory:stub.directory,cycles:1,approve:async req=>req.toolName!=='pet_say'});
  assert.deepEqual(receipts,[false,true,true]);
  assert.equal(events.filter(s=>s==='approval/asked').length,3);
  assert.deepEqual(stub.frames.filter(f=>f.show).map(f=>f.show.tool),['wave','point']);
  const states=stub.frames.flatMap(f=>f.rows.map(r=>r.state));
  assert(states.includes('waiting')&&states.includes('tool')&&states.at(-1)==='ended');
  assert(!JSON.stringify(stub.frames).includes('你好呀'));
});
