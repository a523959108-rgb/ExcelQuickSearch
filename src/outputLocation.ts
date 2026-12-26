// For a non-blocking warning only. The splitter never receives a query
// path or reads a query database. Compare full Windows path components.
function directoryKey(path:string){
 const win=path.replaceAll("/","\\").replace(/^\\\\\?\\UNC\\/i,"\\\\").replace(/^\\\\\?\\/,"")
 if(!/^(?:[A-Za-z]:\\|\\\\[^\\]+\\[^\\]+|\\[^\\])/.test(win))return ""
 const result:string[]=[]
 for(const part of win.split(/\\+/)){
  if(!part||part===".")continue
  if(part==="..")result.pop()
  else result.push(part.toLowerCase())
 }
 return result.length?(win.startsWith("\\\\")?"\\\\":"")+result.join("\\")+"\\":""
}
export function inQueryFolder(destination:string,roots:string[]){
 const target=directoryKey(destination)
 return !!target&&roots.some(folder=>{
  const root=directoryKey(folder)
  return !!root&&target.startsWith(root)
 })
}
