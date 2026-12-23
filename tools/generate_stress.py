from pathlib import Path
import csv,zipfile,collections,io
p=Path(__file__).resolve().parents[1]/'stress'
if p.exists(): raise SystemExit('stress 已存在，请选择空目录或先移动原文件。')
src=p/'01_仅扫描此目录'; src.mkdir(exist_ok=True, parents=True)
regions='华东 华南 华北 西南 华中'.split()
for b in range(10):
 with (src/f'压力明细_{b+1:02d}.csv').open('w',newline='',encoding='utf-8-sig') as f:
  w=csv.writer(f);w.writerow(['流水号','客户编号','客户名称','区域','状态','数量','单价','批次','核验码'])
  for i in range(1+b*100000,1+(b+1)*100000):
   key=(i-1)%10000+1
   w.writerow([f'LS-{i:07d}',f'{key:06d}',f'模拟商户{key:05d}',regions[(i-1)%5],('已结清' if (i-1)//5%2==0 else '待核对'),(i-1)%19+1, f'{i%318+72}.{i%100:02d}',f'PC-{b+1:02d}', 'A'*90+'Z9Q' if i==999999 else f'CY{i:08d}T'])
q=p/'02_检查清单';q.mkdir(exist_ok=True)
terms=[f'LS-{i*2000:07d}' for i in range(1,451)] + [f'LS-{i:07d}' for i in range(1000001,1000051)]
# Text mode on Windows would translate an explicit CRLF to CR CR LF.
for filename, expected in [('批量500词.txt', terms), ('预期未命中50词.txt', terms[450:])]:
 out = q / filename
 out.write_bytes('\r\n'.join(expected).encode('utf-8-sig'))
 assert out.read_bytes().decode('utf-8-sig').splitlines() == expected
cat=collections.Counter(); records=set(terms); hits=set()
for name in sorted(src.iterdir()):
 with name.open(encoding='utf-8-sig',newline='') as f:
  r=csv.reader(f); assert len(next(r))==9
  for j,row in enumerate(r,1):
   cat['rows']+=1
   assert len(row)==9 and row[0]=='LS-%07d'%cat['rows']
   if row[0] in records:hits.add(row[0])
   cat['east']+=row[3]=='华东'
   cat['east_pending']+=row[3]=='华东' and row[4]=='待核对'
   cat['tail']+=('Z9Q' in row[-1])
   cat['key']+=row[1]=='000001'
   cat['mid']+=('4567' in row[0])
  assert j==100000
assert cat['rows']==1000000 and cat['east']==200000 and cat['east_pending']==100000 and cat['tail']==1 and cat['key']==100 and hits==set(terms[:450])
(p/'先读我.txt').write_text(f"""ExcelQuickSearch v3.1    百万行独立压力样本
本目录数据全部为合成记录。解压后新建空白库，只将「01_仅扫描此目录」设为工作区。10 个 UTF-8 BOM CSV，每个有 1 行列头和 100,000 条数据。每行 9 列。按相同表头合并时有 1 组，按来源分组时有 10 组。先等索引全部完成。此样本衡量 CSV 多文件检索能力，不能替代格式复杂的大型 Excel 文件测试。

请关闭扩展匹配并清空其他条件。以下是预期值，已用独立脚本逐行核对原始文件。
流水号:LS-1000000  应有 1 条，在最后一个文件第 100001 行。
流水号:4567  应有 {cat['mid']} 条，包括编码内部片段。
客户编号:000001  应有 100 条。导出为 .xlsx 后，该编号仍为 6 位文本。
区域:华东  应有 200,000 条。首屏无需等待精确计数。
区域:华东 状态:待核对  应有 100,000 条，导出全部后应有 100,000 条数据及 1 行表头。
核验码:Z9Q  应有 1 条，流水号 LS-0999999，验证超长串尾部。
将「批量500词.txt」中的文本粘入批量查询，限定“流水号”整格精确匹配。应有 450 词命中 450 行，50 词未命中，顺序见「预期未命中50词.txt」。
重启同一库，应跳过 10 个未改文件。再对副本中单个文件作改动，应仅重建该文件。测试结束后移除测试工作区。

每个查询请记录 Windows 和办公套件版本、CPU、内存、磁盘、库是否加密、首屏耗时、总数完成耗时及峰值内存。样本检查没有测量软件性能。
""",encoding='utf-8-sig')

print(p,cat,len(hits))
