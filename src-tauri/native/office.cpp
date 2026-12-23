// Small IDispatch bridge. File names, sheet titles and passwords are BSTRs,
// never command lines. New opens always disable VBA, events and link updates.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <objbase.h>
#include <oleauto.h>
#include <wtsapi32.h>
#include <wincred.h>
#pragma comment(lib, "credui.lib")
#include <string>
#include <vector>
#include <algorithm>
#include <utility>

namespace {
using std::wstring;
struct Error {};
void ok(HRESULT hr) { if (FAILED(hr)) throw Error{}; }

struct Value {
    VARIANT v;
    Value(){VariantInit(&v);}
    Value(long n):Value(){v.vt=VT_I4;v.lVal=n;}
    Value(const wchar_t* s):Value(){v.vt=VT_BSTR;v.bstrVal=SysAllocString(s);if(!v.bstrVal)throw Error{};}
    Value(const Value& x):Value(){ok(VariantCopy(&v,const_cast<VARIANT*>(&x.v)));}
    Value(Value&& x) noexcept:v(x.v){VariantInit(&x.v);}
    Value& operator=(Value x){std::swap(v,x.v);return *this;}
    ~Value(){
        if(v.vt==VT_BSTR && v.bstrVal)SecureZeroMemory(v.bstrVal,SysStringByteLen(v.bstrVal));
        VariantClear(&v);
    }
    static Value flag(bool b){ Value x; x.v.vt=VT_BOOL;x.v.boolVal=b?VARIANT_TRUE:VARIANT_FALSE;return x; }
    static Value dispatch(IDispatch* p){ Value x;x.v.vt=VT_DISPATCH;x.v.pdispVal=p;return x; }
    IDispatch* ptr() const { if(v.vt!=VT_DISPATCH||!v.pdispVal)throw Error{};return v.pdispVal; }
    long number() const {Value x;ok(VariantChangeType(&x.v,const_cast<VARIANT*>(&v),0,VT_I4));return x.v.lVal;}
    wstring text() const {
        if(v.vt==VT_EMPTY||v.vt==VT_NULL)return L"";
        Value x;ok(VariantChangeType(&x.v,const_cast<VARIANT*>(&v),0,VT_BSTR));
        return wstring(x.v.bstrVal,SysStringLen(x.v.bstrVal));
    }
    Value call(const wchar_t* name,std::vector<Value> args={},WORD kind=DISPATCH_PROPERTYGET|DISPATCH_METHOD) const {
        auto obj=ptr(); DISPID id; auto n=const_cast<wchar_t*>(name);
        ok(obj->GetIDsOfNames(IID_NULL,&n,1,LOCALE_USER_DEFAULT,&id));
        std::vector<VARIANTARG> reversed;
        for(auto it=args.rbegin();it!=args.rend();++it)reversed.push_back(it->v);
        DISPID named=DISPID_PROPERTYPUT;
        DISPPARAMS params{reversed.empty()?nullptr:reversed.data(),nullptr,(UINT)reversed.size(),0};
        if(kind==DISPATCH_PROPERTYPUT){params.rgdispidNamedArgs=&named;params.cNamedArgs=1;}
        Value result; EXCEPINFO ex{};UINT bad=0;
        auto hr=obj->Invoke(id,IID_NULL,LOCALE_USER_DEFAULT,kind,&params,&result.v,&ex,&bad);
        SysFreeString(ex.bstrSource);SysFreeString(ex.bstrDescription);SysFreeString(ex.bstrHelpFile);
        ok(hr);return result;
    }
    void set(const wchar_t* prop,Value val) const {call(prop,{std::move(val)},DISPATCH_PROPERTYPUT);}
    void quiet(const wchar_t* method) const noexcept {try{call(method);}catch(...){}}
};
Value appFor(const wchar_t* id,bool attach) {
    CLSID clsid;ok(CLSIDFromProgID(id,&clsid));
    IDispatch* p=nullptr;
    if(attach){
        IUnknown* obj=nullptr;ok(GetActiveObject(clsid,nullptr,&obj));
        auto hr=obj->QueryInterface(IID_IDispatch,(void**)&p);obj->Release();ok(hr);
    }else ok(CoCreateInstance(clsid,nullptr,CLSCTX_LOCAL_SERVER,IID_IDispatch,(void**)&p));
    return Value::dispatch(p);
}
struct Options {
    Value app;
    std::vector<std::pair<const wchar_t*,Value>> saved;
    explicit Options(const Value& a):app(a){}
    void apply(const wchar_t* name,Value v){
        saved.emplace_back(name,app.call(name));app.set(name,std::move(v));
    }
    ~Options(){
        for(auto i=saved.rbegin();i!=saved.rend();++i)try{app.set(i->first,i->second);}catch(...){}
    }
};
void focus(const Value& app,const Value& book,const wchar_t* title,const wchar_t* address,long row){
    app.set(L"Visible",Value::flag(true));book.call(L"Activate");
    auto sheet=book.call(L"Worksheets").call(L"Item",{title});sheet.call(L"Activate");
    sheet.call(L"Range",{address}).call(L"Select");
    try{app.call(L"ActiveWindow").set(L"ScrollRow",std::max(1L,row-3));}catch(...){}
    try{auto hwnd=(HWND)(LONG_PTR)app.call(L"Hwnd").number();
        if(IsIconic(hwnd))ShowWindow(hwnd,SW_RESTORE);
        SetForegroundWindow(hwnd);}catch(...){}
}
using Push=bool (*)(void*,const wchar_t*,long,long,const wchar_t*);
// Iterate only .Text in a password-authorized, read-only session. No temporary files.
void readRows(const Value& book,Push push,void* context){
    auto sheets=book.call(L"Worksheets");
    long count=sheets.call(L"Count").number(),remaining=100000;
    for(long i=1;i<=count;i++){
        auto sheet=sheets.call(L"Item",{i});
        if(sheet.call(L"Visible").number()!=-1)continue;
        auto name=sheet.call(L"Name").text();
        auto used=sheet.call(L"UsedRange");
        long rows=used.call(L"Rows").call(L"Count").number(), cols=used.call(L"Columns").call(L"Count").number();
        if(rows<1||cols<1||rows>remaining/cols)throw Error{};
        remaining-=rows*cols;
        long top=used.call(L"Row").number(),left=used.call(L"Column").number();
        auto cells=used.call(L"Cells");
        for(long r=1;r<=rows;r++)for(long c=1;c<=cols;c++){
            auto s=cells.call(L"Item",{r,c}).call(L"Text").text();
            if(!s.empty()&&!push(context,name.c_str(),top+r-1,left+c-1,s.c_str()))throw Error{};
        }
    }
}
struct Apt {
    HRESULT hr=CoInitializeEx(nullptr,COINIT_APARTMENTTHREADED);
    ~Apt(){if(SUCCEEDED(hr))CoUninitialize();}
};
}
// mode 0 locate, 1 session-only reading, 2 user-requested conversion of ET.
// result 0 success, 1 no COM server, 2 automation unavailable, 3 password/read failure, 4 unsaved changes.
extern "C" int eqs_office(int mode,int suite,const wchar_t* file,const wchar_t* sheet,
    const wchar_t* cell,long row,const wchar_t* password,const wchar_t* output,Push push,void* context) noexcept {
    Apt init;
    if(FAILED(init.hr))return 2;
    int status=1;
    const wchar_t* apps[]={L"Excel.Application",L"KET.Application",L"ET.Application"};
    for(int pass=mode==0?0:1;pass<2;pass++){
        for(int i=0;i<3;i++){
            if((suite==1&&i!=0)||(suite==2&&i==0))continue;
            Value app,book;bool own=false,opened=false;
            try {
                app=appFor(apps[i],pass==0);status=2;
                auto books=app.call(L"Workbooks");
                long n=books.call(L"Count").number();
                if(!pass){
                    for(long j=1;j<=n;j++){
                        auto current=books.call(L"Item",{j});
                        if(_wcsicmp(current.call(L"FullName").text().c_str(),file)==0){
                            try {
                                if(!current.call(L"Saved").number())return 4;
                                Options safe(app);
                                safe.apply(L"EnableEvents",Value::flag(false));
                                focus(app,current,sheet,cell,row);return 0;
                            }catch(...){return 2;}
                        }
                    }
                    continue;
                }
                own=n==0&&!app.call(L"Visible").number();
                if(!own)continue;
                {
                    Options safe(app);
                    safe.apply(L"AutomationSecurity",3L);
                    if(app.call(L"AutomationSecurity").number()!=3)throw Error{};
                    safe.apply(L"EnableEvents",Value::flag(false));
                    safe.apply(L"DisplayAlerts",Value::flag(false));
                    Value omitted;omitted.v.vt=VT_ERROR;omitted.v.scode=DISP_E_PARAMNOTFOUND;
                    book=books.call(L"Open",{file,0L,Value::flag(true),omitted,password,L"",Value::flag(true),
                              omitted,omitted,Value::flag(false),Value::flag(false),omitted,Value::flag(false)});
                    opened=true;
                    if(mode==1)readRows(book,push,context);
                    if(mode==2)book.call(L"SaveAs",{output,51L});
                    if(!mode){focus(app,book,sheet,cell,row);return 0;}
                    book.call(L"Close",{Value::flag(false)});opened=false;
                }
                if(own)app.quiet(L"Quit");return 0;
            }catch(...){
                if(opened)try{book.call(L"Close",{Value::flag(false)});}catch(...){}
                if(own)app.quiet(L"Quit");
                if(mode==1&&(own||opened))return 3;
            }
        }
    }
    return status;
}
extern "C" bool eqs_inactive() noexcept {
    LASTINPUTINFO li{sizeof(LASTINPUTINFO),0};
    if(GetLastInputInfo(&li)&&GetTickCount()-li.dwTime>=900000)return true;
    LPWSTR buf=nullptr; DWORD bytes=0;
    if(!WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE,WTS_CURRENT_SESSION,WTSSessionInfoEx,&buf,&bytes))return false;
    auto s=reinterpret_cast<WTSINFOEXW*>(buf);
    bool locked=bytes>=sizeof(WTSINFOEXW)&&s->Level==1&&s->Data.WTSInfoExLevel1.SessionFlags==WTS_SESSIONSTATE_LOCK;
    WTSFreeMemory(buf);
    return locked;
}
extern "C" bool eqs_local(const wchar_t* path) noexcept {
    wchar_t root[MAX_PATH+1]{};
    if(!GetVolumePathNameW(path,root,MAX_PATH))return false;
    auto type=GetDriveTypeW(root);
    return type==DRIVE_FIXED||type==DRIVE_REMOVABLE;
}

// Prompt for the workbook password in native UI only. It is never an IPC argument,
// a login to the Windows user account, or a saved password in Credential Manager.
extern "C" int eqs_workbook_prompt(HWND parent,const wchar_t* message,
    wchar_t* password,unsigned long size) noexcept {
    CREDUI_INFOW ui{};
    ui.cbSize=sizeof(ui);
    ui.hwndParent=parent;
    ui.pszCaptionText=L"ExcelQuickSearch · 工作簿打开密码";
    ui.pszMessageText=message;
    wchar_t label[CREDUI_MAX_USERNAME_LENGTH+1]=L"ExcelQuickSearch";
    BOOL save=FALSE;
    const auto rc=CredUIPromptForCredentialsW(&ui,L"ExcelQuickSearch",nullptr,0,
        label,_countof(label),password,size,&save,
        CREDUI_FLAGS_DO_NOT_PERSIST | CREDUI_FLAGS_GENERIC_CREDENTIALS | CREDUI_FLAGS_ALWAYS_SHOW_UI);
    SecureZeroMemory(label,sizeof(label));
    if(rc==ERROR_CANCELLED)return 1;
    return rc==NO_ERROR?0:2;
}
