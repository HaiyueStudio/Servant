import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import assert from 'node:assert/strict';
import {clip} from './clip.mjs';
clip('idle',4.8,'loop',[[0,0],[1.52,1],[1.58,2],[1.7,1],[1.76,0],[4,1],[4.06,2],[4.16,1],[4.22,0]],
  [[0,6],[0.6,4],[1.2,1],[1.8,4],[2.4,6],[3,4],[3.6,1],[4.2,4],[4.8,6]]);
clip('wave',1.2,'hold',[[0,3],[.14,4],[.32,5],[.5,4],[.68,5],[.86,4],[1.04,3],[1.16,0]],
  [[0,6],[.1,11],[.22,-6],[.36,5],[.52,-4],[.72,5],[.88,-4],[1.12,6],[1.2,6]]);
// The generated panda's feet are 500 px apart. Compensate in the UV track.
clip('maple-idle',5.6,'loop',[[0,0],[2.2,1],[2.28,2],[2.54,1],[2.64,0]],
  [[0,5],[1.4,2],[2.8,5],[4.2,2],[5.6,5]],'maple','maple.png',500);
clip('maple-wave',1.65,'hold',[[0,3],[.22,4],[.42,5],[.72,4],[.96,5],[1.22,4],[1.41,3],[1.56,0]],
  [[0,5],[.14,8],[.42,0],[.78,4],[1.16,1],[1.65,5]],'maple','maple.png',500);
// The extra clip never enters the Rust binary. Author this after building, too.
for (const [role,uri,stride,prefix] of [['whale','atlas.png',512,''],['maple','maple.png',500,'maple-']]) {
  const dir='packs/'+role+'/bow';
  if (!process.argv.includes('--check')) mkdirSync(dir,{recursive:true});
  const manifest={version:1,role,name:'午后问候',atlas:uri,idle:prefix+'idle.hya',wave:prefix+'wave.hya',extra:'bow.hya',action:'鞠躬致意'};
  const data=JSON.stringify(manifest,null,2)+'\n';
  if (process.argv.includes('--check')) assert.equal(readFileSync(dir+'/pack.json','utf8'),data);
  else writeFileSync(dir+'/pack.json',data);
  clip('bow',1.9,'hold',[[0,0],[.16,1],[.26,2],[1.04,1],[1.18,0],[1.36,3],[1.54,4],[1.72,3],[1.84,0]],
    [[0,4],[.14,-2],[.35,10],[.52,20],[.78,20],[1.04,9],[1.24,0],[1.48,5],[1.9,4]],role,uri,stride,dir);
}
