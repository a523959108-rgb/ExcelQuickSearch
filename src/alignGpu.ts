// Only dense integer identifiers cross the Worker boundary. A fresh worker owns
// one device, so that a lost device or a stalled driver cannot block the UI.
export type KeyBatch={sourceKeys:string;targetKeys:string;sourceCount:number;targetCount:number}
export type GpuResult={device?:string;bytes?:number;reason?:string;ranges?:string;ms:number}

export function computeRanges(batch:KeyBatch,signal:AbortSignal):Promise<GpuResult>{
 const begin=performance.now()
 return new Promise(resolve=>{
  let worker:Worker|undefined, timer:number|undefined, settled=false
  function finish(result:Omit<GpuResult,"ms">){
   if(settled)return
   settled=true
   window.clearTimeout(timer)
   signal.removeEventListener("abort",abort)
   worker?.terminate()
   resolve({...result,ms:performance.now()-begin})
  }
  const abort=()=>finish({reason:"比对已停止"})
  if(signal.aborted)return abort()
  if(!("gpu" in navigator))return finish({reason:"此运行环境不支持 WebGPU"})
  if(!batch.sourceCount||!batch.targetCount)return finish({reason:"没有需要显卡匹配的行"})
  try{
   worker=new Worker(new URL("./alignGpu.worker.ts",import.meta.url),{type:"module"})
   worker.onmessage=e=>finish(e.data)
   worker.onmessageerror=()=>finish({reason:"无法读取显卡返回值"})
   worker.onerror=e=>{e.preventDefault();finish({reason:"显卡工作线程无法运行"})}
   timer=window.setTimeout(()=>finish({reason:"显卡请求超时"}),12000)
   signal.addEventListener("abort",abort,{once:true})
   worker.postMessage(batch)
  }catch{finish({reason:"无法启动显卡工作线程"})}
 })
}
