// Author-time only. The public Haiyue encoder validates each template twice.
import {mkdirSync} from 'node:fs';
import {clip} from './clip.mjs';
if (!process.argv.includes('--check')) mkdirSync('authoring/hya',{recursive:true});
const track=(name,frames,poses,offsets,kind='hold')=>{
  const seconds=frames/24;
  const keys=p=>p.map(([f,v])=>[f/24,v]);
  clip(name,seconds,kind,keys(poses),keys(offsets),'whale','atlas.png',512,'authoring/hya');
};
track('idle',120,[[0,0],[42,1],[46,0],[97,1],[100,0]],[[0,5],[30,1],[60,5],[90,1],[120,5]],'loop');
track('wave',32,[[0,0],[2,2],[6,3],[12,2],[16,3],[23,2],[28,0]],[[0,5],[6,-3],[10,5],[16,-3],[32,5]]);
track('shy',54,[[0,0],[4,4],[13,5],[34,4],[44,1],[48,0]],[[0,5],[6,2],[13,10],[23,8],[32,10],[43,4],[54,5]]);
track('sleepy',84,[[0,0],[7,4],[27,5],[66,4],[74,1],[80,0]],[[0,5],[13,1],[30,12],[47,8],[60,12],[76,5],[84,5]]);
track('cheer',46,[[0,0],[3,4],[9,5],[20,4],[25,5],[34,4],[41,0]],[[0,5],[6,13],[12,-5],[19,10],[27,-5],[34,9],[46,5]]);
