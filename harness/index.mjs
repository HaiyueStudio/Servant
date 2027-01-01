import {manifest,authorize,catalog,presentation} from './catalog.mjs';
import {connectPet} from './link.mjs';
export {manifest,catalog};

export function createPetPlugin({request=manifest,project,directory}={}){
  const grants=authorize(request);
  return {
    name:'haiyue-pet',
    inject:['tools','approval','sessions'],
    apply(ctx){
      const pet=connectPet({directory,project});
      const stop=new AbortController();
      ctx.effect(()=>()=>{stop.abort();pet.dispose();},'pet.release');
      if(grants.has('events.turn')){
        ctx.on('session/event',(session,event)=>{
          const type=event?.type;
          if(type==='turn/start'||type==='turn/end'||
            (grants.has('events.approval')&&(type==='approval/asked'||type==='approval/decided')))
            pet.event(session,event);
        });
      }
      if(grants.has('events.tool')){
        ctx.on('tools/execute',async(exec,next)=>{
          const session=exec.agent?.session;
          const mark=type=>pet.event(session,{type,data:{id:exec.callId}});
          mark('tool/call');
          try{return await next()}finally{mark('tool/result')}
        });
      }
      for(const spec of catalog){
        if(!grants.has(spec.permission))continue;
        ctx.tools.register({
          name:spec.name,description:spec.effect+'。只在桌宠显示，不代表任务完成。',parameters:spec.input,
          output:{schema:spec.output,render:(_args,value)=>[{type:'text',text:JSON.stringify(value)}]},
          async execute(args,exec){
            const action=presentation(spec.name,args);
            if(!exec.agent||stop.signal.aborted||!pet.connected())return {accepted:false};
            const signal=AbortSignal.any([exec.signal,stop.signal]);
            const verdict=await ctx.approval.request({agent:exec.agent,callId:exec.callId,toolName:spec.name,
              reason:spec.effect+' '+JSON.stringify(action),signal});
            if(verdict!=='allowed-once'||signal.aborted)return {accepted:false};
            return pet.show(action,signal);
          }
        });
      }
    }
  };
}
export default createPetPlugin();
