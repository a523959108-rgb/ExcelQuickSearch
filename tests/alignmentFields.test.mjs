import assert from "node:assert/strict"
import {test} from "node:test"
import {changeSource,checkedNames,checkProblem,describeCheck} from "../src/alignmentFields.ts"

test("核对字段只自动对应同名列，保留手选的异名列",()=>{
 const headers=["金额","负责人","跟进人"]
 const first=changeSource({source:"",target:""},"金额",headers)
 assert.deepEqual(first,{source:"金额",target:"金额"})
 assert.equal(changeSource(first,"负责人",headers).target,"负责人")
 assert.equal(changeSource(first,"不存在",headers).target,"")
 const custom={source:"负责人",target:"跟进人"}
 assert.equal(changeSource(custom,"姓名",headers).target,"跟进人")
})
test("核对字段完整且组合不重复，复制时按用户顺序标明变化",()=>{
 const pairs=[{source:"金额",target:"合同金额"},{source:"负责人",target:"负责人"}]
 assert.equal(checkProblem(pairs),"")
 assert.match(checkProblem([...pairs,pairs[0]]),/重复/)
 assert.match(checkProblem([{source:"金额",target:""}]),/两个字段/)
 assert.equal(describeCheck(pairs[1]),"负责人")
 assert.equal(checkedNames(pairs,[0,1]),"金额 → 合同金额、负责人")
 assert.equal(checkedNames(pairs), "")
})
