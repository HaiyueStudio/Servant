// Install only the reviewed headless forwarder. Never change Codex trust settings.
import { copyFileSync, existsSync, mkdirSync, readFileSync, renameSync, writeFileSync, constants } from 'node:fs';
import { createHash } from 'node:crypto';
import { join, resolve } from 'node:path';
import { hooksFor } from './hooks.mjs';
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';

const digest = file => createHash('sha256').update(readFileSync(file)).digest('hex');
const own = c => typeof c === 'string' && /^"?[A-Z]:[\\/][\p{L}\p{N} ._()\\/-]+[\\/]HaiyuePet[\\/]bin[\\/]PetHook-[0-9a-f]{16}\.exe"? --codex-hook$/iu.test(c);
export function merge(config, next) {
  const obj = x => x && typeof x==='object' && !Array.isArray(x);
  assert(obj(config) && (config.hooks===undefined || obj(config.hooks)));
  const result = structuredClone(config);
  result.hooks ??= {};
  for (const [event,groups] of Object.entries(next.hooks)) {
    const old = result.hooks[event] ?? [];
    assert(Array.isArray(old));
    const keep = old.filter(g => !(obj(g) && Array.isArray(g.hooks) && g.hooks.length===1 &&
      g.hooks[0].type==='command' && own(g.hooks[0].command) && Object.keys(g).length===1));
    if (groups.length || keep.length) result.hooks[event]=[...keep,...groups];
    else delete result.hooks[event];
  }
  return result;
}

if(process.argv[1] && resolve(process.argv[1])===fileURLToPath(import.meta.url)){
  const [mode,file]=process.argv.slice(2);
  assert(['install','remove'].includes(mode) && process.platform==='win32');
  const base=process.env.CODEX_HOME || join(process.env.USERPROFILE,'.codex');
  const config=join(base,'hooks.json');
  const original=existsSync(config)?readFileSync(config,'utf8'):null;
  const previous=original===null ? {} : JSON.parse(original.replace(/^\uFEFF/,''));
  const directory=join(process.env.LOCALAPPDATA,'HaiyuePet','bin');
  const hash=mode==='install'?digest(file):'0'.repeat(64);
  const exe=join(directory,'PetHook-'+hash.slice(0,16)+'.exe');
  const next=hooksFor(exe);
  if(mode==='remove')for(const k of Object.keys(next.hooks))next.hooks[k]=[];
  const updated=merge(previous,next);
  if(mode==='install'){
    mkdirSync(directory,{recursive:true});
    if(!existsSync(exe)) copyFileSync(file,exe,constants.COPYFILE_EXCL);
    assert.equal(digest(exe),hash);
  }
  if(JSON.stringify(updated)!==JSON.stringify(previous)){
    mkdirSync(base,{recursive:true});
    const temp=config+'.pet-'+process.pid+'.tmp';
    writeFileSync(temp,JSON.stringify(updated,null,2)+'\n',{flag:'wx'});
    if(original!==null) {
      assert.equal(readFileSync(config,'utf8'),original);
      copyFileSync(config,config+'.pet-'+Date.now()+'.bak',constants.COPYFILE_EXCL);
      renameSync(temp,config);
    } else {
      const {unlinkSync}=await import('node:fs');
      copyFileSync(temp,config,constants.COPYFILE_EXCL);unlinkSync(temp);
    }
  }
  console.log(mode,'events='+Object.keys(next.hooks).length,'trust=unchanged');
}
