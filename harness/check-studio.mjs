import assert from 'node:assert/strict';
import {createRequire} from 'node:module';
import {resolve} from 'node:path';
import {pathToFileURL} from 'node:url';
import {setTimeout as delay} from 'node:timers/promises';
import {studioPet} from './studio.mjs';
import {provider,receiver} from './fixture.mjs';

const require=createRequire(resolve(process.argv[2],'package.json'));
const load=name=>import(pathToFileURL(require.resolve('@haiyue/ai-studio-harness-bridge'+name)).href);
const {createHarnessStudioRoot}=await load('');
const {createPinnedHarnessAgentTransport}=await load('/agent');
const server=await provider(['pet_wave','pet_say']);
const stub=await receiver();
const root=createHarnessStudioRoot();
let api,transport;
let approvals=0,late;
const plug=studioPet({
  directory:stub.directory,
  approve:async()=>++approvals===1?'allowed-once':'rejected',
  async bind(owner,port){
    api=port;
    transport=await createPinnedHarnessAgentTransport({owner,baseURL:server.baseURL,resolveApiKey:async()=>'no-credential-local-fixture'});
    await assert.rejects(createPinnedHarnessAgentTransport({owner,resolveApiKey:async()=>null}),/already has a live Harness transport/);
    return ()=>transport.dispose();
  }
});
try{
  await root.activate({id:'pet.profile',schemaVersion:1,bundles:[{id:'pet.bundle',rows:[
    {id:'pet.row',pluginId:plug.manifest.id,enabled:true,config:{}}
  ]}],patches:[]},[plug]);
  await delay(180);
  assert.equal(root.snapshot().plugins.length,1);
  console.log('owned fibers including runtime services',root.snapshot().resources.fibers);
  for await(const e of transport.start({prompt:'local fixture',tools:api.tools,model:'deepseek-flash',reasoningEffort:'off',maxTokens:1024})){
    api.observe(e);
    if(e.type==='tool-request'){
      const result=await api.dispatch(e);
      assert.equal(result.accepted,e.toolId==='pet_wave');
      assert.equal((await api.dispatch(e)).accepted,false);
      await transport.submitToolResult(e.toolCallId,result);
      late=e;
    }
    if(e.type==='turn-end')assert.equal(e.status,'completed');
  }
  await delay(100);
  assert.equal(approvals,2);
  assert.deepEqual(stub.frames.filter(x=>x.show).map(x=>x.show.tool),['wave']);
  assert.equal(stub.frames.at(-1).rows[0].state,'ended');
  await root.disable(plug.manifest.id);
  assert.equal((await api.dispatch(late)).accepted,false);
  assert.equal(root.snapshot().resources.effects,0);assert.equal(root.snapshot().resources.fibers,0);
  console.log('PASS Studio single root, native harness-bridge, approved wave, rejected say, duplicate and disposed calls refused');
}finally{await root.dispose();await stub.dispose();server.dispose();}
