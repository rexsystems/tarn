// Daily mixes: right songs at the right hour, no repeats, stable for a day.
import { dailyMixes } from '../../src/lib/mixes.ts';
import { test } from 'node:test';
import assert from 'node:assert';

test('daily mixes', () => {
const T=(id,a,x={})=>({id,title:'Song '+id,artists:[a],artist_ids:['UC'+a],duration:200,cover:null,...x});
const now=new Date(2026,11,22,9,0,0); const at=(d,h)=>Math.floor(new Date(2026,11,22-d,h,10).getTime()/1000);
const L=[]; 
for(let d=100;d>=0;d--) { for(let k=0;k<4;k++){ const i=(d*4+k)%24; L.push({at:at(d,8),secs:190,track:T('m'+i,'A'+(i%9))}); }
 for(let k=0;k<4;k++){ const i=(d*3+k)%20; L.push({at:at(d,23),secs:190,track:T('n'+i,'B'+(i%8))}); }
 if(d>40) L.push({at:at(d,15),secs:190,track:T('o'+(d%20),'C'+(d%7))}); }
L.sort((a,b)=>a.at-b.at);
const inp={listens:L,skips:[1,2,3,4,5].map(i=>({at:at(i,8),id:'m1'})).concat([{at:at(1,8),id:'o3'}]),liked:Array.from({length:30},(_,i)=>T('l'+i,'A'+(i%9))),disliked:['m2'],now};
const m=dailyMixes(inp); const by=Object.fromEntries(m.map(x=>[x.id,x.tracks]));

assert.equal(m[0].id,'morning');
assert.deepEqual(new Set(m.map(x=>x.id)),new Set(['daily','morning','night','rediscover']));
for(const x of m){ const ids=x.tracks.map(t=>t.id); assert.equal(new Set(ids).size,ids.length); assert(!ids.includes('m2')); 
 const c={}; for(const t of x.tracks) c[t.artists[0]]=(c[t.artists[0]]||0)+1; assert(Math.max(...Object.values(c))<=3);
 let adj=0; for(let i=1;i<x.tracks.length;i++) if(x.tracks[i].artists[0]===x.tracks[i-1].artists[0]) adj++; assert(adj<=1,'adj '+x.id+adj); }
assert(by.night.every(t=>/^[nl]/.test(t.id))); assert(by.morning.every(t=>/^[ml]/.test(t.id)));
assert(by.rediscover.every(t=>/^[ol]/.test(t.id)));
assert.deepEqual(dailyMixes(inp),m);
const tm=dailyMixes({...inp,now:new Date(2026,11,23,9)}); assert.notDeepEqual(tm[0].tracks.map(t=>t.id),m[0].tracks.map(t=>t.id));
// skipped a lot, played less -> gone
const s=dailyMixes({...inp,skips:Array.from({length:400},()=>({at:at(0,8),id:'m3'}))}); assert(s.every(x=>!x.tracks.some(t=>t.id==='m3')));
assert.deepEqual(dailyMixes({listens:[],skips:[],liked:[],disliked:[]}),[]);
assert.deepEqual(dailyMixes({listens:[],skips:[],liked:inp.liked,disliked:[]}),[]);
});
