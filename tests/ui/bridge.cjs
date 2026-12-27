// Exercise the production UI against the real engine. Only native OS actions
// (window events, dialogs and clipboard) are replaced in the test transport.
const {spawn}=require('node:child_process')
const readline=require('node:readline'), path=require('node:path')
const {chromium}=require('playwright-core')
const windows=process.platform==='win32'
const exe=path.resolve(__dirname,'../../src-tauri/target',process.env.EQS_UI_PROFILE||'debug','examples',windows?'review_bridge.exe':'review_bridge')
const dist=path.resolve(__dirname,'../../dist')
function makeRpc(fixture){
 const child=spawn(exe,[fixture],{stdio:['pipe','pipe','inherit']})
 const pending=[]
 let error
 function failed(err){error=err;for(const r of pending.splice(0)) r.reject(err)}
 child.once('error',failed)
 child.stdin.on('error',failed)
 child.once('close',(code,signal)=>failed(new Error('qa exited: '+(signal||code))))
 readline.createInterface({input:child.stdout}).on('line',line=>{
   const req=pending.shift()
   try {
    const reply=JSON.parse(line)
    if (reply.error!==undefined) req.reject(new Error(reply.error))
    else req.resolve(reply.value)
   } catch(e) {req.reject(e)}
 })
 const rpc=(command,args={})=>new Promise((resolve,reject)=>{
   if(error)return reject(error)
   pending.push({resolve,reject})
   child.stdin.write(JSON.stringify({command,args})+'\n')
 })
 rpc.close=()=>child.stdin.end()
 return rpc
}
function init(){
 let id=0
 const callbacks={},listeners={}
 window.calls=[]
 window.fire=(event,payload)=>{
   for(const [key,v] of Object.entries(listeners))if(v===event) callbacks[key]?.({event,payload,id:Number(key)})
 }
 window.__TAURI_EVENT_PLUGIN_INTERNALS__={unregisterListener:(event,id)=>delete listeners[id]}
 window.__TAURI_INTERNALS__={
  transformCallback:f=>{callbacks[++id]=f;return id},
  unregisterCallback:i=>delete callbacks[i],
  invoke:async(command,args={})=>{
   window.calls.push({command,args})
   switch(command){
   case 'plugin:event|listen': listeners[args.handler]=args.event;return args.handler
   case 'plugin:event|unlisten': delete listeners[args.eventId];return
   case 'open_source':return '模拟打开原表'
   case 'open_export':return
   case 'admin':
     if(args.op==='info')return {size:0,settings:{startup:true,watch:false}}
     if(args.op==='lock'){window.fire('library-locked');return}
     break
   }
   const response=JSON.parse(await window.__eqsRust(command,args))
   if(response.error!==undefined) throw response.error
   return response.value
  }
 }
}
async function mount(p,fixture){
 const rpc=makeRpc(fixture)
 p.once('close',rpc.close)
 await p.exposeFunction('__eqsRust',async(command,args)=>{
   try{return JSON.stringify({value:await rpc(command,args)})}
   catch(e){return JSON.stringify({error:e.message})}
 })
 await p.addInitScript(init)
 return rpc
}
async function launch(fixture,width=1320,height=840){
 const browser=await chromium.launch({headless:true,...(process.env.QA_BROWSER?{executablePath:process.env.QA_BROWSER}:windows?{channel:'msedge'}:{})})
 try{
   const p=await browser.newPage({viewport:{width,height},serviceWorkers:'block'})
   const errors=[]
   p.setDefaultTimeout(15000)
   p.on('pageerror',e=>{errors.push(e.message);console.error(e.message)})
   await p.route('**/*',route=>{
     const u=new URL(route.request().url())
     const file=path.resolve(dist,u.pathname==='/'?'index.html':'.'+decodeURIComponent(u.pathname))
     if(u.origin!=='http://eqs.local'||!file.startsWith(dist+path.sep))return route.abort()
     return route.fulfill({path:file})
   })
   const rpc=await mount(p,fixture)
   await p.goto('http://eqs.local/')
   await p.locator('.desk').waitFor({timeout:60000})
   return {p,page:p,browser,rpc,errors}
 }catch(e){await browser.close();throw e}
}
module.exports={launch}
