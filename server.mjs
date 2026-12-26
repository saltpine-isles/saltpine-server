// Saltpine for several people: this serves the game and keeps the one world they share. The world is run by the same
// class as in the standalone game (site/js/host/host.mjs); here it speaks HTTP. No packages needed.
//   node engine/tools/join.mjs site art && node server.mjs          then http://localhost:8742
// It answers nobody but this machine until it is told more. All settings are in the environment: see README.md.
import http from 'node:http'
import fs from 'node:fs'
import path from 'node:path'
import {createHash,timingSafeEqual} from 'node:crypto'
import {gzipSync} from 'node:zlib'
import {BlockList,isIPv6} from 'node:net'
import {Host,BIG,isWalker} from './site/js/host/host.mjs'
import {fileStore} from './files.mjs'

const E=process.env,list=v=>(v||'').split(',').map(x=>x.trim()).filter(Boolean),here=import.meta.dirname
const PORT=+(E.PORT||8742),DATA=E.DATA||path.join(here,'data'),SITE=path.join(here,'site'),PACKS=E.PACKS||path.join(here,'packs')
const hosts=new Set(['localhost','127.0.0.1','[::1]',...list(E.HOSTS).map(h=>h.toLowerCase())]),WORD=E.WORD||'',PROXY=E.PROXY=='1',OFFER=list(E.OFFER||'above,walk,workshop,wardrobe'),ART=E.ART!='0'&&fs.existsSync(path.join(SITE,'art/js/kit.mjs')) // without the art part it is the base game alone
const near=new BlockList();for(const n of list(E.FROM)){const [ip,bits]=n.split('/'),six=isIPv6(ip);near.addSubnet(ip,+(bits??(six?128:32)),six?'ipv6':'ipv4')}
const fence=list(E.FROM).length>0

// --- the game's files, read once: whoever plays gets the version that runs here, whatever happens to the folder ------
const kinds={'.html':'text/html; charset=utf-8','.mjs':'text/javascript','.webp':'image/webp','.png':'image/png','.ogg':'audio/ogg','.json':'application/json','.svg':'image/svg+xml','.txt':'text/plain; charset=utf-8','.md':'text/plain; charset=utf-8'}
const walk=(root,ok=()=>true)=>fs.existsSync(root)?fs.readdirSync(root,{recursive:true}).map(f=>f.split(path.sep).join('/')).filter(f=>kinds[path.extname(f)]&&!/(^|\/)\./.test(f)&&ok(f)&&fs.statSync(path.join(root,f)).isFile()).sort():[]
const packs=fs.existsSync(PACKS)?fs.readdirSync(PACKS).filter(d=>/^[\w-]+$/.test(d)&&fs.existsSync(path.join(PACKS,d,'pack.json'))).sort():[]
const files=new Map(),sum=createHash('sha256')
for(const f of walk(SITE,f=>ART||!f.startsWith('art/'))){const d=fs.readFileSync(path.join(SITE,f));files.set('/'+f,d);sum.update(f).update(d)}
const build=sum.update(JSON.stringify([packs,OFFER])).digest('hex').slice(0,10)
{ // the copy handed out plays here and not alone in the browser
 let c=files.get('/js/config.mjs').toString()
 for(const [k,v] of Object.entries({server:'api/',art:ART?'art/js/':null,packs:packs.map(p=>'packs/'+p),offer:OFFER,build})){const line=new RegExp('^export const '+k+'=.*$','m');if(!line.test(c))throw Error('config.mjs has no '+k);c=c.replace(line,()=>'export const '+k+'='+JSON.stringify(v))}
 files.set('/js/config.mjs',Buffer.from(c))
}
for(const [f,d] of files)files.set(f,{d,z:/\.(html|mjs|json|svg)$/.test(f)?gzipSync(d):null,type:kinds[path.extname(f)],tag:'"'+createHash('sha256').update(d).digest('hex').slice(0,16)+'"'})

// --- the world ---------------------------------------------------------------------------------------------------------
const host=new Host(fileStore(DATA),{bring:E.BRING!='0',most:+(E.SEA||4),code:build,kit:ART?(await import('./site/art/js/kit.mjs')).kit:null});host.start()
for(const q of ['SIGTERM','SIGINT'])process.on(q,()=>{host.save();process.exit(0)}) // stopping keeps everything up to that moment

// --- who may come in ---------------------------------------------------------------------------------------------------
const pass=createHash('sha256').update('saltpine '+WORD).digest('hex'),same=(a,b)=>{const [x,y]=[a,b].map(v=>createHash('sha256').update(String(v)).digest());return timingSafeEqual(x,y)}
const door=wrong=>`<!doctype html><meta charset=utf-8><meta name=viewport content="width=device-width"><title>Saltpine Isles</title><style>body{font:18px system-ui;background:#17414f;color:#f3ead2;display:grid;place-items:center;min-height:90vh}form{display:grid;gap:12px;max-width:20em}input,button{font:inherit;padding:8px}</style><form method=post action="/enter"><b>Saltpine Isles</b><label for=w>${wrong?'That is not the word. Try again':'This server asks for its word'}</label><input id=w name=word type=password autofocus required><button>Enter</button></form>`
let tries=0;setInterval(()=>{tries=Math.max(0,tries-1)},1000).unref() // guessing goes at one a second, for everybody together
const local=a=>a=='127.0.0.1'||a=='::1'

