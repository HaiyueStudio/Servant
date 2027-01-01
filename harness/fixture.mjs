// No cloud traffic or user prompts. Simulate only the model's SSE responses.
import {createServer} from 'node:http';
import {once} from 'node:events';
import {randomUUID} from 'node:crypto';
import {createInterface} from 'node:readline';
import {createServer as pipeServer} from 'node:net';
import {mkdtemp,writeFile,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {catalog} from './catalog.mjs';

export async function provider(names=catalog.map(t=>t.name)){
  let step=0;
  const server=createServer(async(req,res)=>{
    let text='';
    for await(const data of req)text+=data;
    const body=JSON.parse(text);
    res.writeHead(200,{'content-type':'text/event-stream'});
    const send=(type,rest)=>res.write('event: '+type+'\ndata: '+JSON.stringify({type,...rest})+'\n\n');
    send('message_start',{message:{id:'demo-'+step,type:'message',role:'assistant',content:[],model:'deepseek-flash',usage:{input_tokens:20,output_tokens:0}}});
    const name=names[step++];
    const spec=catalog.find(t=>t.name===name);
    const found=spec&&body.tools?.find(t=>t.name===spec.name||t.description?.includes('Studio tool id: '+spec.name));
    await new Promise(resolve=>setTimeout(resolve,140));
    if(found){
      send('content_block_start',{index:0,content_block:{type:'tool_use',id:'demo_call_'+step,name:found.name,input:{}}});
      send('content_block_delta',{index:0,delta:{type:'input_json_delta',partial_json:JSON.stringify(spec.sample)}});
    }else{
      send('content_block_start',{index:0,content_block:{type:'text',text:''}});
      send('content_block_delta',{index:0,delta:{type:'text_delta',text:'end'}});
    }
    send('content_block_stop',{index:0});
    send('message_delta',{delta:{stop_reason:found?'tool_use':'end_turn',stop_sequence:null},usage:{output_tokens:5}});
    send('message_stop',{});res.end();
  });
  server.listen(0,'127.0.0.1');await once(server,'listening');
  return {baseURL:'http://127.0.0.1:'+server.address().port,dispose(){server.closeAllConnections();server.close()}};
}
export async function receiver(){
  const directory=await mkdtemp(join(tmpdir(),'pet-harness-'));
  const frames=[],peers=new Set();
  const server=pipeServer(client=>{
    peers.add(client);
    client.on('error',()=>client.destroy());
    client.on('close',()=>peers.delete(client));
    createInterface({input:client}).on('line',line=>{
      const f=JSON.parse(line);frames.push(f);
      if(f.show)client.write(JSON.stringify({v:1,ack:f.seq,accepted:true})+'\n');
    });
  });
  const pipe='\\\\.\\pipe\\HaiyuePet-v1-'+randomUUID().replaceAll('-','');
  server.listen(pipe);await once(server,'listening');
  await writeFile(join(directory,'listener.json'),JSON.stringify({v:1,pipe}));
  return {directory,frames,peers,async dispose(){
    for(const p of peers)p.destroy();server.close();
    await rm(directory,{recursive:true,force:true});
  }};
}
