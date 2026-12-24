// The host's filing cabinet (site/js/host/store.mjs of the engine) in a folder: 'saves/first-light' is saves/first-light.json there.
// Every file is written beside itself and then renamed, so a power cut leaves the old one or the new one, never half.
import fs from 'node:fs'
import path from 'node:path'
import {Store} from './site/js/host/store.mjs'
const NAME=/^([a-z0-9-]+\/)*[a-z0-9-]+$/
export function fileStore(root,log=console.log){
 const at=n=>{if(!NAME.test(n))throw Error('Not a name for a file: '+n);return path.join(root,n+'.json')},entries=[]
 const read=dir=>{for(const e of fs.readdirSync(path.join(root,dir),{withFileTypes:true})){
  const n=dir+e.name
  if(e.isDirectory())read(n+'/')
  else if(n.endsWith('.json')&&NAME.test(n.slice(0,-5)))entries.push([n.slice(0,-5),{text:fs.readFileSync(path.join(root,n),'utf8'),when:fs.statSync(path.join(root,n)).mtimeMs}])
 }}
 fs.mkdirSync(root,{recursive:true});read('')
 const put=(n,e)=>{const f=at(n);fs.mkdirSync(path.dirname(f),{recursive:true});fs.writeFileSync(f+'.tmp',e.text);fs.renameSync(f+'.tmp',f)}
 // a full disk must not stop the game: what could not be written is tried again
 const late=new Map(),keep=(n,e)=>{try{if(e)put(n,e);else fs.rmSync(at(n),{force:true});late.delete(n)}catch(x){if(!late.has(n))log('Could not keep '+n+': '+x.message);late.set(n,e)}}
 setInterval(()=>{for(const [n,e] of [...late])keep(n,e)},10e3).unref()
 return new Store(entries,keep)
}
