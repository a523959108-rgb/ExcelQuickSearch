export type RereadTarget={id:number;file:string;splitSource:boolean}
type LibraryRef={dbId:string;revision?:number}
type Retry=(op:"retry",args:{fileId:number;dbId:string;revision:number})=>Promise<unknown>

export const rereadHint="只重新读取这份文件，即使大小和修改时间未变。保留表头规则、图钉和收集快照。"

// A failed read also changes the indexed file's status. Refresh both paths so
// cached rows cannot keep their previous "正常" badge after a failed retry.
export async function rereadFile(target:RereadTarget,library:LibraryRef,send:Retry,refresh:()=>void|Promise<void>){
 if(target.splitSource)throw Error("请使用拆分库的刷新快照功能")
 const {dbId,revision}=library
 if(!dbId||revision===undefined)throw Error("来源列表尚未就绪，请稍后重试")
 const success="已重新读取「"+target.file+"」"
 let failure=""
 try{
  await send("retry",{fileId:target.id,dbId,revision})
 }catch(e){
  failure="重读「"+target.file+"」失败，请先核对来源。"+String(e)
 }
 try{
  await refresh()
 }catch(e){
  throw Error((failure||success)+"。来源状态刷新失败，请重新打开来源列表。"+String(e))
 }
 if(failure)throw Error(failure)
 return success
}
