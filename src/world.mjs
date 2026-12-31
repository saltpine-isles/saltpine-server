// The seam between the server and the game. The server (game.rs) runs this once, beside the engine's own files, and calls
// the functions it leaves in `game`; the world itself is run by the same class as in the standalone game (js/host/host.mjs).
// native: what the server lends: say(client, event, text), keep(name, text or null), random(), log(text).
import {Host,isWalker} from './js/host/host.mjs'
import {Store} from './js/host/store.mjs'
/*KIT*/
const clients=new Map()
let host
globalThis.game={
 open(entries,options){
  const store=new Store(entries.map(([n,text,when])=>[n,{text,when}]),(n,e)=>native.keep(n,e?.text??null))
  host=new Host(store,{...options,kit:typeof kit=='undefined'?null:kit,random:native.random,calm:true})
 },
 step(){host.step()},
 tell(){host.crowd.tell()},
 // an autosave every hour, when something happened
 hour(){if(host.s.tick!==host.autoTick){host.autosave();host.autoTick=host.s.tick}},
 save(){host.save()},
 ask(method,path,body,me,role){const r=host.ask({method,path,body,me,role});return [r.status,r.type??'',r.body??'']},
 enter(id,from,me,role,walk){const w=isWalker(walk)?walk:null,c={from,me,role,walker:w,say:(event,text)=>native.say(id,event??'',text)};clients.set(id,c);host.enter(c,w)},
 leave(id){const c=clients.get(id);if(c){clients.delete(id);host.leave(c,c.walker)}}
}
