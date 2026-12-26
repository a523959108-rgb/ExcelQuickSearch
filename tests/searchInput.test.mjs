import assert from "node:assert/strict"
import {test} from "node:test"
import {single,withPendingInput} from "../src/searchInput.ts"

const previous={query:"",groupBy:"schema"}
const draft="file:签约|file:收款"

test("立即切换展示方式或来源，不会把尚未触发查询的关键词清空",()=>{
 const next={...previous,groupBy:"union",filters:[]}
 assert.deepEqual(withPendingInput(previous,next,draft),{query:draft,groupBy:"union"})
 const scoped={...previous,fileId:2}
 assert.deepEqual(withPendingInput(previous,scoped,draft),{...scoped,query:draft})
 assert.equal(withPendingInput(previous,scoped,""),scoped)
})
test("更换关键词时解除旧排序和未锁定筛选，但保留同一次操作指定的条件",()=>{
 const filters=[{column:"分区",value:"北区"}],sort={column:"金额"}
 const q={...previous,filters,sort}
 assert.deepEqual(withPendingInput(q,q,draft),single(q,draft))
 assert.deepEqual(withPendingInput(previous,q,draft),{...q,query:draft})
 const locked={...q,filtersLocked:true}
 assert.deepEqual(withPendingInput(locked,locked,draft),{...previous,query:draft,filters,filtersLocked:true})
 assert.deepEqual(withPendingInput({...previous,query:draft},{...previous,query:draft},""),previous)
})
test("主动换词、批量和联查不继承输入框中的暂存文字",()=>{
 for(const q of [{...previous,query:"上海"},{...previous,entries:["HT-001"]},{...previous,linkedCell:{value:"HT-002"}}]){
  assert.equal(withPendingInput(previous,q,draft),q)
  assert.equal(withPendingInput(q,previous,draft),previous)
 }
})
