import test from "node:test"
import assert from "node:assert/strict"
import {bindFields,linkedRules,matchedNames,optionsFor,relocateFields,inScope} from "../src/linkedFields.ts"
import {id,refs,transferPlan,canCompare} from "../src/versionPlan.ts"

const source=(fileId,headers,sheet="甲区",block="A1")=>({fileId,headers,sheet,block})
const left=source(1,["合同ID","合同ＩＤ"]),right=source(2,["合同ID"])
const targets=[left,right], choices=optionsFor(targets)
const lookup={mappings:{},blocks:targets}
const col="合同编号"
test("L01 manual targets survive preset save and do not expand to equivalent names in other blocks",()=>{
 assert.equal(new Set(choices.map(c=>c.id)).size,3)
 for(const indices of [[0],[1],[0,1],[0,2]]){
  const selected=indices.map(i=>choices[i].field)
  const stored=JSON.parse(JSON.stringify(bindFields(lookup,col,selected,"whole")))
  assert.deepEqual(linkedRules(stored,col).targetRefs,selected)
  for(const t of targets){
   const fields=selected.filter(f=>f.fileId===t.fileId)
   assert.deepEqual(matchedNames(stored,col,t,t.headers),fields.map(f=>f.name))
   assert.equal(!!inScope(stored,[t]),fields.length>0)
  }
  assert.deepEqual(matchedNames(stored,col,{...left,block:"B5"},left.headers),[])
  assert.deepEqual(matchedNames(stored,col,{...left,sheet:"乙区"},left.headers),[])
  assert.deepEqual(linkedRules(bindFields(stored,col,[],"auto"),col),{keyMode:"auto",targets:undefined,targetRefs:undefined})
 }
})
test("L01 preset restoration rejects moved or missing columns, rebinds only confirmed sources",()=>{
 const saved=bindFields(lookup,col,[choices[1].field],"auto")
 const parts=targets.map(ref=>({ref}))
 assert.equal(relocateFields(saved,parts,[undefined,right]),undefined)
 assert.equal(relocateFields(saved,parts,[source(3,["合同ＩＤ","合同ID"]),right]),undefined)
 assert.deepEqual(relocateFields(saved,parts,[{...left,fileId:7},right]),{[col]:[{...choices[1].field,fileId:7}]})
 assert.deepEqual(matchedNames({...lookup,mappings:{[col]:["合同ID"]}},col,left,left.headers),["合同ID"])
})
test("L02 extraction is stored per field and persists when target scope narrows",()=>{
 let cfg=bindFields(lookup,"客户",[choices[0].field,choices[2].field],"name")
 cfg=bindFields(cfg,"编码",[],"code")
 const subset=inScope(JSON.parse(JSON.stringify(cfg)),[right])
 assert.equal(linkedRules(subset,"客户").keyMode,"name")
 assert.equal(linkedRules(subset,"编码").keyMode,"code")
 assert.equal(linkedRules(subset,"其他").keyMode,"auto")
 assert.deepEqual(linkedRules(subset,"客户").targetRefs,[choices[2].field])
})
const before=[source(11,["CRM 机会点编码","项目","金额"]),source(22,["机会点编码","项目","金额"])]
const after=before.map(s=>({...s,sheet:"乙区"}))
const key="CRM 机会点编码"
const plan={sources:before,keys:[key],order:"manual",mapping:{[id(before[1])]:{[key]:"机会点编码"}}}
test("V01 same-name sheet navigation and overview reuse the business key per workbook",()=>{
 for(const order of [after,[...after].reverse()]){
  const next=transferPlan(plan,order)
  assert.equal(canCompare(next),true)
  assert.deepEqual(next.keys,[key])
  assert.deepEqual(refs(next).map(s=>s.mappedKeys),order.map(s=>[s.headers[0]]))
 }
 const custom=[before[0],source(22,["内部ID"])]
 const prior={...plan,sources:custom,mapping:{[id(custom[1])]:{[key]:"内部ID"}}}
 assert.deepEqual(refs(transferPlan(prior,custom.map(s=>({...s,sheet:"丙区"}))))[1].mappedKeys,["内部ID"])
})
test("V01 ambiguous, missing and conflicting keys cannot silently produce row-based changes",()=>{
 for(const b of [source(22,["金额"]),source(22,["机会点编码","机会点编码"]),source(33,["机会点编码"]),source(22,["机会点编码",key]),after[0]]){
  const pending=transferPlan(plan,[after[0],b])
  assert.equal(canCompare(pending),false)
  assert.equal(pending.rowConfirmed,false)
 }
 const rows={...plan,keys:[],rowConfirmed:true}
 assert.equal(canCompare(transferPlan(rows,before)),true)
 assert.equal(canCompare(transferPlan(rows,after)),false)
 assert.equal(canCompare({...transferPlan(rows,after),rowConfirmed:true}),true)
})
