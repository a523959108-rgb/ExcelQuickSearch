import {test} from "node:test"
import assert from "node:assert/strict"
import {localProjection,project} from "../src/data.ts"
import {hasMissingSnapshotFields,snapshotFields,remapSnapshotChoice} from "../src/snapshotFields.ts"

const before={id:1,headers:["编号","客户","金额","内部"],projection:["客户","金额"]}
const next={id:1,headers:["编号","客户","金额（元）","内部","新增"],values:["A001","甲公司","999","备注甲","额外"],projection:["客户","金额（元）"]}
const mappings=[{from:"金额",to:"金额（元）"}]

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
