// The seam between the server and the game. The server (game.rs) runs this once, beside the engine's own files, and calls
// the functions it returns; the world itself is run by the same class as in the standalone game (js/host/host.mjs).
// native: what the server lends: say(client, event, text), keep(name, text or null), random(), log(text).
import {Host,isWalker} from './js/host/host.mjs'
import {Store} from './js/host/store.mjs'
/*KIT*/
export function open(entries,options){
 const clients=new Map(),native=globalThis.native
 const store=new Store(JSON.parse(entries).map(([n,text,when])=>[n,{text,when}]),(n,e)=>native.keep(n,e?.text??null))
 const host=new Host(store,{...JSON.parse(options),kit:typeof kit=='undefined'?null:kit,random:native.random})
 Object.assign(globalThis.game={},{
  step:()=>host.step(),
  tell:()=>host.crowd.tell(),
  // an autosave every hour, when something happened
  hour(){if(host.s.tick!==host.autoTick){host.autosave();host.autoTick=host.s.tick}},
  save:()=>host.save(),
  ask(method,path,body,me){const r=host.ask({method,path,body,me});return JSON.stringify([r.status,r.type??''])+'\n'+(r.body??'')},
  enter(id,from,me,walk){const w=isWalker(walk)?walk:null,c={from,me,walker:w,say:(event,text)=>native.say(id,event??'',text)};clients.set(id,c);host.enter(c,w)},
  leave(id){const c=clients.get(id);if(c){clients.delete(id);host.leave(c,c.walker)}}
 })
}
