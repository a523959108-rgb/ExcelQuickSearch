import {test} from "node:test"
import assert from "node:assert/strict"
import {encodeBatch,inspectBatchColumns,parseBatch} from "../src/batchInput.ts"
const options={fill:true,column:"1",tabs:false,commas:false,semi:false}
test("Excel 从逻辑行取关键词，保留空行、重复、引号、单元格内换行和 Tab",()=>{
 const raw='001\t"上行\r\n下行"\r\n002\t"含\tTab"\r\n003\t"含""引号"""\r\n'
 assert.deepEqual(parseBatch(raw,options).entries,["001","002","003"])
 assert.deepEqual(parseBatch(raw,{...options,column:"2"}).entries,["上行\n下行","含\tTab",'含"引号"'])
 const saved=["001","001","","010","001234567890123456","项目，甲","跨\n行","制\t表",'双"引号',""]
 assert.deepEqual(parseBatch(encodeBatch(saved),{...options,commas:true}).entries,saved)
 assert.deepEqual(parseBatch("001\n\n001\n",options).entries,["001","","001"])
 assert.deepEqual(parseBatch('001,002;"003,004"',{...options,commas:true,semi:true}).entries,["001","002","003,004"])
 assert.deepEqual(parseBatch("001\t002,003",{...options,fill:false,commas:true}).entries,["001\t002","003"])
 assert.deepEqual(parseBatch("001\t002,003",{...options,fill:false,tabs:true,commas:true}).entries,["001","002","003"])
 assert.deepEqual(parseBatch('001,002\t注释\n003\t2',{...options,commas:true}).entries,["001,002","003"])
})
test("坏引号中止且指出行列，修正尾号保留关键词列，删列提示重选",()=>{
 for(const raw of ['001\tA\n002\t"B','001\tA\n002\t"B"意外']){
  const parsed=parseBatch(raw,options)
  assert.match(parsed.error,/第 2 行第 2 列/)
  assert.deepEqual(parsed.entries,[])
 }
 const next={...options,column:"2"}
 assert.deepEqual(parseBatch("甲\t001\n乙\t002\n丙\t003",next).entries,["001","002","003"])
 assert.match(parseBatch("甲\n乙\n丙",next).error,/原第 2 列不存在/)
})
test("按序回填检查匹配列和回填列，列名模糊独立支持别名",()=>{
 const catalog=[{headers:["客户编码","原客户编码","负责人"]},{headers:["名称","金额"]}]
 const match=(strict,labels)=>inspectBatchColumns(catalog,[],"客户编码",strict,labels)
 assert.deepEqual(match(true,["负责人"]).matched,["客户编码"])
 assert.deepEqual(match(false,[]).matched,["客户编码","原客户编码"])
 assert.match(match(true,["负责任"]).returnError,/负责任/)
 assert.match(match(true,["金额"]).returnError,/金额/)
 assert.match(match(true,["负责人","负责人"]).returnError,/重名/)
 assert.deepEqual(inspectBatchColumns(catalog,[{name:"客户",columns:["客户编码"]}],"客户",false,[]).matched,["客户编码"])
})
