import {test} from "node:test"
import assert from "node:assert/strict"
import {copyChanges,rankedChanges,returnedToFirst,versionDirectories} from "../src/versionFilters.ts"

test("修改字段按当前类型的全表格数排序，格数相同时按次数和原列顺序排列",()=>{
 const fields=[
  {column:1,changedCells:5,changes:6,net:4,restored:1},
  {column:2,changedCells:2,changes:5,net:1,restored:2},
  {column:3,changedCells:5,changes:8,net:3,restored:2},
 ]
 const order=kind=>rankedChanges(fields,kind).map(f=>f.column)
 assert.deepEqual(order("all"),[3,1,2])
 assert.deepEqual(order("net"),[1,3,2])
 assert.deepEqual(order("restored"),[3,2,1])
 assert.deepEqual(fields.map(f=>f.column),[1,2,3])
})

test("空值可以还原，缺行或缺列会打断还原判断，改回后再次变化保留中间标记",()=>{
 assert.equal(returnedToFirst(["","10","","20"],2),true)
 assert.equal(returnedToFirst(["10","12","10","20"],2),true)
 assert.equal(returnedToFirst(["10","12","10","20"],3),false)
 assert.equal(returnedToFirst(["10",null,"12","10"],3),false)
 assert.equal(returnedToFirst(["10","10","10"],2),false)
})

test("复制仅含命中单元格，保留原始空值并区分缺失",()=>{
 const page={headers:["编号","金额","备注"],rows:[
  {key:"001",cells:[{count:0},{count:1,values:["","10",null]},{count:1,excluded:true,values:["甲","乙","乙"]}]},
  {key:"002",cells:[{count:0},{count:0},{count:0}]},
 ]}
 assert.deepEqual(copyChanges(page),[["001","金额","1","","10","（缺失）"]])
})

test("同名文件显示能区分版本的最短目录，兼容两种路径分隔符",()=>{
 const books=[
  {file:"报价.xlsx",path:"D:\\月报\\周一\\内部\\报价.xlsx"},
  {file:"报价.xlsx",path:"D:/月报/周二/内部/报价.xlsx"},
  {file:"报价.xlsx",path:"D:/月报/外部/报价.xlsx"},
  {file:"说明.xlsx",path:"D:/月报/周一/内部/说明.xlsx"},
 ]
 assert.deepEqual(versionDirectories(books),["周一/内部","周二/内部","外部",""])
})
