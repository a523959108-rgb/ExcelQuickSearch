import {engine,type BlockRef,type KeyMode} from "./data"
import {computeRanges,type GpuResult} from "./alignGpu"
import type {FieldCheck,Verdict} from "./alignmentFields"

export type Mode="plain"|"cpu"|"gpu"
type State="one"|"many"|"none"|"blank"
type Pair={left:string[];right:string[];sourceRow:number;targetRow:number|null;status:State;ordinal:number;count:number;sourceCount:number;key:string;verdict?:Verdict;changed?:number[]}
type Page=Record<State,number>&Partial<Record<Verdict,number>>&{items:Pair[];total:number;details:number;distinct:number;empty:string[];stale:boolean;revision:number}
type Computed=Page&{backend:"cpu"|"gpu";threads:number;reason?:string}
type Acceleration=Omit<GpuResult,"ranges">
type Statistics={backend:Mode;threads:number;reason?:string;elapsed:number;gpu?:Acceleration;reused?:boolean}
export type Report=Page&{stats:Statistics}
type Side=BlockRef & {column:string}
type Args={
 keyMode?:KeyMode
 dbId:string;revision:number;source:Side;target:Side;offset:number;limit:number;status:string;hideEmpty:boolean;uniqueTargets:boolean
 query:string;visibleOnly?:boolean;onlineOnly?:boolean;sourceFilters?:{column:string;values:string[]}[]
 checks?:FieldCheck[]
}
type Plan={
 planId:string;revision:number;sourceCount:number;targetCount:number;threads:number
 sourceKeys?:string;targetKeys?:string;reason?:string
}
type Cached={id:string;reason?:string;gpu?:Acceleration}

function drop(planId:string){
 void engine("align_drop",{planId}).catch(()=>{})
}

// One dialog owns one plan. Keep just its id and timing between requests, never
// retain the base64 keys, GPU buffers, ranges or prior pages on the WebView.
export class AlignmentSession{
 private plan?:Cached
 private flight?:AbortController
 private release(){
  if(this.plan)drop(this.plan.id)
  this.plan=undefined
 }
 reset(){
  this.flight?.abort()
  this.release()
 }
 async read(mode:Mode,args:Args,fresh:boolean,progress:(s:string)=>void):Promise<Report>{
  if(fresh)this.reset()
  const begin=performance.now()
  const abort=new AbortController()
  this.flight=abort
  const live=()=>{if(abort.signal.aborted)throw Error("比对已停止")}
  const plain=async(reason?:string):Promise<Report>=>{
   live()
   const page=await engine<Page>("align",args)
   return {...page,stats:{backend:"plain",threads:1,elapsed:performance.now()-begin,reason}}
  }
  if(mode==="plain")return plain()
  const page=async(plan:Cached,reused:boolean,ranges?:string):Promise<Report>=>{
   live()
   progress(reused?"正在读取已比对的结果…":ranges?"正在核对显卡结果…":"正在按主表顺序对齐…")
   const result=await engine<Computed>("align_page",{...args,planId:plan.id,...(ranges?{ranges}:{})})
   live()
   const reason=plan.reason||result.reason||(mode==="gpu"&&result.backend!=="gpu"?"显卡结果未通过核验":undefined)
   if(reason)plan.reason=reason
   return {...result,stats:{backend:result.backend,threads:result.threads,reason,gpu:plan.gpu,reused,elapsed:performance.now()-begin}}
  }
  try{
   if(this.plan){
    try{return await page(this.plan,true)}
    catch(e){
     live()
     if(!String(e).includes("比对计划已过期"))throw e
     this.release()
    }
   }
   progress("正在准备两列的匹配数据…")
   const prepared=await engine<Plan>("align_prepare",{...args,gpu:mode==="gpu"})
   if(abort.signal.aborted||prepared.revision!==args.revision){
    drop(prepared.planId)
    throw Error("资料库或索引已更新，请刷新后重新选择")
   }
   const plan:Cached={id:prepared.planId,reason:prepared.reason}
   this.plan=plan
   if(mode==="gpu"&&prepared.sourceKeys&&prepared.targetKeys){
    progress("正在用 WebGPU 匹配并读回结果…")
    const {ranges,...info}=await computeRanges({
     sourceKeys:prepared.sourceKeys,targetKeys:prepared.targetKeys,
     sourceCount:prepared.sourceCount,targetCount:prepared.targetCount
    },abort.signal)
    plan.gpu=info
    if(info.reason)plan.reason=info.reason
    return await page(plan,false,ranges)
   }
   if(mode==="gpu"&&!plan.reason)plan.reason="没有可供显卡处理的匹配键"
   return await page(plan,false)
  }catch(e){
   live()
   this.release()
   if(String(e).includes("请刷新后重新选择"))throw e
   progress("加速比对不可用，正在使用普通模式…")
   return plain("加速比对不可用，已转为普通模式")
  }
 }
}
