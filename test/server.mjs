// Needs the game in site/: node engine/tools/join.mjs site art
// The server from outside: who gets in, what it takes, and what is still there after it was stopped.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import http from 'node:http'
import {spawn} from 'node:child_process'
const tmp=fs.mkdtempSync(path.join(os.tmpdir(),'saltpine-')),PORT=18742,at='http://localhost:'+PORT,root=path.resolve(import.meta.dirname,'..')
async function start(env={}){
 const p=spawn(process.execPath,[path.join(root,'server.mjs')],{env:{PATH:process.env.PATH,PORT,DATA:tmp+'/data',PACKS:tmp+'/packs',...env},stdio:['ignore','pipe','inherit']})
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
const L=await (await fetch(at+'/api/worlds',{headers:{Cookie}})).json();assert.equal(L.current.companies[0].name,'Two Friends');assert.equal(L.saves[0].name,'Good Day');assert.equal(L.most,4)
assert.equal((await fetch(at+'/api/worlds',{headers:{Cookie:'saltpine=wrong'}})).status,401)
for(let k=0;k<25;k++)await enter('no'+k);assert.equal((await enter('periwinkle')).status,429,'guessing is slowed down')
await on.stop()
on=await start({FROM:'10.0.0.0/8',PROXY:'1'});assert.equal((await raw('/',{Host:'localhost','X-Forwarded-For':'10.1.2.3, 8.8.8.8'})).status,403);assert.equal((await raw('/',{Host:'localhost','X-Forwarded-For':'8.8.8.8, 10.1.2.3'})).status,200);await on.stop()
// --- the base game alone
on=await start({ART:'0',SEA:'2'});assert.equal((await (await fetch(at+'/api/worlds')).json()).most,2);assert.match(await (await fetch(at+'/js/config.mjs')).text(),/^export const art=null$/m);for(const p of ['/walk','/art/LICENSE.md'])assert.equal((await fetch(at+p)).status,404,p);assert.equal((await fetch(at+'/api/worlds')).status,200);await on.stop()
fs.rmSync(tmp,{recursive:true});console.log('The server holds')
