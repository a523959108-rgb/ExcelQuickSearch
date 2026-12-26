import {lazy, Suspense, type ComponentType} from "react"
import {Modal} from "./Chrome"

// The desktop build embeds all chunks. Loading a specialist dialog on first use
// keeps its view, styles and helper code out of the search startup path.
function deferred<Props extends {close:()=>void}>(title:string, load:()=>Promise<ComponentType<Props>>) {
  const Loaded = lazy(async () => {
    try {
      const Dialog = await load()
      return {default: ({params}:{params:Props}) => <Dialog {...params}/>}
    } catch {
      return {default: ({params}:{params:Props}) => <Modal title={title} close={params.close}>
        <p role="alert">没有载入这个工具。请先保存当前工作，再重启应用。若仍无法打开，请重新安装完整的 Beta 包。</p>
      </Modal>}
    }
  })
  return function DeferredDialog(props: Props) {
    return <Suspense fallback={<Modal title={title} close={props.close}><span role="status">正在打开…</span></Modal>}>
      <Loaded params={props}/>
    </Suspense>
  }
}

export const Versions = deferred("多版本对比", async()=> (await import("./Versions")).Versions)
export const Alignment = deferred("批量比对", async()=> (await import("./Alignment")).Alignment)
export const SheetEditor = deferred("修正表头与表块", async()=> (await import("./SheetEditor")).SheetEditor)
export const ExportDialog = deferred("下载为新表格", async()=> (await import("./ExportDialog")).ExportDialog)
