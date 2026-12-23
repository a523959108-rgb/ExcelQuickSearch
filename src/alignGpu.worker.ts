import type {KeyBatch,GpuResult} from "./alignGpu"

// WebGPU is optional in WebView2. Keep browser-specific types local to this worker.
type BufferHandle={
 destroy():void;mapAsync(mode:number):Promise<void>;getMappedRange():ArrayBuffer;unmap():void
}
type ComputePass={
 setPipeline(pipeline:unknown):void;setBindGroup(index:number,group:unknown):void
 dispatchWorkgroups(x:number):void;end():void
}
type Device={
 lost:Promise<unknown>;onuncapturederror:((e:Event)=>void)|null;destroy():void
 pushErrorScope(kind:string):void;popErrorScope():Promise<unknown>
 createShaderModule(options:{code:string}):unknown
 createComputePipelineAsync(options:object):Promise<{getBindGroupLayout(index:number):unknown}>
 createBuffer(options:{size:number;usage:number}):BufferHandle
 createBindGroup(options:object):unknown
 createCommandEncoder():{
  beginComputePass():ComputePass
  copyBufferToBuffer(from:BufferHandle,offset:number,to:BufferHandle,targetOffset:number,length:number):void
  finish():unknown
 }
 queue:{writeBuffer(buffer:BufferHandle,offset:number,data:Uint8Array):void;submit(commands:unknown[]):void}
}
type Adapter={
 info?:{vendor?:string;architecture?:string;device?:string;description?:string;isFallbackAdapter?:boolean}
 isFallbackAdapter?:boolean;requestDevice():Promise<Device>
}
type Runtime={
 navigator:{gpu?:{requestAdapter(o:{powerPreference:string}):Promise<Adapter|null>}}
 GPUBufferUsage:Record<"STORAGE"|"COPY_DST"|"COPY_SRC"|"MAP_READ",number>
 GPUMapMode:{READ:number}
 onmessage:(e:MessageEvent<KeyBatch>)=>void;postMessage(data:Omit<GpuResult,"ms">):void
}
const scope=globalThis as unknown as Runtime

// Keys 0 and 1 mean blank and known absent. The two binary searches avoid
// linear scans of large duplicate runs. Return target indexes, never Excel rows.
const shader=`
@group(0) @binding(0) var<storage,read> probes : array<u32>;
@group(0) @binding(1) var<storage,read> sortedKeys : array<u32>;
@group(0) @binding(2) var<storage,read_write> matches : array<vec2u>;

@compute @workgroup_size(128)
fn main(@builtin(global_invocation_id) gid: vec3u) {
 let i = gid.x;
 if (i >= arrayLength(&probes)) { return; }
 let key = probes[i];
 matches[i] = vec2u(0u, 0u);
 if (key < 2u) { return; }
 let n = arrayLength(&sortedKeys);
 var lo = 0u;
 var hi = n;
 while (lo < hi) {
   let mid = (lo + hi) >> 1u;
   if (sortedKeys[mid] < key) { lo = mid + 1u; } else { hi = mid; }
 }
 if (lo == n || sortedKeys[lo] != key) { return; }
 let first = lo;
 lo += 1u;
 hi = n;
 while (lo < hi) {
   let mid = (lo + hi) >> 1u;
   if (sortedKeys[mid] <= key) { lo = mid + 1u; } else { hi = mid; }
 }
 matches[i] = vec2u(first, lo - first);
}`

