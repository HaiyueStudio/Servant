import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {rm,stat} from 'node:fs/promises';
import {setTimeout as delay} from 'node:timers/promises';
import assert from 'node:assert/strict';
import {run} from '../demo.mjs';

const child=spawn(resolve(process.argv[2]),['--smoke','--harness-test'],{stdio:['ignore','pipe','pipe'],windowsHide:true});
const dir=join(tmpdir(),'pet-harness-test-'+child.pid);
child.stdout.pipe(process.stdout);child.stderr.pipe(process.stderr);
const done=once(child,'exit');
try{
  for(let i=0;i<80;i++){
    if(await stat(join(dir,'listener.json')).catch(()=>null))break;
    await delay(40);
  }
  await delay(500);
  const result=await run({directory:dir,approve:async()=>{await delay(240);return true}});
  assert.deepEqual(result.receipts,[true,true,true]);
  assert.equal((await done)[0],0);
}finally{
  if(child.exitCode===null){child.kill();await done}
  if(child.pid&&child.exitCode===0)await rm(dir,{recursive:true,force:true});
}