http.createServer((req,res)=>{
 const say=(m,status=400,type='text/plain; charset=utf-8')=>{res.writeHead(status,{'Content-Type':type});res.end(m)}
 let from=(req.socket.remoteAddress||'').replace(/^::ffff:/,'');if(PROXY)from=list(req.headers['x-forwarded-for']).at(-1)||from
 res.setHeader('X-Content-Type-Options','nosniff');res.setHeader('Referrer-Policy','same-origin');res.setHeader('Content-Security-Policy',"frame-ancestors 'self'");res.setHeader('Cache-Control','no-store')
 const name=String(req.headers.host||'').toLowerCase()
 if(!hosts.has(name.replace(/:\d+$/,'')))return say('This server does not go by that name. Whoever runs it can add it to HOSTS.',403)
 if(fence&&!local(from)&&!near.check(from,isIPv6(from)?'ipv6':'ipv4'))return say('This server is not open to your network.',403)
 let url;try{url=new URL(req.url,'http://x')}catch{return say('Missing',404)}
 const p=url.pathname,post=req.method=='POST'
 if(p=='/api/hello')return say(JSON.stringify({saltpine:build}),200,'application/json')
 // orders come from this server's own pages, never from another site a player has open
 if(post){let o='';try{o=new URL(req.headers.origin).host}catch{}if(o!==name)return say('Orders are taken from the game’s own page only',403)}
 const body=(most,then)=>{let n=0;const parts=[];req.on('data',b=>{n+=b.length;if(n<=most)parts.push(b)});req.on('end',()=>n>most?say('That is too much at once',413):then(Buffer.concat(parts).toString()))}
 if(WORD){
  if(p=='/enter'&&post)return body(1000,t=>{
   if(tries>=20)return say('Too many tries. Wait a little.',429)
   if(!same(new URLSearchParams(t).get('word'),WORD)){tries++;return say(door(true),401,kinds['.html'])}
   res.writeHead(303,{Location:'/','Set-Cookie':'saltpine='+pass+'; Path=/; HttpOnly; SameSite=Lax; Max-Age=31536000'+(PROXY?'; Secure':'')});res.end()
  })
  if(!same(list((req.headers.cookie||'').replace(/;/g,',')).find(c=>c.startsWith('saltpine='))?.slice(9),pass))return p.startsWith('/api/')?say('This server asks for its word',401):say(door(false),401,kinds['.html'])
 }
 if(p.startsWith('/api/')){
  const what=p.slice(5)
  if(what=='events'&&!post){
   if(host.clients.size>=200)return say('This server is full',503)
   const w=url.searchParams.get('walk'),walker=isWalker(w)?w:null
   res.writeHead(200,{'Content-Type':'text/event-stream','X-Accel-Buffering':'no'})
   // somebody whose line has been stuck for long is let go; the page comes back by itself
   const c={from,say:(event,text)=>{if(res.writableLength>8e6)return res.destroy();res.write((event?'event: '+event+'\n':'')+'data: '+text+'\n\n')}}
   res.on('close',()=>host.leave(c,walker));host.enter(c,walker);return
  }
  const answer=t=>{const r=host.ask({method:req.method,path:what,body:t});if(r.type)res.setHeader('Content-Type',r.type+(r.type=='text/plain'?'; charset=utf-8':''));res.writeHead(r.status);res.end(r.body??undefined)}
  return post?body(what=='world'?BIG*2:65536,answer):req.method=='GET'?answer(''):say('Missing',404)
 }
 if(req.method!='GET'&&req.method!='HEAD')return say('Missing',404)
 const pack=p.match(/^\/packs\/([\w-]+)\/((?:[a-z0-9-]+\/)*[a-z0-9-]+\.(?:png|webp|json))$/)
 if(pack&&packs.includes(pack[1])){
  const f=path.join(PACKS,pack[1],pack[2]);let s;try{s=fs.statSync(f)}catch{return say('Missing',404)}
  const tag='"'+Math.round(s.mtimeMs)+'-'+s.size+'"';res.setHeader('Cache-Control','no-cache');res.setHeader('ETag',tag)
  if(req.headers['if-none-match']==tag){res.writeHead(304);return res.end()}
  res.writeHead(200,{'Content-Type':kinds[path.extname(f)]});return fs.createReadStream(f).on('error',()=>res.destroy()).pipe(res)
 }
 const f=files.get(p.endsWith('/')?p+'index.html':p)||files.get(p+'.html');if(!f&&files.has('/art'+p+'.html')){res.writeHead(302,{Location:'/art'+p+'.html'});return res.end()}if(!f)return say('Missing',404)
 res.setHeader('Cache-Control','no-cache');res.setHeader('ETag',f.tag);res.setHeader('Vary','Accept-Encoding') // asked about each time, sent only when changed
 if(req.headers['if-none-match']==f.tag){res.writeHead(304);return res.end()}
 const z=f.z&&/\bgzip\b/.test(req.headers['accept-encoding']||'');if(z)res.setHeader('Content-Encoding','gzip')
 res.writeHead(200,{'Content-Type':f.type,'Content-Length':(z?f.z:f.d).length});res.end(req.method=='HEAD'?undefined:z?f.z:f.d)
}).listen(PORT,()=>console.log('Saltpine '+build+' on http://localhost:'+PORT+' · answers to '+[...hosts].join(', ')+(fence?' · from '+E.FROM:'')+(WORD?' · asks for its word':'')+(ART?'':' · the base game alone')+(packs.length?' · art: '+packs.join(', '):'')))
