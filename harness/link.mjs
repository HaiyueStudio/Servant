import {readFile,stat} from 'node:fs/promises';
import {join} from 'node:path';
import {createConnection} from 'node:net';
import {createHash} from 'node:crypto';

const alias = value=>createHash('sha256').update(String(value)).digest('hex').slice(0,16);

// Replaceable state may be re-sent. Effects are never queued while offline or retried.
export function connectPet({directory=join(process.env.LOCALAPPDATA,'HaiyuePet'),project='local'}={}) {
  let socket,connecting=false,closed=false,seq=0;
  const pending=new Map(), rows=new Map();
  const projectId=alias(project);
  function write(show) {
    if(closed||!socket||socket.connecting||socket.destroyed)return 0;
    const frame={v:1,source:'harness',seq:++seq,project:projectId,rows:[...rows.values()].map(x=>x.row),show,until:show?Date.now()+1100:null};
    if(!socket.write(JSON.stringify(frame)+'\n')){socket.destroy();return 0;}
    return seq;
  }
  function finish(id,ok){
    const p=pending.get(id);
    if(!p)return;
    pending.delete(id);clearTimeout(p.timer);
    p.signal?.removeEventListener('abort',p.abort);
    p.resolve({accepted:ok});
  }
  async function heartbeat(){
    if(closed||connecting)return;
    if(socket){write(null);return;}
    connecting=true;
    try{
      const file=join(directory,'listener.json');
      if((await stat(file)).size>256)return;
      const {v,pipe}=JSON.parse(await readFile(file,'utf8'));
      if(closed||v!==1||typeof pipe!=='string'||!/^\\\\\.\\pipe\\HaiyuePet-v1-[0-9a-f]{32}$/.test(pipe))return;
      const peer=createConnection(pipe);
      socket=peer;
      let buf='';
      peer.setEncoding('utf8');
      peer.once('connect',()=>write(null));
      peer.on('error',()=>peer.destroy());
      peer.once('close',()=>{
        if(socket!==peer)return;
        socket=undefined;
        for(const id of pending.keys())finish(id,false);
      });
      peer.on('data',chunk=>{
        if(closed||socket!==peer)return;
        buf+=chunk;
        if(buf.length>8192){peer.destroy();return;}
        while(buf.includes('\n')){
          const pos=buf.indexOf('\n');
          try{
            const msg=JSON.parse(buf.slice(0,pos));buf=buf.slice(pos+1);
            if(msg.v===1&&typeof msg.accepted==='boolean'&&Number.isSafeInteger(msg.ack))finish(msg.ack,msg.accepted);
          }catch{peer.destroy();return;}
        }
      });
    }catch{/* Desktop is optional. */}finally{connecting=false;}
  }
  const timer=setInterval(heartbeat,1500);
  timer.unref();
  void heartbeat();
  function event(session,event){
    if(closed||!session?.id||!event?.data)return;
    const key=alias(session.id);
    const {type,data}=event;
    if(type==='turn/start'){
      if(!Number.isSafeInteger(data.turn)||data.turn<0)return;
      if(!rows.has(key)&&rows.size>=32){
        const old=[...rows].find(([,entry])=>entry.terminal);
        if(!old)return;
        rows.delete(old[0]);
      }
      rows.set(key,{row:{session:key,turn:String(data.turn),id:alias(key+':'+data.turn),state:'running'},asks:new Set(),calls:new Set()});
    }else{
      const item=rows.get(key);
      if(!item||item.terminal)return;
      if(type==='turn/end'){
        if(String(data.turn)!==item.row.turn)return;
        const kind=data.reason?.kind;
        item.row.state=kind==='aborted'||kind==='interrupted'?'cancelled':
          kind==='completed'||kind==='max-tokens'?'ended':'failed';
        item.terminal=true;
        item.asks.clear();
      }else{
        if(type==='approval/asked')item.asks.add(data.id);
        else if(type==='approval/decided')item.asks.delete(data.id);
        else if(type==='tool/call')item.calls.add(data.id);
        else if(type==='tool/result')item.calls.delete(data.id);
        else return;
        item.row.state=item.asks.size?'waiting':item.calls.size?'tool':'running';
      }
    }
    write(null);
  }
  return {
    event,
    show(action,signal){
      if(signal?.aborted||pending.size>=8)return Promise.resolve({accepted:false});
      const id=write(action);
      if(!id)return Promise.resolve({accepted:false});
      return new Promise(resolve=>{
        const abort=()=>finish(id,false);
        pending.set(id,{resolve,signal,abort,timer:setTimeout(abort,1200)});
        signal?.addEventListener('abort',abort,{once:true});
      });
    },
    connected:()=>!!socket&&!socket.connecting&&!socket.destroyed,
    dispose(){
      if(closed)return;
      closed=true;clearInterval(timer);
      for(const id of pending.keys())finish(id,false);
      socket?.destroy();rows.clear();
    }
  };
}
