// Explicit local conformance runner for trusted, offline work.feed fixtures.
import { spawn, spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { resolve, join } from 'node:path';
import { createInterface } from 'node:readline';
import { once } from 'node:events';
import assert from 'node:assert/strict';
import { fileURLToPath } from 'node:url';

const root=fileURLToPath(new URL('../',import.meta.url));
const pkg=resolve(process.argv[2]??join(root,'dist/sources/example.review'));
const exe=join(root,'dist',process.env.PET_FEED_EXE??'HaiyuePet.exe');
const scan=spawnSync(exe,['--inspect-feed',pkg],{windowsHide:true,encoding:'utf8'});
assert.equal(scan.status,0,scan.stderr);
const {manifest:m,package_sha256}=JSON.parse(scan.stdout);
console.log('Inspected',m.id,m.version,package_sha256);
assert.deepEqual(m.permissions,[],'Only offline unprivileged fixtures are supported');
const cases=JSON.parse(readFileSync(join(root,'tests/fixtures/h3-cases.json'),'utf8'));
const env={SystemRoot:process.env.SystemRoot,WINDIR:process.env.WINDIR,COMPUTERNAME:process.env.COMPUTERNAME};
const options={cwd:pkg,env,windowsHide:true,stdio:['pipe','pipe','ignore']};
const binary=join(pkg,m.entry);
const described=spawnSync(binary,['--describe'],{...options,timeout:5000,encoding:'utf8'});
assert.equal(described.status,0);assert.deepEqual(JSON.parse(described.stdout),m);
let child,lines,seq=0;
async function request(method,params){
  const id='h-'+(++seq);
  child.stdin.write(JSON.stringify({jsonrpc:'2.0',id,method,params})+'\n');
  const timer=setTimeout(()=>child.kill(),method==='initialize'?5000:2000);
  try{
    const line=(await lines.next()).value;
    assert(line&&Buffer.byteLength(line)<262144,'Invalid or missing RPC frame');
    const msg=JSON.parse(line);assert.equal(msg.id,id);assert.equal(msg.jsonrpc,'2.0');
    assert(!msg.error&&Object.hasOwn(msg,'result'));return msg.result;
  }finally{clearTimeout(timer)}
}
async function stop(){
  if(!child)return;
  const exit=once(child,'exit');
  await request('shutdown',{});child.stdin.end();
  const timer=setTimeout(()=>child.kill(),1000);
  try{assert.equal((await exit)[0],0)}finally{clearTimeout(timer)}
  child=null;
}
try{
  for(const {restart,request_cursor,result,step} of cases){
    if(restart)await stop();
    if(!child){
      child=spawn(binary,m.args,options);
      lines=createInterface({input:child.stdout})[Symbol.asyncIterator]();
      const init=await request('initialize',{protocol:1,instance:'qa-'+seq,mode:'replay',grants:[]});
      assert.deepEqual(init,{id:m.id,version:m.version,protocol:1,services:['work.feed/v1']});
    }
    for(let attempt=0;attempt<2;attempt++){
      assert.deepEqual(await request('feed.poll',{cursor:request_cursor}),result);
    }
    console.log('PASS',step,'identical retries=2');
  }
  await stop();
  console.log('PASS 7 cases, 14 polls, one cold restart');
}finally{child?.kill()}
