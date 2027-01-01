// Source SDK for artists. Only data is read from the creator's folder.
import {readFileSync,writeFileSync,mkdirSync,lstatSync,realpathSync} from 'node:fs';
import {resolve,join} from 'node:path';
import {spawnSync} from 'node:child_process';
import assert from 'node:assert/strict';
import {clip} from './clip.mjs';
const [, , ,input,target,exe='dist/HaiyuePet-M06.exe']=process.argv;
assert(input && target, 'Usage: node --conditions=import tools/create-pack.mjs ../Engine input new-output [exe]');
const load=(name,max)=>{
  const file=join(input,name);
  const st=lstatSync(file);
  assert(st.isFile() && !st.isSymbolicLink() && st.size<=max && st.size>0,name);
  return readFileSync(file);
};
assert(lstatSync(input).isDirectory());
const spec=JSON.parse(load('creator.json',16384).toString('utf8'));
const {role,author,name,action,license,clips}=spec;
assert(['whale','maple'].includes(role));
assert(['personal-preview','CC0-1.0','CC-BY-4.0','proprietary'].includes(license));
for(const text of [author,name,action]) assert(typeof text==='string' && /^[\p{L}\p{N} _-]{1,24}$/u.test(text));
const atlas=load('atlas.png',8<<20);
const binary=realpathSync(exe);
const dir=resolve(target);
mkdirSync(dir);
writeFileSync(join(dir,'atlas.png'),atlas,{flag:'wx'});
for(const key of ['idle','wave','extra']){
  const {frames,tiles,offsets}=clips[key];
  assert(Number.isInteger(frames) && frames>=3 && frames<=1440);
  const track=(arr,min,max)=>{
    assert(Array.isArray(arr) && arr.length>=2 && arr.length<=frames+1 && arr[0][0]===0);
    return arr.map(([frame,value],i)=>{
      assert(Number.isInteger(frame) && frame<=frames && (!i || frame>arr[i-1][0]));
      assert(Number.isInteger(value) && value>=min && value<=max);
      return [frame/24,value];
    });
  };
  clip(key,frames/24,key==='idle'?'loop':'hold',track(tiles,0,5),track(offsets,-48,48),role,'atlas.png',512,dir);
}
const data={version:2,role,author,name,action,license,anchor:[256,474],atlas:'atlas.png',idle:'idle.hya',wave:'wave.hya',extra:'extra.hya'};
writeFileSync(join(dir,'pack.json'),JSON.stringify(data,null,2)+'\n',{flag:'wx'});
const check=spawnSync(binary,['--check-pack',dir,role],{windowsHide:true,stdio:'inherit',timeout:15000});
assert.equal(check.status,0,'Rejected. Keep this directory out of packs until corrected.');
