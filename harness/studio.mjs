// Consumes only the public Studio plugin and harness-bridge/agent contracts.
// Caller retains its existing transport, request loop and approval policy.
import {manifest,authorize,catalog,presentation} from './catalog.mjs';
import {connectPet} from './link.mjs';

export function studioPet({bind,approve,directory,project,request=manifest}){
  const grants=authorize(request);
  const tools=catalog.filter(s=>grants.has(s.permission)).map(spec=>Object.freeze({
    id:spec.name,description:spec.effect+'。仅限本机桌宠表现。',inputSchema:spec.input
  }));
  return {
    manifest:{id:'haiyue.pet.adapter',version:'1.0.0',apiVersion:'1.0',required:[],optional:[],
      provides:[],contributions:[],activationPolicy:'required'},
    validateConfig(v){
      if(!v||typeof v!=='object'||Array.isArray(v)||Object.keys(v).length)throw Error('Unexpected adapter config');
      return {};
    },
    async activate(context){
      const pet=connectPet({directory,project});
      const stop=new AbortController();
      const turns=new Map();
      let serial=0;
      context.effects.own('pet.shutdown',()=>{stop.abort();turns.clear();pet.dispose();});
      function observe(e){
        if(stop.signal.aborted||typeof e?.sessionId!=='string'||typeof e.turnId!=='string')return;
        if(e.type==='turn-start'){
          if(turns.size>=32||turns.has(e.sessionId))return;
          const entry={id:e.turnId,number:++serial,calls:new Set()};
          turns.set(e.sessionId,entry);
          if(grants.has('events.turn'))pet.event({id:e.sessionId},{type:'turn/start',data:{turn:serial}});
        }else if(e.type==='turn-end'){
          const t=turns.get(e.sessionId);
          if(t?.id!==e.turnId)return;
          turns.delete(e.sessionId);
          if(grants.has('events.turn'))pet.event({id:e.sessionId},{type:'turn/end',data:{
            turn:t.number,reason:{kind:e.status==='cancelled'?'aborted':e.status}
          }});
        }
      }
      async function dispatch(e,signal){
        const denied={accepted:false};
        const t=turns.get(e?.sessionId);
        if(!t||t.id!==e.turnId||e.type!=='tool-request'||typeof e.toolCallId!=='string'||
            t.calls.size>=128||t.calls.has(e.toolCallId)||!tools.some(s=>s.id===e.toolId))return denied;
        t.calls.add(e.toolCallId);
        const combined=signal?AbortSignal.any([signal,stop.signal]):stop.signal;
        const notify=type=>{
          if(grants.has(type.startsWith('tool/')?'events.tool':'events.approval')&&turns.get(e.sessionId)===t)
            pet.event({id:e.sessionId},{type,data:{id:e.toolCallId}});
        };
        try{
          const action=presentation(e.toolId,e.arguments);
          if(!pet.connected()||combined.aborted)return denied;
          notify('tool/call');notify('approval/asked');
          const decision=await approve?.(Object.freeze({action,sessionId:e.sessionId,turnId:e.turnId,toolCallId:e.toolCallId}),combined);
          if(decision!=='allowed-once'||combined.aborted||turns.get(e.sessionId)!==t)return denied;
          return await pet.show(action,combined);
        }catch{return denied;}
        finally{notify('approval/decided');notify('tool/result');}
      }
      const release=await bind(context,Object.freeze({tools:Object.freeze(tools),observe,dispatch}));
      if(typeof release==='function')context.effects.own('pet.unbind',release);
    }
  };
}
