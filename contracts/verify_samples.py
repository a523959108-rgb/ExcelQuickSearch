from pathlib import Path
from zipfile import ZipFile
from xml.etree import ElementTree as et
import csv, unicodedata, datetime
root = Path(__file__).resolve().parents[1] / 'samples'
src, backup, expected = [next(root.glob(f'0{i}_*')) for i in (1,2,3)]
def parse(folder,filename):
    with ZipFile(folder/filename) as z:
        assert z.testzip() is None
        for entry in z.namelist():
            if entry.endswith(('.xml','.rels')):
                et.fromstring(z.read(entry))
        strings = [''.join(si.itertext()) for si in et.fromstring(z.read('xl/sharedStrings.xml'))] if 'xl/sharedStrings.xml' in z.namelist() else []
        names=[s.attrib['name'] for s in et.fromstring(z.read('xl/workbook.xml')).find('{*}sheets')]
        result={}
        for i,name in enumerate(names,1):
            sheet=et.fromstring(z.read(f'xl/worksheets/sheet{i}.xml'))
            assert sheet.find('.//{*}pane') is not None
            cells={}; formulas={}; raw={}
            for c in sheet.findall('.//{*}c'):
                t=c.get('t','n'); r=c.attrib['r']
                v=c.findtext('{*}v')
                assert t!='e'
                if v is not None and v!='':
                    if t=='s': v=strings[int(v)]
                    if t=='n': v=float(v)
                    cells[r]=v
                    if c.find('{*}f') is not None:
                        formulas[r]=c.findtext('{*}f')
                if c.find('{*}f') is not None: assert r in cells
            merges={c.get('ref') for c in sheet.findall('.//{*}mergeCell')}
            result[name]=(cells,formulas,merges)
        return result

def rowlist(cells,start,n):
    nrows=max(int(addr[1:]) for addr in cells)
    return [[cells.get(col+str(num),'') for col in 'ABCDEFGH'[:n]] for num in range(start,nrows+1)]

assert len(list(src.glob('*'))) == 6
cust = parse(src,'01_客户档案.xlsx')['客户清单'][0]
assert cust['A2']=='001234' and cust['C2']=='123456789012345678'
assert cust['E3']+cust['F3']=='辰风雪凇'
assert unicodedata.normalize('NFKC',cust['F2']).lower()=='ht202608'
assert cust['F5'].index('Z9QEND') > 64
projects = parse(src,'03_项目进度.xlsx')
assert len(projects)==2
pc,_,m=projects['项目明细']
assert m=={'A2:A3'} and 'A3' not in pc
pc['A3']=pc['A2']
pr,_,m2=projects['分期预算']
assert m2=={'B1:C1','D1:E1','F1:H1'}
assert pr['B2']==pr['D2']=='材料' and pr['F2']==pr['H2']=='备注' and 'G2' not in pr
ships=parse(src,'04_发货明细.xlsx')['发货清单'][0]
orders=rowlist(ships,2,8)
assert len(orders)==245 and all(o[1]=='批次青禾' and not o[7] for o in orders)
assert [o[0] for o in orders if o[2]=='华东']==[f'FH-{i:03}' for i in range(5,246,5)]
assert [o[0] for o in orders[200:]]==[f'FH-{i:03}' for i in range(201,246)]
print('客户档案 · 文本编码与跨列边界通过，项目双表头与合并通过，245 行发货编号与 49 行华东筛选通过')
def contracts(folder):
    cc, formulas, m = parse(folder,'02_合同台账.xlsx')['合同清单']
    assert cc['A4']=='合同编号' and cc['B4']=='客户全称'
    assert m=={'A1:H1','A2:H2'}
    assert len(formulas)==6
    for r in range(5,11):
        assert f'C{r}*D{r}' in formulas[f'E{r}']
        assert cc[f'E{r}']==cc[f'C{r}']*cc[f'D{r}']
    return rowlist(cc,5,8)

old=contracts(src); new=contracts(backup)
assert old[0][0]=='HT-001' and old[0][4]==120000
assert datetime.date(1899,12,30)+datetime.timedelta(days=old[0][5])==datetime.date(2026,1,14)
assert new[3][0]=='HT-001' and new[3][4]==135000 and new[0][0]=='HT-003'
assert {r[0] for r in old}-{r[0] for r in new}=={'HT-005'}
assert {r[0] for r in new}-{r[0] for r in old}=={'HT-007'}
assert [[r[0] for r in recs if '云岚' in r[i]] for recs,i in [(rowlist(cust,2,6),1),(old,1),(rowlist(pc,2,6),0)]]==[['001234'],['HT-001','HT-002'],['云岚科技有限公司']*2]
assert [r[0] for r in old if r[-1]=='华东 大区']==['HT-001','HT-002','HT-006']
print('合同台账 · 12 个公式缓存、原始时间、两版排序变更与新增删除、别名 1+2+2 通过')
def csvdata(name,enc):
    with (src/name).open(encoding=enc,newline='') as f:
        return list(csv.reader(f))
