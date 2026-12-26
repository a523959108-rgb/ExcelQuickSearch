export type FieldCheck={source:string;target:string}
export const outcome={different:"有差异",same:"一致",bothBlank:"双方全空"}
export type Verdict=keyof typeof outcome
export const describeCheck=({source,target}:FieldCheck)=>source===target?source:source+" → "+target
export const checkedNames=(checks:FieldCheck[],changed:number[]=[])=>changed.map(i=>describeCheck(checks[i])).join("、")
export function checkProblem(pairs:FieldCheck[]){
 const seen=new Set<string>()
 for(const {source,target} of pairs){
  if(!source||!target)return "请选好每组的两个字段"
  const key=JSON.stringify([source,target])
  if(seen.has(key))return "核对字段组合重复，请删除重复项"
  seen.add(key)
 }
 return ""
}
export function changeSource(pair:FieldCheck,source:string,targets:string[]){
 const auto=!pair.target||pair.source===pair.target
 return {source,target:auto?(targets.includes(source)?source:""):pair.target}
}
