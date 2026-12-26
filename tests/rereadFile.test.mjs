import {test} from "node:test"
import assert from "node:assert/strict"
import {rereadFile} from "../src/rereadFile.ts"

const target={id:17,file:"销售.csv",splitSource:false}
const library={dbId:"测试库",revision:0}

test("按文件编号重读，同名文件互不影响，操作继承索引库与目录版本",async()=>{
 const calls=[]
 const result=await rereadFile(target,library,async(op,args)=>{calls.push([op,args])},async()=>{
  await Promise.resolve()
  calls.push("更新列表")
 })
 assert.deepEqual(calls,[["retry",{fileId:17,dbId:"测试库",revision:0}],"更新列表"])
 assert.match(result,/已重新读取「销售.csv」/)
})

test("失败后仍刷新旧行状态并报告原始错误",async()=>{
 let refreshes=0
 const send=async()=>{throw "源文件无法读取"}
 await assert.rejects(rereadFile(target,library,send,()=>{refreshes++}),/重读「销售.csv」失败.*源文件无法读取/)
 assert.equal(refreshes,1)
 const failedRefresh=async()=>{throw "目录关闭"}
 await assert.rejects(rereadFile(target,library,send,failedRefresh),/源文件无法读取.*来源状态刷新失败.*目录关闭/)
 await assert.rejects(rereadFile(target,library,async()=>{},failedRefresh),/已重新读取.*来源状态刷新失败/)
})

test("拒绝拆分库或无索引版本的请求，完全不触碰来源",async()=>{
 let calls=0
 const touched=async()=>{calls++}
 await assert.rejects(rereadFile({...target,splitSource:true},library,touched,touched),/拆分库/)
 await assert.rejects(rereadFile(target,{dbId:""},touched,touched),/尚未就绪/)
 await assert.rejects(rereadFile(target,{dbId:"测试库"},touched,touched),/尚未就绪/)
 assert.equal(calls,0)
})
