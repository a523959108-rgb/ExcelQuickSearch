import {test} from "node:test"
import assert from "node:assert/strict"
import {clearChoice,localProjection,project} from "../src/data.ts"
import {groupCheck,pruneSnapshotChoice,rowCheck,selectCells,selectionCounts,toggleRows} from "../src/selectionState.ts"

const headers=["合同编号","内部成本","金额"]
const hits=[{id:1,headers,values:["HT-001","80","100"]},{id:2,headers,values:["HT-002","40","50"]}]
const drag=(sel,append=true)=>selectCells(sel,[1,2],["合同编号"],append)
const row=(sel,id)=>rowCheck(id,new Set(sel.ids),sel.cells)
const group=(sel,ids=[1,2])=>groupCheck(ids,new Set(sel.ids),sel.cells)

test("Q01 整行与 Ctrl 追加跨行框选按任一顺序操作均保留整行及空白占位",()=>{
 const whole=toggleRows(clearChoice(),[1],true)
 const merged=drag(whole)
 assert.deepEqual(whole,{ids:[1],cells:{}})
 assert.deepEqual(merged,toggleRows(drag(clearChoice()),[1],true))
 assert.deepEqual(merged,{ids:[1,2],cells:{2:["合同编号"]}})
 assert.deepEqual(selectionCounts(merged),{rows:1,cells:1})
 assert.deepEqual(project(localProjection(hits,merged,{})),{headers,rows:[hits[0].values,["HT-002","",""]]})
 assert.deepEqual(drag(merged),merged)
 assert.deepEqual(drag(whole,false),drag(clearChoice()))
})

test("Q01 多次追加仅合并局部字段并去重，不改变其他整行、原选区或显示顺序",()=>{
 const start={ids:[2,1],cells:{1:["金额"]}}
 const next=selectCells(start,[1,2],["合同编号","金额"],true)
 assert.deepEqual(next,{ids:[2,1],cells:{1:["金额","合同编号"]}})
 assert.deepEqual(start.cells,{1:["金额"]})
 assert.deepEqual(project(localProjection(hits,next,{})),{headers,rows:[["HT-001","","100"],hits[1].values]})
})

test("Q02 选整列显示行与组半选，点击半选框扩展为整行或整组，再次点击清除",()=>{
 const partial=drag(clearChoice())
 assert.deepEqual(selectionCounts(partial),{rows:0,cells:2})
 assert.deepEqual([row(partial,1),row(partial,2),group(partial)],["mixed","mixed","mixed"])
 const one=toggleRows(partial,[1],row(partial,1)!==true)
 assert.deepEqual([row(one,1),row(one,2),group(one)],[true,"mixed","mixed"])
 const all=toggleRows(partial,[1,2],group(partial)!==true)
 assert.deepEqual([row(all,1),row(all,2),group(all)],[true,true,true])
 assert.deepEqual(selectionCounts(all),{rows:2,cells:0})
 assert.deepEqual(project(localProjection(hits,all,{})).rows,hits.map(h=>h.values))
 assert.deepEqual(toggleRows(all,[1,2],group(all)!==true),clearChoice())
})

test("Q02 组状态计入跨页选择，其他组和已筛除的行保持原样",()=>{
 const choice={ids:[2,3,4],cells:{3:["金额"],4:["备注"]}}
 assert.equal(group(choice,[1,2]),"mixed")
 assert.equal(group(choice,[2,3]),"mixed")
 assert.equal(group(choice,[2]),true)
 assert.equal(group(choice,[5,6]),false)
 assert.deepEqual(toggleRows(choice,[2,3],true).cells,{4:["备注"]})
})

test("C04 移除部分或全部快照时同时裁剪行和格，计数清零后不会复活",()=>{
 const selected=drag(clearChoice())
 const remaining=pruneSnapshotChoice(selected,[hits[1]])
 assert.deepEqual(remaining,{ids:[2],cells:{2:["合同编号"]}})
 const empty=pruneSnapshotChoice(remaining,[])
 assert.deepEqual(empty,clearChoice())
 assert.deepEqual(selectionCounts(empty),{rows:0,cells:0})
 assert.deepEqual(pruneSnapshotChoice(empty,hits),clearChoice())
 assert.deepEqual(selectionCounts({ids:[],cells:selected.cells}),{rows:0,cells:0})
})

test("C04 刷新后只保留存在的字段，最后一格失效时取消该行，绝不扩大到整行",()=>{
 const selected={ids:[1,2,3],cells:{1:["合同编号","金额"],2:["金额"],4:["金额"]}}
 const refreshed=[{id:1,headers:["合同编号"]},{id:2,headers:["内部成本"]},{id:3,headers:["合同编号"]}]
 assert.deepEqual(pruneSnapshotChoice(selected,refreshed),{ids:[1,3],cells:{1:["合同编号"]}})
})
