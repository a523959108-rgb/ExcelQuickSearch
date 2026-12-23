import {useEffect, useState} from 'react'
import {Cpu, DatabaseZap, RefreshCw, Trash2} from 'lucide-react'
import {engine} from './data'

type State = {enabled:boolean; message:string; entries:number; hits:number; writes:number; skipped:number}
type Action = 'status' | 'enable' | 'disable' | 'probe' | 'clear'

export function Acceleration({encrypted}:{encrypted:boolean}){
 const [state,set]=useState<State>()
 const [wait,busy]=useState(false)
 const [error,fail]=useState('')
 useEffect(()=>{
  let active=true
  engine<State>('redis',{action:'status'}).then(value=>{if(active)set(value)})
    .catch(e=>{if(active)fail(String(e))})
  return ()=>{active=false}
 },[encrypted])
 async function act(action:Action){
  busy(true); fail('')
  try{set(await engine<State>('redis',{action}))}
  catch(e){fail(String(e))}
  finally{busy(false)}
 }
 return <div>
  <div className="pref-line"><b>批量比对</b><div>
   <div className="line"><Cpu/><strong>多核 CPU · 可选 WebGPU</strong></div>
   <p>在「左右联查 → 批量比对」切换计算方式。先用同一对表分别测试，按总耗时选择。显卡仅处理临时整数键，结果由 CPU 复核。加密库使用 CPU。</p>
  </div></div>
  <div className="pref-line"><b>字段推荐</b><div>
    <strong>默认 CPU · 可手动试算 Intel NPU</strong>
    <p>在联查选择对应列时，按需获取表头建议。请核对推荐项后手动选择。推荐不会修改工作簿。</p>
  </div></div>
  <div className="pref-line"><b>本机缓存</b><div>
   <div className="line"><DatabaseZap/><strong className="grow">Redis</strong><span className="badge">{encrypted?'加密库禁用':state?.enabled?'本次已开启':'关闭'}</span></div>
   {encrypted?<p>加密资料库仅使用本机 SQLite，无法启用 Redis。</p>:<>
    <p>重复标准查询时复用完整统计和当前页。首屏速查、批量对账和临时解锁数据不进缓存。仅连接已运行的 127.0.0.1:6379，暂不支持密码认证。</p>
    <p>页面经会话密钥加密，最多 16 份，每份不超过 1 MiB，120 秒过期。锁库、切库或重启后关闭。请先确认单位允许使用本机 Redis。</p>
    <div className="line">
     <button className={state?.enabled?'':'primary'} disabled={wait||!state} onClick={()=>act(state?.enabled?'disable':'enable')}>{state?.enabled?'关闭并清理':'本次开启'}</button>
     <button disabled={wait} onClick={()=>act('probe')}>测试连接</button>
     {state?.enabled&&<button disabled={wait} onClick={()=>act('clear')}><Trash2/>清理缓存</button>}
     <button className="icon" disabled={wait} title="刷新缓存状态" aria-label="刷新缓存状态" onClick={()=>act('status')}><RefreshCw className={wait?'spin':''}/></button>
    </div>
    {state?.enabled&&<p>本次命中 {state.hits} 次 · 写入 {state.writes} 次 · 本地登记 {state.entries} 份 · 跳过大页 {state.skipped} 次</p>}
    <p role="status" className={error?'error':state?.enabled?'accent':''}>{error||state?.message}</p>
   </>}
  </div></div>
 </div>
}
