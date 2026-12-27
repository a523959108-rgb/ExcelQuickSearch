import {test} from "node:test"
import assert from "node:assert/strict"
import {findPinnedSnapshot,loadSnapshotCandidates,localProjection,project} from "../src/data.ts"
import {hasMissingSnapshotFields,snapshotFields,remapSnapshotChoice,snapshotReview} from "../src/snapshotFields.ts"

const before={id:1,headers:["编号","客户","金额","内部"],projection:["客户","金额"]}
const next={id:1,headers:["编号","客户","金额（元）","内部","新增"],values:["A001","甲公司","999","备注甲","额外"],projection:["客户","金额（元）"]}
const mappings=[{from:"金额",to:"金额（元）"}]

test("P01 候选查询与翻页只提交原快照、资料库修订和查询条件",async t=>{
 const prior=globalThis.window
 t.after(()=>{if(prior===undefined)delete globalThis.window;else globalThis.window=prior})
 const calls=[]
 globalThis.window={__TAURI_INTERNALS__:{invoke(cmd,payload){
  calls.push([cmd,payload])
  return {items:[],total:0,hasMore:false}
 }}}
 for(const [query,offset] of [["",0],["HT-",0],["HT-",10]]){
  const args={id:34,dbId:"原库",revision:27,query,limit:10,offset}
  await loadSnapshotCandidates({...args,visibleOnly:false,fileId:0,sheet:"旁表"})
  assert.deepEqual(calls.shift(),["engine_cmd",{op:"snapshot_candidates",args}])
 }
})

test("P02 单纯列调序可确认，真实值变化、无法核对和旧字段修复各自显示对应操作",()=>{
 const review=(status,moved=false)=>snapshotReview(before,{status,moved})
 assert.equal(review("unchanged").action,undefined)
 assert.equal(review("unverified").action,undefined)
 assert.equal(review("ambiguous").manual,true)
 assert.equal(review("reordered").manual,false)
 assert.match(review("reordered").label,/结构变化/)
 assert.equal(review("reordered").action,"确认新列顺序")
 assert.match(review("modified",true).label,/内容有变化.*位置变化/)
 assert.equal(snapshotReview({...before,projection:["旧金额"]},{status:"unchanged",moved:false}).action,"修正交付字段")
})

test("P03 图钉只接受后端确认的同一拆分库别名，不以同名文件替代",()=>{
 const old={id:8,path:"X:/旧入口/客户.duckdb",fileId:12,sheet:"拆分明细",block:"main",row:2,firstCol:1,schema:"A"}
 const result={...old,pinId:8,id:67,path:"X:/正式库/客户.duckdb"}
 assert.equal(findPinnedSnapshot([old],result),old)
 for(const override of [{fileId:3},{pinId:null},{row:1},{schema:"B"},{firstCol:2}]){
  assert.equal(findPinnedSnapshot([old],{...result,...override}),undefined)
 }
 assert.equal(findPinnedSnapshot([{...old,fileId:0}],{...result,fileId:0}),undefined)
 assert.equal(findPinnedSnapshot([{...old,path:"X:/客户.xlsx"}],{...result,path:"Y:/客户.xlsx"}),undefined)
})

test("缺失字段只允许显式对应一次，保留仍存在的原字段",()=>{
 const plan=choices=>snapshotFields(before,next.headers,new Map(choices))
 assert.deepEqual(plan().missing,["金额"])
 assert.equal(plan().ready,false)
 assert.equal(plan([["金额","客户"]]).ready,false)
 assert.equal(plan([["金额","不存在"]]).ready,false)
 assert.equal(plan([["金额","金额（元）"]]).ready,true)
 assert.deepEqual(plan([["金额","金额（元）"]]).mappings,mappings)
 assert.equal(plan([["金额",null]]).count,1)
 assert.equal(snapshotFields({...before,projection:["金额"]},next.headers,new Map([["金额",null]])).ready,false)
 const two=snapshotFields({...before,projection:["金额","原价"]},next.headers,new Map([["金额","金额（元）"],["原价","金额（元）"]]))
 assert.equal(two.ready,false)
})

test("框选改名列后实际复制新值，整行交付不带内部列或新列",()=>{
 const choice={ids:[1,2],cells:{1:["金额"],2:["编号"]}}
 const remapped=remapSnapshotChoice(choice,1,next.headers,mappings)
 assert.deepEqual(remapped,{ids:[1,2],cells:{1:["金额（元）"],2:["编号"]}})
 assert.deepEqual(choice.cells[1],["金额"])
 assert.deepEqual(project(localProjection([next],remapped,{})),{headers:["金额（元）"],rows:[["999"]]})
 assert.deepEqual(project(localProjection([next],remapped,{},true)),{headers:["客户","金额（元）"],rows:[["甲公司","999"]]})
})

test("移除全部框选字段仅取消该行，部分移除保留剩余选区",()=>{
 const dropped=[{from:"金额",to:null}]
 const row={ids:[1,2],cells:{1:["金额"],2:["客户"]}}
 const remapped=remapSnapshotChoice(row,1,next.headers,dropped)
 assert.deepEqual(remapped,{ids:[2],cells:{2:["客户"]}})
 assert.deepEqual(localProjection([next],remapped,{}),[])
 const multiple={ids:[1],cells:{1:["客户","金额"]}}
 assert.deepEqual(remapSnapshotChoice(multiple,1,next.headers,dropped),{ids:[1],cells:{1:["客户"]}})
 const whole={ids:[1,2],cells:{2:["金额"]}}
 assert.equal(remapSnapshotChoice(whole,1,next.headers,mappings),whole)
})

test("旧版快照与特殊字段名称都按原范围对应",()=>{
 const old={headers:["__proto__","原金额"],projection:[]}
 const plan=snapshotFields(old,["__proto__","drop","内部"],new Map([["原金额","drop"]]))
 assert.equal(plan.ready,true)
 assert.equal(plan.count,2)
 assert.deepEqual(plan.mappings,[{from:"原金额",to:"drop"}])
 const broken={headers:["新字段"],projection:["原字段"]}
 assert.equal(hasMissingSnapshotFields(old),false)
 assert.equal(hasMissingSnapshotFields(next),false)
 assert.equal(hasMissingSnapshotFields(broken),true)
 assert.deepEqual(snapshotFields(broken,broken.headers,new Map()).missing,["原字段"])
})
