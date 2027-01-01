import {Context} from '@deepseek-ai/cordis';
import AgentRegistry,{installModelSelection} from '@deepseek-ai/dsh-agent';
import AgentLoop from '@deepseek-ai/dsh-agent-loop';
import SessionStore from '@deepseek-ai/dsh-session';
import SessionProjections from '@deepseek-ai/dsh-session-projection';
import SystemPrompt from '@deepseek-ai/dsh-system-prompt';
import ToolRuntime from '@deepseek-ai/dsh-tools';
import Approval from '@deepseek-ai/dsh-user-approval';
import * as Native from '@deepseek-ai/dsh-tool-executor-native';
import LlmRuntime,{createUserMessage} from '@deepseek-ai/dsh-llm';
import {DeepSeekAdapter,resolveAdapterOptions} from '@deepseek-ai/dsh-llm-deepseek';
import {createPetPlugin,catalog} from './index.mjs';
import {provider,receiver} from './fixture.mjs';
import {setTimeout as sleep} from 'node:timers/promises';
import {randomUUID} from 'node:crypto';
import {pathToFileURL} from 'node:url';
import assert from 'node:assert/strict';

export async function host(baseURL){
  const ctx=new Context();
  try{
    for(const plugin of [AgentRegistry,SessionStore,SessionProjections,LlmRuntime])await ctx.plugin(plugin);
    await ctx.plugin(SystemPrompt,{includeRuntimeContext:false});
    for(const plugin of [ToolRuntime,Approval,Native])await ctx.plugin(plugin);
    const options=resolveAdapterOptions({baseURL,thinking:'disabled',maxTokens:1024});
    const adapter=new DeepSeekAdapter({
      options:()=>options,resolveAuth:async()=>({headers:{}}),resolveUserId:randomUUID,
      prepareExtensions:async()=>({fields:{},accept:async()=>{}})
    });
    await ctx.plugin({name:'demo-provider',inject:['llm'],apply(c){c.llm.registerAdapter(['demo'],adapter)}});
    await ctx.plugin(AgentLoop,{agents:[]});
    return ctx;
  }catch(e){await ctx.fiber.dispose();throw e;}
}

export async function run({directory,approve,cycles=20}){
  const llm=await provider();
  const ctx=await host(llm.baseURL);
  let handle,plugin;
  const events=[],decisions=[],receipts=[];
  try{
    ctx.on('approval/request',async req=>{
      const ok=await approve(req);
      decisions.push(ok);return ok?'allowed-once':'rejected';
    });
    const pet=createPetPlugin({directory,project:'demo'});
    for(let i=0;i<cycles;i++){
      plugin=ctx.plugin(pet);await plugin;
      assert(ctx.tools.get('pet_wave'));
      if(i<cycles-1){await plugin.dispose();assert(!ctx.tools.get('pet_wave'));}
    }
    await sleep(200);
    const end=Promise.withResolvers();
    ctx.on('session/event',(_s,event)=>{
      if(['turn/start','approval/asked','approval/decided','tool/result','turn/end'].includes(event.type)){
        events.push(event.type);
        console.log(event.type,event.data.reason?.kind??event.data.outcome??'');
      }
      if(event.type==='tool/result'){
        const block=event.data.message?.content?.[0];
        let accepted=false;
        try{accepted=!event.data.message.isError&&JSON.parse(block.text).accepted===true;}catch{/* fail closed */}
        receipts.push(accepted);console.log('desktop accepted:',accepted);
      }
      if(event.type==='turn/end')end.resolve(event.data.reason.kind);
    });
    handle=await ctx.agents.create({sessionId:'pet-fixture-'+randomUUID(),agentOptions:{provider:'demo',model:'deepseek-flash',maxTokens:1024},
      setup(c,agent){installModelSelection(c);agent.model.select({provider:'demo',model:'deepseek-flash'});}});
    handle.agent.followup(createUserMessage({content:[{type:'text',text:'local fixture'}],source:{kind:'user'}}));
    const result=await Promise.race([end.promise,sleep(30000, 'timeout',{ref:false})]);
    assert.equal(result,'completed');
    assert.equal(decisions.length,3,'未收到三次审批。请确认 M04 桌宠已启动并与 Harness 使用同一用户。');
    await sleep(220);
    await plugin.dispose();await plugin.dispose();
    for(const spec of catalog)assert(!ctx.tools.get(spec.name));
    console.log('unloaded',cycles,'cycles');
    return {events,decisions,receipts};
  }finally{
    await handle?.dispose();await plugin?.dispose();await ctx.fiber.dispose();llm.dispose();
  }
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const desktop=process.argv.includes('--desktop');
  const fixture=desktop?null:await receiver();
  const rl=desktop?(await import('node:readline/promises')).createInterface({input:process.stdin,output:process.stdout}):null;
  try{
    const result=await run({directory:fixture?.directory,approve:async req=>{
      await sleep(150);
      return rl?(await rl.question(req.reason+' 允许本次操作？[y/N] ')).trim()==='y':true;
    }});
    assert.deepEqual(result.receipts,result.decisions,'有已批准的表现未被接收。请检查桌宠版本、免打扰和连接状态。');
    if(fixture)assert.deepEqual(fixture.frames.filter(f=>f.show).map(f=>f.show.tool),['say','wave','point']);
  }finally{rl?.close();await fixture?.dispose();}
}
