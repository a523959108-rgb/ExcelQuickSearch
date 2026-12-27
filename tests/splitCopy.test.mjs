import {test} from "node:test"
import assert from "node:assert/strict"
import {saveCompactCopy,sameSplitScope} from "../src/splitApi.ts"

const source="D:\\客户拆分\\原批次.duckdb"
const target="E:\\业务副本\\本月 交付.duckdb"
const info={rows:2,batches:1,fields:["客户","金额"],fieldKeys:["客户","金额"],dates:["2026-06-05"],bytes:400000,blockBytes:32768}

function bridge(t, picker, response) {
  const events=[]
  const previous=globalThis.window
  t.after(()=>{if(previous===undefined)delete globalThis.window;else globalThis.window=previous})
  globalThis.window={__TAURI_INTERNALS__:{invoke(cmd,args){
    events.push([cmd,args])
    if(cmd==="split_pick")return picker
    if(response instanceof Error)throw response
    return response
  }}}
  return events
}
const pick=["split_pick",{kind:"copy"}]
const copy=["split_op",{op:"compact_copy",args:{db:source,path:target}}]

test("另存只调用一次只读复制，完成时不切库、不重做导入或刷新查询",async t=>{
  const events=bridge(t,[target],info)
  const saved=await saveCompactCopy(source,()=>events.push("start"))
  assert.deepEqual(saved,{path:target,info})
  assert.deepEqual(events,[pick,"start",copy])
})

test("取消选择副本位置时不开始任务",async t=>{
  const events=bridge(t,[],info)
  assert.equal(await saveCompactCopy(source,()=>events.push("start")),undefined)
  assert.deepEqual(events,[pick])
})

test("校验失败不交付副本路径，也不切库",async t=>{
  const events=bridge(t,[target],new Error("校验失败"))
  await assert.rejects(saveCompactCopy(source,()=>events.push("start")),/校验失败/)
  assert.deepEqual(events,[pick,"start",copy])
})

test("副本只改变块大小和文件体积时保留拆分范围，字段、日期或批次改变时要求重新选择",()=>{
  assert.equal(sameSplitScope({...info,blockBytes:262144,bytes:950000},info),true)
  for (const changed of [{fields:["金额","客户"]},{fields:["客户"]},{fields:["客户","金额","新增"]},
    {fieldKeys:["客户","@2:金额"]},{dates:["2026-06-06"]},{dates:[]},{rows:3},{batches:2}])
    assert.equal(sameSplitScope(info,{...info,...changed}),false)
})
