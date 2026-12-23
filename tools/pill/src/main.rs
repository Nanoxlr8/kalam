use windows::{core::*, Win32::{Foundation::*, Graphics::{Direct2D::{*, Common::*}, DirectWrite::*, Dxgi::Common::*, Gdi::*}, System::{LibraryLoader::*, ProcessStatus::*, Threading::*}, UI::{WindowsAndMessaging::*}}};
unsafe extern "system" fn wp(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT { if m==WM_DESTROY { PostQuitMessage(0); } DefWindowProcW(h,m,w,l) }
fn main() -> Result<()> { unsafe {
  let hi = GetModuleHandleW(None)?;
  let cls = w!("KPill");
  RegisterClassW(&WNDCLASSW{ lpfnWndProc: Some(wp), hInstance: hi.into(), lpszClassName: cls, ..Default::default()});
  let (w,h)=(460,72);
  let hwnd = CreateWindowExW(WS_EX_LAYERED|WS_EX_TOPMOST|WS_EX_TOOLWINDOW|WS_EX_NOACTIVATE, cls, w!("pill"), WS_POPUP, 60,60,w,h,None,None,Some(hi.into()),None)?;
  let f: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
  let rt = f.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES{ pixelFormat: D2D1_PIXEL_FORMAT{format:DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode:D2D1_ALPHA_MODE_PREMULTIPLIED}, ..Default::default()})?;
  let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
  let tf = dw.CreateTextFormat(w!("Segoe UI"), None, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, 17.0, w!("ar"))?;
  tf.SetReadingDirection(DWRITE_READING_DIRECTION_RIGHT_TO_LEFT)?; tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
  let sdc = GetDC(None); let dc = CreateCompatibleDC(Some(sdc));
  let bi = BITMAPINFO{ bmiHeader: BITMAPINFOHEADER{ biSize: 40, biWidth: w, biHeight: -h, biPlanes:1, biBitCount:32, ..Default::default()}, ..Default::default()};
  let mut bits = std::ptr::null_mut(); let bmp = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0)?; SelectObject(dc, bmp.into());
  rt.BindDC(dc, &RECT{left:0,top:0,right:w,bottom:h})?;
  let t0=std::time::Instant::now(); let n=120;
  for i in 0..n {
    rt.BeginDraw(); rt.Clear(Some(&D2D1_COLOR_F{r:0.,g:0.,b:0.,a:0.}));
    let b = rt.CreateSolidColorBrush(&D2D1_COLOR_F{r:0.07,g:0.07,b:0.1,a:0.95}, None)?;
    rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT{rect:D2D_RECT_F{left:4.,top:4.,right:w as f32-4.,bottom:h as f32-4.},radiusX:32.,radiusY:32.}, &b);
    let r = rt.CreateSolidColorBrush(&D2D1_COLOR_F{r:1.0,g:0.35,b:0.42,a:1.0}, None)?;
    for k in 0..24 { let a=((i as f32*0.2+k as f32*0.6).sin().abs())*18.+4.; let x=28.+k as f32*6.; rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT{rect:D2D_RECT_F{left:x,top:36.-a,right:x+3.,bottom:36.+a},radiusX:1.5,radiusY:1.5}, &r); }
    let wht = rt.CreateSolidColorBrush(&D2D1_COLOR_F{r:1.,g:1.,b:1.,a:1.}, None)?;
    let s: Vec<u16> = "بكرة عندنا meeting مع الـ client".encode_utf16().collect();
    rt.DrawText(&s, &tf, &D2D_RECT_F{left:180.,top:0.,right:w as f32-26.,bottom:h as f32}, &wht, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
    rt.EndDraw(None, None)?;
    let sz=SIZE{cx:w,cy:h}; let p0=POINT{x:0,y:0};
    UpdateLayeredWindow(hwnd, Some(sdc), None, Some(&sz), Some(dc), Some(&p0), COLORREF(0), Some(&BLENDFUNCTION{BlendOp:0,BlendFlags:0,SourceConstantAlpha:255,AlphaFormat:1}), ULW_ALPHA)?;
    if i==0 { let _=ShowWindow(hwnd, SW_SHOWNOACTIVATE); }
  }
  let per=t0.elapsed().as_secs_f64()*1000./n as f64;
  let mut m=PROCESS_MEMORY_COUNTERS_EX2::default(); GetProcessMemoryInfo(GetCurrentProcess(), &mut m as *mut _ as *mut PROCESS_MEMORY_COUNTERS, std::mem::size_of_val(&m) as u32)?;
  println!("frame {per:.2} ms  ws {:.1} MB private {:.1} MB", m.WorkingSetSize as f64/1e6, m.PrivateUsage as f64/1e6);
  let end=std::time::Instant::now(); let mut msg=MSG::default();
  while end.elapsed().as_secs()<6 { while PeekMessageW(&mut msg,None,0,0,PM_REMOVE).as_bool(){ DispatchMessageW(&msg);} std::thread::sleep(std::time::Duration::from_millis(15)); }
  Ok(())
}}