u8=csvdata('05_库存_UTF8.csv','utf-8-sig')
gb=csvdata('06_库存_GB18030.csv','gb18030')
assert (src/'05_库存_UTF8.csv').read_bytes().startswith(b'\xef\xbb\xbf')
assert u8[0]==gb[0] and len(u8)==len(gb)==4 and all(len(r)==5 for r in [*u8,*gb])
assert u8[2][-1]=='第一箱 "东区"\r\n第二箱 | 西区' and u8[3][0]=='KC-103' and u8[3][3]=='0'
assert gb[2][-1]=='货架编码㐀段' and len('㐀'.encode('gb18030'))==4
assert [r[0] for r in [*u8,*gb] if '蓝桥仓' in r]==['KC-101','KC-201']
inp=(expected/'待查客户.txt').read_text(encoding='utf-8').splitlines()
qa=parse(expected,'批量对账.xlsx')
summary=rowlist(qa['对账输入'][0],2,6)
assert [r[0] for r in summary]==inp
assert len(inp)==5 and len(set(inp))==4
matches=[[r[0] for r in old if r[1]==v] for v in inp]
assert [len(xs) for xs in matches]==[r[1] for r in summary]==[2,1,0,2,1]
assert ['、'.join(xs) for xs in matches]==[r[4] for r in summary]
assert [xs[0] if len(xs)==1 else '' for xs in matches]==[r[2] for r in summary]==['','HT-003','','','HT-004']
assert [r[3] for r in summary]==['多条命中','唯一命中','未命中','多条命中','唯一命中']
details=rowlist(qa['全部命中明细'][0],2,4)
dedup=rowlist(qa['去重检索结果'][0],2,3)
assert details==[[seq,v,row[0],rn] for seq,v in enumerate(inp,1) for rn,row in enumerate(old,5) if row[1]==v]
assert dedup==[[row[0],row[1],rn] for rn,row in enumerate(old,5) if row[1] in inp]
assert len(summary)==5 and len(details)==6 and len(dedup)==4
print('主表 5 行，2 个唯一结果和 3 个空值；明细 6 行，序号 1/1/2/4/4/5；去重结果 4 行。')
assert len(set(x for xs in matches for x in xs))==4
assert [v for v,xs in zip(inp,matches) if not xs]==['星湾工业有限公司']
print('CSV 编码、四字节汉字、引号与换行通过。批量输入 5 / 去重 4 / 命中 3 / 不同合同 4，逐行与对照表相符')
all_rows=[*rowlist(cust,2,6),*old,*rowlist(pc,2,6),*rowlist(pr,3,8),*orders,*u8[1:],*gb[1:]]
assert len(all_rows)==269
def hits(phrase):
    return [r for r in all_rows if any(phrase in unicodedata.normalize('NFKC',str(v)).lower() for v in r)]
for w,n in [('云岚',5),('岚',5),('辰风雪凇',0),('ht202608',1),('z9qend',1),('华东 大区',3),('蓝桥仓',2),('服务器',2),('90123',1),('批次青禾',245),('璇玑',1)]:
    assert len(hits(w))==n, (w,hits(w)[:5])
assert len([r for r in hits('服务器') if not any('停用' in str(x) for x in r)])==1
print('初始数据合计 269 行，逐格内容与跨列反例通过')

# Derive the checks from the source rows, independently of the application's engine.
review = root/'10_签约收款核对'
def sample_table(path, delimiter=','):
    with path.open(encoding='utf-8-sig', newline='') as f:
        return list(csv.DictReader(f, delimiter=delimiter))

orders = sample_table(review/'查询用表/签约.csv')
receipts = sample_table(review/'查询用表/收款.csv')
checklist = sample_table(review/'待查客户.txt', '\t')
assert len(orders) == len(receipts) == len(checklist) == 6
keys = [row['客户编码'] for row in checklist]
assert keys == ['001234','001235','','001236','001237','001234']
matched = [[r for r in orders if s and unicodedata.normalize('NFKC',r['客户编码']) == s] for s in keys]
assert list(map(len, matched)) == [2,2,0,1,0,2] and not matched[3][0]['跟进人']
assert len({r['合同编号'] for hits in matched for r in hits}) == 5
assert len({r['客户编码'] for r in matched[1]}) == 2
pairs = [(r,p) for r in orders for p in receipts if r['合同编号'] == p['合同编码']]
assert len(pairs) == 6 and sum(1 for r,_ in pairs if r['分区']=='北区') == 3
assert {r['合同编号'] for r in orders}-{r['合同编号'] for r,_ in pairs} == {'HT-004'}
assert [r['合同编号'] for r,p in pairs if (r['实收金额'],r['跟进人']) != (p['到账金额'],p['经办'])] == ['HT-001','HT-002','HT-005']
assert [r['合同编号'] for r,p in pairs if not any([r['实收金额'],r['跟进人'],p['到账金额'],p['经办']])] == ['HT-006']
print('签约收款样例通过，6 个输入位置、7 条按序明细、3 条差异、1 份无收款的合同。')
