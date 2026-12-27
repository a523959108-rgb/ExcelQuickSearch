import {test} from "node:test"
import assert from "node:assert/strict"
import {clearChoice,copyTable,localProjection,project,schema,snapshotColumns,snapshotDelivery,snapshotSources,visible} from "../src/data.ts"

const headers=["合同编号","内部成本","金额"]
const first={id:1,headers,values:["HT-001","80","100"],projection:["合同编号"]}
const second={...first,id:2,values:["HT-002","96","120"]}
const both={ids:[1,2],cells:{}}
const whole={ids:[1],cells:{}}
const order=names=>({[schema(first)]:{order:names}})

test("C01 右键与工具栏按相同的显示顺序复制已收集字段，排除成本和未选列",()=>{
 for(const [row,columns,expected] of [
  [first,{},["合同编号"]],
  [{...first,projection:["合同编号","金额"]},order(["金额","内部成本","合同编号"]),["金额","合同编号"]],
  [{...first,projection:["合同编号","金额"]},order(["金额","内部成本"]),["金额"]],
  [{...first,projection:[]},order(["金额","合同编号"]),["金额","合同编号"]]
 ]){
  const current=visible(row,columns)
  const names=snapshotColumns(row,current)
  assert.deepEqual(names,expected)
  const table=project(localProjection([row],whole,columns))
  assert.deepEqual(table,{headers:names,rows:[names.map(name=>row.values[row.headers.indexOf(name)])]})
  assert.equal(table.rows.flat().includes("80"),false)
 }
})

test("C01 显式框选取代该行默认字段，整表和右键复制仍尊重保存范围",()=>{
 const selected={ids:[1],cells:{1:["金额"]}}
 assert.deepEqual(project(localProjection([first],selected,{})),{headers:["金额"],rows:[["100"]]})
 assert.deepEqual(project(localProjection([first],selected,{},true)),{headers:["合同编号"],rows:[["HT-001"]]})
 assert.deepEqual(snapshotColumns(first,headers),["合同编号"])
})

for(const [kind,label] of [["collection","收集"],["pin","图钉"]]){
 const sources=(shown,choice=both,columns={})=>snapshotSources(kind,label,[second,first],shown,choice,columns)
 test("C02 "+label+"默认下载已选且通过筛选的记录，切换全部已选时保留清单顺序与字段",()=>{
  const [kept,all,current]=sources([first])
  assert.equal(kept.label,label+" · 已选且通过筛选 1 行")
  assert.equal(all.label,label+" · 已选全部 2 行")
  assert.equal(kept.id,all.id+"-visible")
  assert.equal(kept.filteredOut,1)
  assert.equal(all.filteredOut,1)
  assert.deepEqual(project(kept.rows),{headers:["合同编号"],rows:[["HT-001"]]})
  assert.deepEqual(project(all.rows),{headers:["合同编号"],rows:[["HT-002"],["HT-001"]]})
  assert.deepEqual(project(current.rows),project(kept.rows))
  assert.deepEqual(project(sources([first],clearChoice())[0].rows),project(kept.rows))
 })

 test("C02 "+label+"筛掉全部已选时阻止默认下载，不跳转到未选行或其他范围",()=>{
  const [kept,all,current]=sources([second],whole)
  assert.equal(kept.warning.blocked,true)
  assert.equal(kept.filteredOut,1)
  assert.deepEqual(kept.rows,[])
  assert.deepEqual(project(all.rows).rows,[["HT-001"]])
  assert.deepEqual(project(current.rows).rows,[["HT-002"]])
  assert.equal(sources([],clearChoice())[0].warning.blocked,true)
  assert.equal(sources([])[0].warning.blocked,true)
 })

 test("C03 "+label+"唯一交付列被隐藏后所有范围均中止，恢复只补回相关列并保留原有布局",()=>{
  const columns={[schema(first)]:{order:["金额"],width:{金额:230}},other:{order:["编号"]}}
  for(const src of sources([first],both,columns)){
   assert.deepEqual(src.rows,[])
   assert.equal(src.warning.blocked,true)
   assert.match(src.warning.message,/合同编号.*隐藏/)
   const {label:restore,columns:next}=src.warning.restore
   assert.equal(restore,kind==="collection"?"恢复已收集列":"恢复已固定列")
   assert.deepEqual(next[schema(first)],{order:["金额","合同编号"],width:{金额:230}})
   assert.deepEqual(next.other,columns.other)
   assert.deepEqual(project(localProjection([first],whole,next)),{headers:["合同编号"],rows:[["HT-001"]]})
  }
  assert.deepEqual(columns[schema(first)].order,["金额"])
 })
}

test("C02/C03 只检查本次范围的列，已筛除行缺列不影响安全默认，扩大范围须重新检查",()=>{
 const inaccessible={...second,projection:["内部成本"]}
 const [visible,all,current]=snapshotSources("collection","收集",[first,inaccessible],[first],both,order(["合同编号","金额"]))
 assert.equal(visible.warning,undefined)
 assert.deepEqual(project(visible.rows),{headers:["合同编号"],rows:[["HT-001"]]})
 assert.equal(all.warning.blocked,true)
 assert.deepEqual(all.rows,[])
 assert.equal(current.warning,undefined)
})

test("C03 多表头组和同组混选均先逐行检查，不以其他行的列并集掩盖空选区",()=>{
 const different={id:3,headers:["客户","备注"],values:["甲","乙"],projection:["客户"]}
 const amount={...second,projection:["金额"]}
 const rows=[first,amount,different]
 const choice={ids:[1,2,3],cells:{}}
 const columns={...order(["金额"]),[schema(different)]:{order:["备注"]}}
 const scope=snapshotDelivery(rows,choice,columns)
 assert.equal(scope.count,3)
 assert.equal(scope.warning.blocked,true)
 assert.match(scope.warning.message,/2 行没有可交付.*合同编号、客户/)
 assert.deepEqual(scope.rows,[])
 const restored=snapshotDelivery(rows,choice,scope.warning.restore.columns)
 assert.equal(restored.warning,undefined)
 assert.deepEqual(project(restored.rows),{headers:["金额","合同编号","客户"],rows:[["","HT-001",""],["120","",""],["","","甲"]]})
})

test("C03 部分隐藏时仅交付可见字段，真实空值不算无可交付列，缺失字段不可恢复到其他列",()=>{
 const emptyValue={...first,projection:["合同编号","金额"],values:["","80","100"]}
 const safe=snapshotDelivery([emptyValue],whole,order(["合同编号","内部成本"]))
 assert.equal(safe.warning.blocked,false)
 assert.match(safe.warning.message,/金额.*隐藏/)
 assert.deepEqual(project(safe.rows),{headers:["合同编号"],rows:[[""]]})
 const missing=snapshotDelivery([{...first,projection:["原编号"]}],whole,{})
 assert.equal(missing.warning.blocked,true)
 assert.equal(missing.warning.restore,undefined)
 assert.match(missing.warning.message,/缺少.*原编号/)
 assert.deepEqual(missing.rows,[])
})

test("C03 空列或空行在剪贴板接口调用之前被拒绝",async()=>{
 await assert.rejects(copyTable({headers:[],rows:[[],[]]}),/可见字段/)
 await assert.rejects(copyTable({headers:["合同编号"],rows:[]}),/数据行/)
})
