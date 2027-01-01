// Needs the game in site/: node engine/tools/join.mjs site art
//   cargo build --release && node engine/tools/join.mjs site art && node test/server.mjs     (SERVER: another binary)
// The server from outside: who gets in, what it takes, and what is still there after it was stopped.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import http from 'node:http'
import {spawn} from 'node:child_process'
const tmp=fs.mkdtempSync(path.join(os.tmpdir(),'saltpine-')),PORT=18742,at='http://localhost:'+PORT,root=path.resolve(import.meta.dirname,'..')
async function start(env={}){
 const p=spawn(process.env.SERVER||path.join(root,'target/release/saltpine-server'),[],{cwd:root,env:{PATH:process.env.PATH,PORT,DATA:tmp+'/data',PACKS:tmp+'/packs',...env},stdio:['ignore','pipe','inherit']})
 await new Promise((yes,no)=>{p.stdout.on('data',d=>/ on http/.test(d)&&yes());p.on('exit',c=>no(Error('the server ended: '+c)))})
 return {stop:()=>new Promise(r=>{p.removeAllListeners('exit');p.on('exit',r);p.kill('SIGTERM')})}
}
// fetch does not let a program choose its Host
const raw=(p,headers={},method='GET',body)=>new Promise((yes,no)=>{const q=http.request({port:PORT,host:'127.0.0.1',path:p,method,headers},r=>{let t='';r.on('data',d=>t+=d);r.on('end',()=>yes({status:r.statusCode,text:t,headers:r.headers}))});q.on('error',no);q.end(body)})
const send=(p,o,headers={})=>fetch(at+'/api/'+p,{method:'POST',headers:{Origin:at,...headers},body:JSON.stringify(o)})
// listens until `ok` likes a message
async function hear(p,ok,headers={}){
 const stop=new AbortController(),r=await fetch(at+'/api/'+p,{signal:stop.signal,headers});assert.equal(r.status,200);let t=''
 for await(const d of r.body.pipeThrough(new TextDecoderStream())){t+=d;const l=t.split('\n\n');t=l.pop();for(const m of l){const o=JSON.parse(m.slice(m.indexOf('data: ')+6));if(ok(o,m)){stop.abort();return o}}}
}
fs.mkdirSync(tmp+'/packs/mine/art',{recursive:true});fs.writeFileSync(tmp+'/packs/mine/pack.json','{"files":["art/a.webp"]}');fs.writeFileSync(tmp+'/packs/mine/art/a.webp','picture');fs.writeFileSync(tmp+'/packs/secret.json','{}')
let on=await start()
// --- the game's files
const page=await fetch(at+'/');assert.equal(page.status,200);assert.match(await page.text(),/js\/board\/main\.mjs/);assert.equal((await fetch(at+'/',{headers:{'If-None-Match':page.headers.get('etag')}})).status,304)
assert.equal((await fetch(at+'/walk')).status,200,'pages answer without .html')
const conf=await (await fetch(at+'/js/config.mjs')).text(),build=conf.match(/^export const build="(\w{10})"$/m)?.[1];assert.ok(build);assert.match(conf,/^export const server="api\/"$/m);assert.match(conf,/^export const packs=\["packs\/mine"\]$/m)
assert.equal(await (await fetch(at+'/packs/mine/art/a.webp')).text(),'picture')
for(const p of ['/packs/mine/../secret.json','/packs/secret.json','/packs/mine/%2e%2e/secret.json','/../server/server.mjs','/server/server.mjs','/%2e%2e/README.md','/api/worlds/../world','/js','/nothing'])assert.equal((await raw(p,{Host:'localhost'})).status,404,p)
for(const p of ['/LICENSE.txt','/NOTICE.txt','/art/LICENSE.md','/art/NOTICE.txt'])assert.equal((await fetch(at+p)).status,200,p)
// --- who gets in
assert.equal((await raw('/',{Host:'elsewhere.example'})).status,403,'a name it was not told');assert.equal((await raw('/api/worlds',{Host:'elsewhere.example:'+PORT})).status,403)
const join=JSON.stringify({kind:'join',name:'Stranger'})
for(const h of [{},{Origin:'https://elsewhere.example'},{Origin:'null'},{Origin:'http://localhost:1'}])assert.equal((await raw('/api/act',{Host:'localhost:'+PORT,...h},'POST',join)).status,403,'orders from '+JSON.stringify(h))
assert.equal((await send('designs',{op:'new',x:'x'.repeat(70000)})).status,413)
assert.equal((await fetch(at+'/api/act',{method:'POST',headers:{Origin:at},body:'nonsense'})).status,400)
// --- playing: one sees what the other does, and the version is the one of the files
const first=await hear('events',m=>m.full);assert.equal(first.full.code,build);assert.equal(first.full.seed,undefined)
const seen=hear('events',m=>m.ops&&JSON.stringify(m.ops).includes('Two Friends'));await new Promise(r=>setTimeout(r,300))
const made=await (await send('act',{kind:'join',name:'Two Friends'})).json();assert.ok(made.id);await seen
await hear('events?walk=wabcdefgh',(m,t)=>t.startsWith('event: walk')||m.full)
assert.equal((await send('world',{op:'save',name:'Good Day',who:made.id})).status,200)
// --- stopped and started again
await on.stop();const file=JSON.parse(fs.readFileSync(tmp+'/data/world.json'));assert.equal(file.co[made.id].name,'Two Friends');assert.ok(fs.existsSync(tmp+'/data/saves/good-day.json'));assert.ok(!fs.readdirSync(tmp+'/data').some(f=>f.endsWith('.tmp')))
on=await start({WORD:'periwinkle',HOSTS:'Gamebox.local',FROM:'10.0.0.0/8'})
assert.equal((await raw('/',{Host:'gamebox.local:'+PORT})).status,401);assert.equal((await fetch(at+'/api/worlds')).status,401);assert.equal((await fetch(at+'/js/config.mjs')).status,401);assert.equal((await fetch(at+'/api/hello')).status,200)
const enter=(word,h={Origin:at})=>fetch(at+'/enter',{method:'POST',redirect:'manual',headers:{'Content-Type':'application/x-www-form-urlencoded',...h},body:'word='+word})
assert.equal((await enter('wrong')).status,401);const good=await enter('periwinkle');assert.equal(good.status,303);const Cookie=good.headers.get('set-cookie').split(';')[0]
const L=await (await fetch(at+'/api/worlds',{headers:{Cookie}})).json();assert.equal(L.current.companies[0].name,'Two Friends');assert.equal(L.saves,undefined)
assert.equal((await fetch(at+'/api/worlds',{headers:{Cookie:'saltpine=wrong'}})).status,401)
// a word and no admins: the worlds stay as they are, for everybody
assert.equal(L.admin,false);assert.equal(L.admins,false);assert.equal((await send('world',{op:'new'},{Cookie})).status,403);assert.equal((await fetch(at+'/enter?as=admin',{method:'POST',redirect:'manual',headers:{Origin:at,'Content-Type':'application/x-www-form-urlencoded'},body:'word='})).status,401)
for(let k=0;k<25;k++)await enter('no'+k);assert.equal((await enter('periwinkle')).status,429,'guessing is slowed down');assert.equal((await fetch(at+'/api/worlds',{headers:{Cookie}})).status,200,'but not for who is in already')
// before the word there is nothing to be had: no name of a file, no version, no world, and no cookie but the pass
for(const p of ['/','/js/config.mjs','/nothing','/art/js/kit.mjs','/packs/mine/art/a.webp','/api/worlds','/api/events','/api/../x','/%2e%2e/x']){const r=await raw(p,{Host:'localhost:'+PORT});assert.equal(r.status,401,p);assert.equal(r.headers['set-cookie'],undefined);assert.ok(!r.text.includes(build)&&!/mjs|Two Friends/.test(r.text))}
for(const h of [{Origin:at},{}])assert.ok([401,403].includes((await raw('/api/act',{Host:'localhost:'+PORT,...h},'POST',join)).status))
assert.match((await raw('/',{Host:'localhost'})).headers['content-security-policy'],/^default-src 'none'/)
await on.stop()
// the pass outlives a restart and not a change of the word; a proxy's https makes for stricter cookies
on=await start({WORD:'periwinkle'});assert.equal((await fetch(at+'/api/worlds',{headers:{Cookie}})).status,200);await on.stop();assert.equal(fs.statSync(tmp+'/data/door.key').mode&0o777,0o600)
on=await start({WORD:'honeysuckle'});assert.equal((await fetch(at+'/api/worlds',{headers:{Cookie}})).status,401);await on.stop()
on=await start({WORD:'periwinkle',PROXY:'1'})
const knock=(word,ip)=>raw('/enter',{Host:'localhost:'+PORT,Origin:'https://localhost:'+PORT,'X-Forwarded-For':'1.1.1.1, '+ip,'Content-Type':'application/x-www-form-urlencoded'},'POST','word='+word)
assert.equal((await knock('x'.repeat(3000),'5.5.5.5')).status,400,'nobody reads that much');for(let k=0;k<15;k++)await knock('no','6.6.6.6');assert.equal((await knock('periwinkle','6.6.6.6')).status,429);const in_=await knock('periwinkle','7.7.7.7');assert.equal(in_.status,303,'a stranger who guesses shuts nobody else out');assert.match(in_.headers['set-cookie'][0],/^__Host-saltpine=[0-9a-f]{64}; Path=\/; HttpOnly; SameSite=Lax; Max-Age=31536000; Secure$/);assert.match(in_.headers['strict-transport-security'],/max-age/)
await on.stop()
// --- admins: a word of their own, given at the door or later inside, and worlds for nobody else
on=await start({WORD:'periwinkle',ADMIN:'marmalade'})
{const jar=r=>r.headers.getSetCookie().map(c=>c.split(';')[0]),A=async(word,cookie)=>{const r=await fetch(at+'/enter?as=admin',{method:'POST',redirect:'manual',headers:{Origin:at,Cookie:cookie,'Content-Type':'application/x-www-form-urlencoded'},body:'word='+word});return {status:r.status,jar:jar(r)}}
 const p=jar(await enter('periwinkle'));assert.equal(p.length,1);const player=p[0],worlds=c=>fetch(at+'/api/worlds',{headers:{Cookie:c}}).then(r=>r.json())
 let l=await worlds(player);assert.deepEqual([l.admin,l.admins,l.saves],[false,true,undefined])
 for(const o of [{op:'new'},{op:'save',name:'x'},{op:'load',file:'saves/good-day'},{op:'delete',file:'saves/good-day'}])assert.equal((await send('world',o,{Cookie:player})).status,403);for(const f of ['worlds/current','files/current','files/saves/good-day'])assert.equal((await fetch(at+'/api/'+f,{headers:{Cookie:player}})).status,403)
 assert.equal((await A('periwinkle',player)).status,401,'the players’ word makes no admin');assert.equal((await send('world',{op:'new'},{Cookie:player+'; '+player.replace('saltpine=','saltpine-admin=')})).status,403,'nor does the players’ pass')
 const a=await A('marmalade',player);assert.equal(a.status,303);const admin=player+'; '+a.jar.find(c=>c.startsWith('saltpine-admin='));l=await worlds(admin);assert.equal(l.admin,true);assert.equal(l.saves[0].name,'Good Day');assert.equal(l.most,4)
 assert.equal((await fetch(at+'/api/files/current',{headers:{Cookie:admin}})).status,200);assert.equal((await send('world',{op:'save',name:'By an admin'},{Cookie:admin})).status,200);assert.equal((await send('world',{op:'delete',file:'saves/by-an-admin'},{Cookie:admin})).status,200)
 const both=jar(await enter('marmalade'));assert.equal(both.length,2,'at the front door it opens both')
 assert.equal((await raw('/api/world',{Host:'localhost:'+PORT,Origin:'https://elsewhere.example',Cookie:admin},'POST','{"op":"new"}')).status,403)
 await on.stop();for(const f of ['door.key','admin.key'])assert.equal(fs.statSync(tmp+'/data/'+f).mode&0o777,0o600);on=await start({WORD:'periwinkle',ADMIN:'gooseberry'});assert.equal((await worlds(admin)).admin,false,'another word, and nobody is one any more');await on.stop()
 on=await start({WORD:'periwinkle',ADMIN:'periwinkle'});assert.equal(jar(await enter('periwinkle')).length,1);assert.equal((await worlds(player)).admins,false,'one word for both makes nobody an admin');await on.stop()
 on=await start({ADMIN:'marmalade'});l=await (await fetch(at+'/api/worlds')).json();assert.deepEqual([l.admin,l.admins],[false,true],'no word for players: they walk in, and are only players');await on.stop()
}
on=await start({FROM:'10.0.0.0/8',PROXY:'1'});assert.equal((await raw('/',{Host:'localhost','X-Forwarded-For':'10.1.2.3, 8.8.8.8'})).status,403);assert.equal((await raw('/',{Host:'localhost','X-Forwarded-For':'8.8.8.8, 10.1.2.3'})).status,200);await on.stop()
// --- the door of another program behind the same proxy: the same word, and nothing of this game
on=await start({WORD:'periwinkle',ADMIN:'marmalade',PROXY:'1',BESIDE:'Tea.example=Tea & <Cake>, plain.example'})
{const ask=(uri,h={})=>raw('/',{Host:'tea.example','X-Forwarded-For':'9.9.9.1','X-Forwarded-Uri':uri,...h}),say=(word,to='',from='9.9.9.1',h={})=>raw('/enter'+to,{Host:'tea.example',Origin:'https://tea.example','X-Forwarded-For':from,'Content-Type':'application/x-www-form-urlencoded',...h},'POST','word='+word)
 let r=await ask('/?room=ours');assert.equal(r.status,401);assert.match(r.text,/<title>Tea &amp; &lt;Cake><.title>/);assert.match(r.text,/action="\/enter\?to=%2F%3Froom%3Dours"/);assert.doesNotMatch(r.text,/Saltpine/)
 for(const u of ['/','//evil.example','/"><b>','/enter','https://evil.example/'])assert.match((await ask(u)).text,/action="\/enter">/,u)
 r=await ask('/api/room/ours?key=abc');assert.equal(r.status,401);assert.doesNotMatch(r.text,/form/)
 assert.equal((await raw('/',{Host:'plain.example'})).status,401);assert.equal((await raw('/',{Host:'other.example'})).status,403)
 r=await say('wrong','?to=%2F%3Froom%3Dours');assert.equal(r.status,401);assert.match(r.text,/to=%2F%3Froom%3Dours/,'a wrong word forgets nothing')
 assert.equal((await say('periwinkle','','9.9.9.1',{Origin:'https://localhost'})).status,403,'the word comes from that name’s own page')
 r=await say('periwinkle','?to=%2F%3Froom%3Dours');assert.equal(r.status,303);assert.equal(r.headers.location,'/?room=ours');assert.match(r.headers['set-cookie'][0],/^__Host-saltpine=[0-9a-f]{64}; Path=\/; HttpOnly/);const Cookie=r.headers['set-cookie'][0].split(';')[0]
 for(const t of ['//evil.example','https://evil.example','%2F%2Fevil.example','/%5Cevil.example','/%0d%0aX:y'])assert.equal((await say('periwinkle','?to='+t)).headers.location,'/',t)
 for(const p of ['/','/api/worlds','/api/hello','/js/config.mjs','/api/events']){const r=await raw(p,{Host:'tea.example',Cookie});assert.equal(r.status,204,p);assert.equal(r.text,'');assert.equal(r.headers['set-cookie'],undefined)}
 assert.equal((await say('marmalade')).status,303);for(let k=0;k<12;k++)await say('no','','9.9.9.2');assert.equal((await say('periwinkle','','9.9.9.2')).status,429)
}
await on.stop();await assert.rejects(start({BESIDE:'localhost'}))
// --- the base game alone
on=await start({ART:'0',SEA:'2'});assert.equal((await (await fetch(at+'/api/worlds')).json()).most,2);assert.match(await (await fetch(at+'/js/config.mjs')).text(),/^export const art=null$/m);for(const p of ['/walk','/art/LICENSE.md'])assert.equal((await fetch(at+p)).status,404,p);assert.equal((await fetch(at+'/api/worlds')).status,200);await on.stop()
// --- fog, and whose company is whose: two browsers, each with its own cookie
fs.rmSync(tmp+'/data',{recursive:true});on=await start()
const browser=async()=>{
 const r=await fetch(at+'/'),set=r.headers.getSetCookie().find(c=>c.startsWith('saltpine-me='));assert.match(set,/^saltpine-me=[0-9a-f]{64}; Path=\/; HttpOnly; SameSite=Lax; Max-Age=/);const Cookie=set.split(';')[0]
 return {Cookie,full:()=>hear('events',m=>m.full,{Cookie}).then(m=>({...m.full,...m.own})),post:async(p,o)=>{const r=await send(p,o,{Cookie}),t=await r.text();return r.ok?JSON.parse(t):{status:r.status,error:t}}}
}
const lit=w=>{let n=0;for(let k=0;k<w.t.runs.length;k+=2)if(w.t.runs[k]!='?')n+=w.t.runs[k+1];return n}
const ann=await browser(),ben=await browser(),eve=await browser();assert.notEqual(ann.Cookie,ben.Cookie)
assert.equal((await fetch(at+'/',{headers:{Cookie:ann.Cookie}})).headers.getSetCookie()[0].split(';')[0],ann.Cookie,'a browser keeps its secret')
assert.equal(lit(await ann.full()),0)
const A=(await ann.post('act',{kind:'join',name:'Ann',village:true})).id,B=(await ben.post('act',{kind:'join',name:'Ben'})).id,a=await ann.full(),b=await ben.full(),e=await eve.full()
assert.deepEqual([a.you,b.you,e.you],[A,B,null]);assert.ok(lit(a)>100&&lit(b)>100);assert.equal(lit(e),0);assert.notDeepEqual(a.t,b.t);assert.ok(Object.keys(a.b).length>3);assert.equal(Object.keys(b.b).filter(i=>i in a.b).length,0,'Ben sees nothing of Ann’s village')
assert.equal((await ben.post('act',{kind:'style',style:'nordic',who:A})).status,400);assert.equal((await ben.post('act',{kind:'pick',who:A})).status,400)
for(const p of ['worlds/current','files/current'])assert.equal((await fetch(at+'/api/'+p,{headers:{Cookie:ben.Cookie}})).status,403,p)
const code=['fish','wool'];assert.equal((await ann.post('act',{kind:'passcode',who:A,pics:code})).id,A);assert.equal((await eve.post('act',{kind:'pick',who:A,pics:['wool','fish']})).status,400);assert.equal((await eve.post('act',{kind:'pick',who:A,pics:code})).id,A);assert.equal((await eve.full()).you,A)
// out for a walk: Ben is not told where Ann is, on an island he has not seen; Eve, of the same company, is
{const hall=+Object.keys(a.b).find(i=>a.b[i].n=='hall'),w=Math.sqrt(a.t.runs.reduce((n,v,k)=>k%2?n+v:n,0)),spot=[hall%w+.5,Math.floor(hall/w)+.5,0,0,0]
 const people=await (await fetch(at+'/api/people')).json();assert.ok(Array.isArray(people))
 const heard=(who,id)=>{const l=[],stop=new AbortController();const done=(async()=>{const r=await fetch(at+'/api/events?walk='+id,{signal:stop.signal,headers:{Cookie:who.Cookie}});let t='';for await(const d of r.body.pipeThrough(new TextDecoderStream())){t+=d;const q=t.split('\n\n');t=q.pop();for(const m of q)if(m.startsWith('event: walk'))l.push(JSON.parse(m.slice(m.indexOf('data: ')+6)))}})().catch(()=>{});return {l,stop:()=>{stop.abort();return done}}}
 const la=heard(ann,'wannannann'),lb=heard(ben,'wbenbenben'),le=heard(eve,'weveeveeve');await new Promise(r=>setTimeout(r,400))
 const out=await send('walk',{id:'wannannann',at:spot,who:{name:'Ann',look:{}}},{Cookie:ann.Cookie});assert.equal(out.status,204,await out.text());await new Promise(r=>setTimeout(r,400))
 assert.ok(le.l.some(m=>m.at.wannannann),'Eve sees her');assert.ok(lb.l.length&&!lb.l.some(m=>m.at.wannannann),'Ben does not');await Promise.all([la.stop(),lb.stop(),le.stop()])
}
await on.stop();{const w=JSON.parse(fs.readFileSync(tmp+'/data/world.json'));assert.deepEqual(Object.keys(w.charts),[A,B]);const keys=fs.readFileSync(tmp+'/data/keys.json','utf8');assert.ok(keys.includes(JSON.stringify(code))&&!JSON.stringify(w).includes(JSON.stringify(code))&&!keys.includes(ann.Cookie.slice(12)));assert.ok(!JSON.stringify(w).includes(ann.Cookie.slice(12)),'the secret itself is written nowhere')}
on=await start();assert.equal((await ben.full()).you,B,'still his after a restart');await on.stop()
on=await start({FOG:'0'});assert.deepEqual((await ann.full()).t,(await ben.full()).t,'without fog all share one chart');assert.equal((await fetch(at+'/api/worlds/current')).status,200);assert.ok(!(await (await fetch(at+'/api/worlds/current')).text()).includes(JSON.stringify(code)));await on.stop()
// --- a world that breaks the game does so three times, and then steps aside for the last one that did not
{const W=tmp+'/data/world.json',good=JSON.parse(fs.readFileSync(W)),bad=structuredClone(good);fs.mkdirSync(tmp+'/data/autosave',{recursive:true});fs.writeFileSync(tmp+'/data/autosave/before-20261230.json',JSON.stringify({...good,name:'The last good one'}));bad.merchant.calls=[-1];bad.merchant.path=[];bad.merchant.wait=0;bad.name='Broken';fs.writeFileSync(W,JSON.stringify(bad))
 for(let k=0;k<3;k++){const p=spawn(process.env.SERVER||path.join(root,'target/release/saltpine-server'),[],{cwd:root,env:{PATH:process.env.PATH,PORT,DATA:tmp+'/data',FOG:'0'},stdio:['ignore','pipe','ignore']});await new Promise(r=>p.stdout.on('data',d=>/ on http/.test(d)&&r()));const s=new AbortController();fetch(at+'/api/events',{signal:s.signal}).then(async r=>{for await(const _ of r.body);}).catch(()=>{});assert.equal(await new Promise(r=>p.on('exit',r)),1);s.abort()}
 on=await start({FOG:'0'});const L=await (await fetch(at+'/api/worlds')).json();assert.equal(L.current.name,'The last good one');assert.ok(L.autosaves.some(w=>w.name=='Broken'),'nothing is lost');await on.stop()}
fs.rmSync(tmp,{recursive:true});console.log('The server holds')
