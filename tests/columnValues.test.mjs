import {test} from "node:test"
import assert from "node:assert/strict"
import {pickedRule,selectedValues,valueKey} from "../src/columnValues.ts"

test("列值按整格合并全半角和大小写，仍区分前导零、合字和内部空格",()=>{
 assert.equal(valueKey("　ＦｏＯ　ＡＢ/００１－０　 "),"foo ab/001-0")
 assert.notEqual(valueKey("0001"),valueKey("1"))
 assert.notEqual(valueKey("1²"),valueKey("12"))
 assert.notEqual(valueKey("A B"),valueKey("AB"))
 assert.deepEqual([...selectedValues({values:["Ａ1", "a1", " 001235 ", ""]}).keys()],["a1","001235",""])
})
test("列值筛选可区分空白、缺列、文字和不同组，展示摘要不影响准确匹配",()=>{
 assert.throws(()=>pickedRule("g","a",[],false))
 assert.deepEqual(pickedRule("g","分区",[],true),{column:"分区",group:"g",missing:true,value:"缺列",exact:true,values:[]})
 const raw=["北区","南区","","a,b","a|b","空白","=".repeat(8000)]
 const rule=pickedRule("union","分区",raw,true)
 assert.equal(rule.value,"北区、南区、空白 等 8 项")
 assert.deepEqual([...selectedValues(rule).values()],raw)
})
test("列值摘要按 Unicode 字符截取，不能在发送给后端时产生孤立代理项",()=>{
 const prefix="林".repeat(31)+"😀"
 const raw=[prefix+"补充",prefix]
 const rule=pickedRule("union","备注",raw,false)
 assert.equal(rule.value,prefix+"…、"+prefix)
 assert.equal(new TextDecoder().decode(new TextEncoder().encode(rule.value)),rule.value)
 assert.deepEqual(rule.values,raw)
 assert.deepEqual([...selectedValues({values:["\uFEFFA","A","\u0085A"]}).keys()],["\uFEFFa","a"])
})