function decode(encoded:string,count:number){
 const size=count*4
 if(!Number.isInteger(count)||count<1||count>1048576||encoded.length!==Math.ceil(size/3)*4)throw Error()
 const native=Uint8Array as typeof Uint8Array & {fromBase64?:(s:string)=>Uint8Array}
 if(native.fromBase64){
  const data=native.fromBase64(encoded)
  if(data.length!==size)throw Error()
  return data
 }
 const data=new Uint8Array(size),raw=atob(encoded)
 if(raw.length!==size)throw Error()
 for(let i=0;i<size;i++)data[i]=raw.charCodeAt(i)
 return data
}
function encode(bytes:Uint8Array){
 const native=bytes as Uint8Array & {toBase64?:()=>string}
 if(native.toBase64)return native.toBase64()
 // Multiples of three avoid padding between chunks on older WebView builds.
 const chunks:string[]=[]
 for(let i=0;i<bytes.length;i+=24576)chunks.push(btoa(String.fromCharCode(...bytes.subarray(i,i+24576))))
 return chunks.join("")
}

async function compute(batch:KeyBatch):Promise<Omit<GpuResult,"ms">>{
 const gpu=scope.navigator.gpu
 if(!gpu)return {reason:"工作线程不支持 WebGPU"}
 const adapter=await gpu.requestAdapter({powerPreference:"high-performance"})
 if(!adapter)return {reason:"未找到可用的显卡"}
 const info=adapter.info
 const device=[info?.vendor,info?.architecture,info?.device,info?.description].filter(Boolean).join(" / ")||"未公开型号"
 if(info?.isFallbackAdapter||adapter.isFallbackAdapter||/swiftshader|software|llvmpipe|\bwarp\b|basic render/i.test(device)){
  return {device,reason:"只检测到软件适配器"}
 }
 const source=decode(batch.sourceKeys,batch.sourceCount)
 const target=decode(batch.targetKeys,batch.targetCount)
 const length=source.byteLength*2
 const bytes=source.byteLength+target.byteLength+2*length
 const d=await adapter.requestDevice()
 const buffers:BufferHandle[]=[]
 const create=(size:number,usage:number)=>{
  const buffer=d.createBuffer({size,usage})
  buffers.push(buffer)
  return buffer
 }
 async function dispatch(){
  const U=scope.GPUBufferUsage
  d.pushErrorScope("validation")
  const pipeline=await d.createComputePipelineAsync({layout:"auto",compute:{module:d.createShaderModule({code:shader}),entryPoint:"main"}})
  const probes=create(source.byteLength,U.STORAGE|U.COPY_DST)
  const keys=create(target.byteLength,U.STORAGE|U.COPY_DST)
  const ranges=create(length,U.STORAGE|U.COPY_SRC)
  const read=create(length,U.COPY_DST|U.MAP_READ)
  const group=d.createBindGroup({layout:pipeline.getBindGroupLayout(0),
   entries:[probes,keys,ranges].map((buffer,binding)=>({binding,resource:{buffer}}))})
  d.queue.writeBuffer(probes,0,source)
  d.queue.writeBuffer(keys,0,target)
  const encoder=d.createCommandEncoder(), pass=encoder.beginComputePass()
  pass.setPipeline(pipeline)
  pass.setBindGroup(0,group)
  pass.dispatchWorkgroups(Math.ceil(batch.sourceCount/128))
  pass.end()
  encoder.copyBufferToBuffer(ranges,0,read,0,length)
  d.queue.submit([encoder.finish()])
  if(await d.popErrorScope())throw Error()
  await read.mapAsync(scope.GPUMapMode.READ)
  try{return {device,bytes,ranges:encode(new Uint8Array(read.getMappedRange()))}}
  finally{read.unmap()}
 }
 try{
  const lost=d.lost.then(()=>({device,reason:"显卡设备断开"}))
  const failed=new Promise<{device:string;reason:string}>(resolve=>{
   d.onuncapturederror=e=>{e.preventDefault();resolve({device,reason:"显卡执行失败"})}
  })
  return await Promise.race([dispatch(),lost,failed])
 }catch{return {device,reason:"显卡计算或结果读回失败"}}
 finally{
  for(const buffer of buffers)buffer.destroy()
  d.destroy()
 }
}
scope.onmessage=async e=>{
 try{scope.postMessage(await compute(e.data))}
 catch{scope.postMessage({reason:"无法初始化 WebGPU"})}
}
