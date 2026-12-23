use std::{sync::mpsc, time::*};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::{core::*, Win32::{Foundation::*, System::{Com::*, LibraryLoader::*, ProcessStatus::*, Threading::*, Diagnostics::ToolHelp::*}, UI::{WindowsAndMessaging::*, Accessibility::*, Input::KeyboardAndMouse::*}}};
unsafe extern "system" fn wp(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT { DefWindowProcW(h,m,w,l) }
fn mem(pid:u32)->(f64,f64){unsafe{ let Ok(h)=OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION|PROCESS_VM_READ,false,pid) else {return (0.,0.)}; let mut m=PROCESS_MEMORY_COUNTERS_EX2::default(); let _=GetProcessMemoryInfo(h,&mut m as *mut _ as *mut _,std::mem::size_of_val(&m) as u32); let _=CloseHandle(h);(m.WorkingSetSize as f64/1e6,m.PrivateWorkingSetSize as f64/1e6)}}
fn tree()->Vec<(u32,String)>{unsafe{ let me=GetCurrentProcessId(); let s=CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS,0).unwrap(); let mut e=PROCESSENTRY32W{dwSize:std::mem::size_of::<PROCESSENTRY32W>() as u32,..Default::default()}; let mut all=vec![]; let mut ok=Process32FirstW(s,&mut e).is_ok(); while ok { let n=String::from_utf16_lossy(&e.szExeFile).trim_end_matches('\0').to_string(); all.push((e.th32ProcessID,e.th32ParentProcessID,n)); ok=Process32NextW(s,&mut e).is_ok(); } let mut set=vec![me]; loop{ let n=set.len(); for (p,pp,_) in &all { if set.contains(pp)&&!set.contains(p){set.push(*p)} } if set.len()==n {break} } all.into_iter().filter(|(p,_,_)|set.contains(p)).map(|(p,_,n)|(p,n)).collect()}}
fn report(tag:&str){ let mut t=(0.,0.); let mut n=0; for (p,_) in tree(){ let m=mem(p); t.0+=m.0; t.1+=m.1; n+=1;} let me=mem(unsafe{GetCurrentProcessId()}); println!("{tag}: self ws {:.1} private {:.1} MB | tree {n} procs ws {:.1} private {:.1} MB",me.0,me.1,t.0,t.1); }
fn pump(ms:u64){unsafe{ let t=Instant::now(); let mut m=MSG::default(); while t.elapsed().as_millis()<ms as u128 { while PeekMessageW(&mut m,None,0,0,PM_REMOVE).as_bool(){ let _=TranslateMessage(&m); DispatchMessageW(&m);} std::thread::sleep(Duration::from_millis(5)); }}}
fn main()->windows::core::Result<()>{unsafe{
  CoInitializeEx(None,COINIT_APARTMENTTHREADED).ok()?;
  report("start");
  let hi=GetModuleHandleW(None)?; RegisterClassW(&WNDCLASSW{lpfnWndProc:Some(wp),hInstance:hi.into(),lpszClassName:w!("KW"),..Default::default()});
  let hwnd=CreateWindowExW(WINDOW_EX_STYLE(0),w!("KW"),w!("Kalam"),WS_OVERLAPPEDWINDOW|WS_VISIBLE,20,20,900,640,None,None,Some(hi.into()),None)?;
  let html=std::env::args().nth(1).unwrap_or_default();
  let t=Instant::now();
  let (tx,rx)=mpsc::channel();
  let dir=std::env::temp_dir().join("kalam-wv"); let d=HSTRING::from(dir.to_string_lossy().as_ref());
  CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(Box::new(move|h|{ CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(),PCWSTR(d.as_ptr()),None,&h).map_err(webview2_com::Error::WindowsError)}),Box::new(move|e,env|{e?; tx.send(env).ok(); Ok(())})).unwrap();
  let env:ICoreWebView2Environment=rx.recv().unwrap().unwrap();
  println!("env {:?}",t.elapsed());
  let (tx,rx)=mpsc::channel(); let e2=env.clone();
  CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(Box::new(move|h|e2.CreateCoreWebView2Controller(hwnd,&h).map_err(webview2_com::Error::WindowsError)),Box::new(move|e,c|{e?; tx.send(c).ok(); Ok(())})).unwrap();
  let c:ICoreWebView2Controller=rx.recv().unwrap().unwrap(); println!("controller {:?}",t.elapsed());
  c.SetBounds(RECT{left:0,top:0,right:880,bottom:600})?; let wv=c.CoreWebView2()?;
  let u=HSTRING::from(html); wv.Navigate(&u)?; pump(4000); report("webview open"); 
  if let Ok(w2)=wv.cast::<ICoreWebView2_19>(){ w2.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW)?; pump(2500); report("webview low-mem"); }
  c.Close()?; drop(wv); drop(c); drop(env); DestroyWindow(hwnd)?; pump(3000); report("webview closed");
  // input checks
  println!("RegisterHotKey F8 {:?}", RegisterHotKey(None,1,MOD_NOREPEAT,0x77)); println!("RegisterHotKey F12 {:?}", RegisterHotKey(None,2,MOD_NOREPEAT,0x7B));
  let ui:IUIAutomation=CoCreateInstance(&CUIAutomation,None,CLSCTX_INPROC_SERVER)?; let t=Instant::now(); let f=ui.GetFocusedElement(); println!("focused {:?} in {:?}", f.map(|f|(f.CurrentControlType(),f.CurrentName(),f.CurrentClassName())),t.elapsed()); report("uia");
  Ok(())
}}
