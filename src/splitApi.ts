import {invoke} from '@tauri-apps/api/core'
import {listen} from '@tauri-apps/api/event'

export type Info={fields:string[], dates:string[], rows:number, bytes:number, batches:number, message?:string}
export type ImportPreview={
  rows:number, dayCount:number, overlapDays:number, replacedRows:number, shrinkingDays:number,
  undated:number, undatedReplaced:number, stamp:string,
  sheets:{sheet:string,sheetCount:number,headerRow:number,columns:number,rows:number,undated:number,hasDateFields:boolean}[],
  days:{date:string,oldRows:number,newRows:number}[]
}
export type Plan={db:string, selected:string[], customer:string, region:string, regionConfig:string, start:string, end:string, names:string[], output:string, separate?:boolean}
export type Preview={rows:number,files:number,groups:{date:string,region:string,customer:string,rows:number}[],stamp:string}
export type SplitResult={files:number,rows:number,manifest:string,output?:string,folderWarning?:string}
export type SplitLookup={fields:string[],rows:string[][],total:number}
export const split=<T,>(op:string,args:object={})=>invoke<T>('split_op',{op,args})
export const splitPick=(kind:'new'|'open'|'files'|'migrate'|'json'|'directory'|'lookup')=>invoke<string[]>('split_pick',{kind})
export const cancelSplit=()=>invoke<void>('split_cancel')
export const watchSplit=(callback:(text:string)=>void)=>listen<string>('split-progress',event=>callback(event.payload))
