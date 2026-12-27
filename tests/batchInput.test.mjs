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
 assert.deepEqual(parseBatch("001\t002,003",{...options,fill:false,commas:true}).entries,["001"])
 assert.deepEqual(parseBatch("001\t002,003",{...options,fill:false,column:"all",commas:true}).entries,["001","002,003"])
 assert.deepEqual(parseBatch('001,002\t注释\n003\t2',{...options,commas:true}).entries,["001,002","003"])
})
test("B01 查所有相关行与按原序回填双向切换，选列、预览和实际关键词一致",()=>{
 const raw='编号\t公司\r\nHT-001\t甲公司\r\nHT-999\t乙公司'
 for(const fill of [true,false,true]){
  const read=column=>parseBatch(raw,{...options,fill,header:true,column})
  assert.equal(read("").pick,true)
  assert.match(read("").error,/请选择关键词列/)
  assert.deepEqual(read("1").samples,["HT-001","甲公司"])
  assert.deepEqual(read("1").entries,["HT-001","HT-999"])
  assert.deepEqual(read("2").entries,["甲公司","乙公司"])
  assert.deepEqual(read("row").entries,["HT-001\t甲公司","HT-999\t乙公司"])
  assert.deepEqual(read("all").entries,["HT-001","甲公司","HT-999","乙公司"])
  assert.deepEqual(parseBatch('甲\t"一\n二"\n乙\t三',{...options,fill,column:"2"}).entries,["一\n二","三"])
  assert.deepEqual(read("3").entries,[])
 }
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

import {encodeFields,readFields} from "../src/batchInput.ts"
import {reviewTable,reviewRows} from "../src/batchReview.ts"
test("按序回填仅显式跳过首行表头，按 Excel 逻辑位置处理缺列、换行、重复和空行",()=>{
 const raw='\ufeff"客户\r\n序号"\t客户编码\r\n1\t001234\r\n2\t"零,一"\r\n3\r\n4\t\r\n5\t0\r\n6\t001234\r\n'
 const opts={...options,column:"2",commas:true}
 const parsed=parseBatch(raw,{...opts,header:true})
 assert.deepEqual(parsed.entries,["001234","零,一","","","0","001234"])
 assert.deepEqual(parsed.first,["客户\n序号","客户编码"])
 assert.equal(parsed.samples[1],"001234")
 assert.deepEqual(parseBatch(raw,opts).entries,["客户编码",...parsed.entries])
 assert.deepEqual(parseBatch("编号\t名称\n",{...opts,header:true}).entries,[])
 assert.deepEqual(parseBatch("A，B\n合同号，C",{...opts,column:"",fill:false,header:true}).entries,["合同号","C"])
})
test("回填列选单保留含逗号、分号、双引号、空格的列名，仅列出匹配表中可用字段",()=>{
 const fields=["金额，元",'客户"英文"名',"负责人;主","回填 来源","0"]
 assert.deepEqual(readFields(encodeFields(fields)),{fields,error:""})
 assert.match(readFields('客户名,"金额').error,/引号未闭合/)
 const catalog=[{headers:["代码",...fields]},{headers:["编号","不相关列"]},{headers:["代码","金额，元"]}]
 const result=inspectBatchColumns(catalog,[],"代码",true,fields)
 assert.equal(result.tables,2)
 assert.deepEqual(result.options,["代码",...fields])
 assert.equal(result.returnError,"")
 assert.match(inspectBatchColumns(catalog,[],"代码",true,["0","０"]).returnError,/重名/)
})
test("核对异常与重复项独立计数，筛选保留原序号，整列复制保留每个空位",()=>{
 const rows=["many","one","blank","one","none","many","one"].map((status,i)=>({
  raw:["001","002","","003","004","001","002"][i],inputRow:i+1,status,duplicate:i>=5,
  note:i===3?"金额（空值）":"",count:status==="many"?2:status==="one"?1:0,
  output:status==="one"?["0001",i===3?"":"0"]:[],matched:status==="one"?"客户编码":""
 }))
 const groups=reviewRows(rows)
 const ids=k=>groups[k].map(r=>r.inputRow)
 assert.deepEqual(ids("review"),[1,3,4,5,6])
 assert.deepEqual(ids("duplicate"),[6,7])
 assert.deepEqual(ids("many"),[1,6])
 assert.deepEqual(ids("incomplete"),[4])
 assert.deepEqual(ids("ok"),[2,7])
 const labels=["合同号","金额"]
 const table=reviewTable([],groups.review,labels)
 assert.deepEqual(table.rows.map(x=>x[0]),["1","3","4","5","6"])
 assert.deepEqual(table.rows[2],["4","003","唯一命中","1","0001","","否","客户编码","金额（空值）"])
 assert.deepEqual(reviewTable([],groups.all,labels,true),{headers:labels,rows:[["",""],["0001","0"],["",""],["0001",""],["",""],["",""],["0001","0"]]})
})
