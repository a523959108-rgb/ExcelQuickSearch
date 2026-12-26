import type {Rule} from "./data"

export type Item={key:string;label:string;count:number}
export type Profile={total:number;blank:number;missing:number;matched:number;distinct:number;unique:number|null;duplicates:number|null;capped:boolean;hasMore:boolean;items:Item[]}

// Match the engine's width folding without merging leading zeroes or
// applying compatibility transformations to unrelated symbols.
// Rust str::trim follows Unicode White_Space. JS trim also strips U+FEFF
// but leaves U+0085 intact, which can change a previously selected value.
function trimValue(s:string){
 const space=/\p{White_Space}/u
 let lo=0,hi=s.length
 while(lo<hi&&space.test(s[lo]))lo++
 while(lo<hi&&space.test(s[hi-1]))hi--
 return s.slice(lo,hi)
}
export const valueKey=(value:string)=>Array.from(trimValue(value),ch=>{
 const cp=ch.codePointAt(0)!
 return (cp===0x3000?" ":cp>=0xff01&&cp<=0xff5e?String.fromCharCode(cp-0xfee0):ch).toLowerCase()
}).join("")
export function selectedValues(prev?:Rule){
 const values=new Map<string,string>()
 for(const value of prev?.values??[])values.set(valueKey(value),value)
 return values
}
function preview(s:string){
 let head="",n=0
 for(const ch of s){
  if(n++===32)return head+"…"
  head+=ch
 }
 return head
}
export function pickedRule(group:string,column:string,values:string[],missing:boolean):Rule{
 const labels=values.map(x=>trimValue(x)||"空白")
 if(missing)labels.push("缺列")
 if(labels.length===0)throw new Error("请至少勾选一项")
 const value=labels.slice(0,3).map(preview).join("、")+(labels.length>3?" 等 "+labels.length+" 项":"")
 return {group,column,values,missing,value,exact:true}
}
