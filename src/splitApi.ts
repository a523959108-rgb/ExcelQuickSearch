import {invoke} from '@tauri-apps/api/core'
import {listen} from '@tauri-apps/api/event'

export type Info={fields:string[], fieldKeys:string[], dates:string[], rows:number, bytes:number, batches:number, blockBytes?:number, message?:string, lateCancel?:boolean}
export type CompactCopy={path:string,info:Info}
export type ImportPreview={
  rows:number, dayCount:number, overlapDays:number, replacedRows:number, shrinkingDays:number,
  undated:number, undatedReplaced:number, stamp:string,
  sheets:{sheet:string,sheetCount:number,headerRow:number,columns:number,rows:number,undated:number,hasDateFields:boolean}[],
  days:{date:string,oldRows:number,newRows:number}[]
}
export type Plan={db:string, fieldKeys:true, selected:string[], customer:string, region:string, regionConfig:string, start:string, end:string, names:string[], output:string, separate?:boolean}
export type Preview={rows:number,files:number,groups:{date:string,region:string,customer:string|null,rows:number}[],
  groupCount:number,largestGroupRows:number,multipartGroups:number,maxDataRows:number,
  conflicts:{source:string,label:string,alias:string}[],stamp:string}
export type SplitResult={files:number,rows:number,manifest:string,output?:string,folderWarning?:string}
export type SplitLookup={fields:string[],rows:string[][],total:number}
export const split=<T,>(op:string,args:object={},taskId?:string)=>invoke<T>('split_op',taskId?{op,args,taskId}:{op,args})
export const splitPick=(kind:'new'|'copy'|'open'|'files'|'migrate'|'json'|'directory'|'lookup')=>invoke<string[]>('split_pick',{kind})
export const cancelSplit=(taskId:string)=>invoke<void>('split_cancel',{taskId})
export const watchSplit=(callback:(text:string)=>void)=>listen<string>('split-progress',event=>callback(event.payload))

// Saving a verified copy never changes the mounted database or the query snapshot.
export async function saveCompactCopy(db:string,onStart:()=>void,taskId?:string):Promise<CompactCopy|undefined> {
  const [path]=await splitPick('copy')
  if(!path)return
  onStart()
  const info=await split<Info>('compact_copy',{db,path},taskId)
  return {path,info}
}

// A file at the chosen path could have changed between verification and opening.
// Keep a restricted selection only when the same field/date choices are available.
export function sameSplitScope(before:Info, after:Info) {
  const same=(a:string[],b:string[])=>a.length===b.length&&a.every((key,i)=>key===b[i])
  return before.rows===after.rows&&before.batches===after.batches&&
    same(before.fieldKeys,after.fieldKeys)&&same(before.fields,after.fields)&&same(before.dates,after.dates)
}
