import { useEffect, useRef, type ReactNode } from "react"
import { Search, LockOpen, Database, DatabaseZap, X } from "lucide-react"

export function Brand() {
  return <div className="brand">
    <svg viewBox="0 0 34 34" width="32" height="32" aria-hidden>
      <rect x="1" y="1" width="32" height="32" rx="8" fill="var(--green)"/>
      <g fill="none" stroke="white" strokeWidth="2" strokeLinecap="round">
        <path d="M8 10h13M8 16h5M8 22h4"/>
        <circle cx="21" cy="20" r="5"/><path d="m25 24 3 3"/>
      </g>
    </svg>
    <strong>Excel<span>QuickSearch</span></strong>
  </div>
}

export function Welcome({busy,error,choose}:{
  busy: string; error: string; choose: (existing: boolean) => void
}) {
  return <main className="welcome">
    <div className="intro">
      <div className="illustration" aria-hidden>
        <svg viewBox="0 0 284 284" width="100%">
          <rect fill="#91cbb5" x="54" y="40" width="166" height="194" rx="11" transform="rotate(-11 137 132)"/>
          <rect fill="#fff" x="62" y="43" width="165" height="200" rx="10" stroke="#b6d8cc" strokeWidth="1.5"/>
          <rect fill="#0e7963" x="78" y="63" width="71" height="8" rx="4"/>
          <rect fill="#e2f1eb" x="78" y="88" width="132" height="20" rx="2"/>
          <rect fill="#caf2d8" x="78" y="132" width="132" height="22" rx="2"/>
          <g stroke="#c4d9d1" strokeWidth="1">
            <path d="M78 110h132M78 132h132M78 154h132M78 176h132M78 198h132M78 220h132M117 88v132M175 88v132" />
          </g>
          <circle fill="#fff" cx="174" cy="151" r="44"/>
          <rect fill="#91e1b4" x="133" y="137" width="82" height="28" rx="5"/>
          <path d="M147 151h16m8 0h25" stroke="#106a55" strokeWidth="5" strokeLinecap="round"/>
          <circle fill="none" cx="174" cy="151" r="44" stroke="#104d44" strokeWidth="9"/>
          <path d="m206 183 37 37" stroke="#104d44" strokeWidth="14" strokeLinecap="round"/>
        </svg>
      </div>
      <div className="setup">
        <div className="line"><Brand/><span className="badge">Windows x64</span></div>
        <h1>打开本机资料库</h1>
        <p>选择索引库的保存位置，再添加表格文件夹或只读拆分库。<br/>下次启动即可继续检索，源表保持只读。</p>
        {error && <p className="error" role="alert">{error}</p>}
        <button className="primary" onClick={()=>choose(false)} disabled={!!busy}><DatabaseZap/>新建索引库</button>
        <button onClick={()=>choose(true)} disabled={!!busy}><Database/>打开已有库</button>
        <small className="line"><LockOpen/>可选加密保存 · 全程本机检索</small>
      </div>
    </div>
  </main>
}

export function Modal({title,children,close,drawer=false,wide=false,busy=false}:{
  title:string;children:ReactNode;close:()=>void;drawer?:boolean;wide?:boolean;busy?:boolean
}) {
  const ref=useRef<HTMLDialogElement>(null)
  useEffect(()=>{
    const el=ref.current!
    el.showModal()
    el.querySelector<HTMLElement>("[data-initial-focus]")?.focus()
    return ()=>el.close()
  },[])
  return <dialog ref={ref} className={drawer?"drawer":wide?"wide":""}
    aria-label={title} onCancel={e=>{e.preventDefault();if(!busy)close()}}
    onClick={e=>{if (!busy&&e.target===e.currentTarget) close()}}>
    <section>
      <header className="line"><h2 className="grow">{title}</h2>
        <button className="icon" aria-label="关闭" disabled={busy} onClick={close}><X/></button>
      </header>
      {children}
    </section>
  </dialog>
}
export function SyntaxHelp() {
  return <>
    <p>空格连接的条件需要在同一条记录中同时满足。</p>
    <dl>{[
      ["云岚 华东","同时包含两个词"],
      ["北京 | 上海","包含任一词"],
      ["服务器 -停用","包含服务器，排除停用"],
      ['"华东 大区"',"保留短语中的空格"],
      ["客户:云岚","在客户字段或对应别名列内查找"],
      ["合同编号:=HT-001","整格等于指定编号"],
      ["(北京 OR 上海) AND 设备","支持括号和大写 AND、OR、NOT"],
      ["file:合同 sheet:清单","限定文件名与工作表名"]
    ].map(([example,meaning])=><div key={example} className="line">
      <dt><code>{example}</code></dt><dd>{meaning}</dd>
    </div>)}</dl>
    <p className="line"><Search/>Ctrl + K 聚焦搜索框，Enter 立即查询。</p>
    <p>单击查询结果可复制该格原文。右键单元格可复制整行、筛选或打开原表。左右联查左侧仍是单击查询。</p>
    <p>按住表头六点手柄拖动可调列序，单击手柄选整列。拖动表头右边缘调整列宽，双击适应本页内容。右键数据格可查看完整内容。</p>
    <p>拖选多格、Shift 连选或 Ctrl 追加后按 Ctrl + C 复制。</p>
    <p>半选框表示只选了部分行或单元格。点击半选框可选中整行或整组。按住 Ctrl 追加单元格时，已选整行会保留。</p>
  </>
}
