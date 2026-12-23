//! Pictures: put together, written as PNG, printed into the CI log.
use kalam_app::pill::still::Picture;
use windows::core::Result;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, CAPTUREBLT, DIB_RGB_COLORS, SRCCOPY,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat24bppBGR, IWICImagingFactory,
    WICBitmapEncoderNoCache,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STATFLAG_NONAME, STATSTG,
    STREAM_SEEK_SET,
};
use windows::Win32::UI::Shell::SHCreateMemStream;

/// Opaque `0x00RRGGBB`.
pub struct Sheet {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u32>,
}

impl Sheet {
    pub fn new(width: usize, height: usize, back: impl Fn(usize, usize) -> u32) -> Sheet {
        let pixels = (0..width * height).map(|i| back(i % width, i / width)).collect();
        Sheet { width, height, pixels }
    }

    pub fn lay(&mut self, picture: &Picture, left: usize, top: usize) {
        for (y, row) in picture.pixels.chunks_exact(picture.width).enumerate() {
            for (x, &over) in row.iter().enumerate() {
                let (x, y) = (left + x, top + y);
                if x < self.width && y < self.height {
                    let under = &mut self.pixels[y * self.width + x];
                    let left_over = 255 - (over >> 24);
                    let part = |shift: u32| {
                        let below = (*under >> shift & 0xFF) * left_over / 255;
                        ((over >> shift & 0xFF) + below).min(255) << shift
                    };
                    *under = part(16) | part(8) | part(0);
                }
            }
        }
    }

    /// Written to the folder in `KALAM_SHOTS`, or printed when running on CI.
    pub fn send(&self, name: &str) {
        let png = self.png().expect("encode");
        if let Ok(folder) = std::env::var("KALAM_SHOTS") {
            std::fs::write(std::path::Path::new(&folder).join(format!("{name}.png")), &png).expect("write");
        } else if std::env::var_os("CI").is_some() {
            let text = base64(&png);
            let parts: Vec<&[u8]> = text.as_bytes().chunks(8000).collect();
            for (at, part) in parts.iter().enumerate() {
                println!("@@IMG {name}.png {at} {} {}", parts.len(), String::from_utf8_lossy(part));
            }
        }
    }

    fn png(&self) -> Result<Vec<u8>> {
        let rows: Vec<u8> =
            self.pixels.iter().flat_map(|p| [*p as u8, (*p >> 8) as u8, (*p >> 16) as u8]).collect();
        // SAFETY: plain COM calls; the pixel buffer is as large as we say.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let stream = SHCreateMemStream(None).expect("stream");
            let encoder = factory.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let (mut frame, mut options) = (None, None);
            encoder.CreateNewFrame(&mut frame, &mut options)?;
            let frame = frame.expect("frame");
            frame.Initialize(options.as_ref())?;
            frame.SetSize(self.width as u32, self.height as u32)?;
            let mut format = GUID_WICPixelFormat24bppBGR;
            frame.SetPixelFormat(&mut format)?;
            assert_eq!(format, GUID_WICPixelFormat24bppBGR);
            frame.WritePixels(self.height as u32, self.width as u32 * 3, &rows)?;
            frame.Commit()?;
            encoder.Commit()?;
            let mut size = STATSTG::default();
            stream.Stat(&mut size, STATFLAG_NONAME)?;
            stream.Seek(0, STREAM_SEEK_SET, None)?;
            let mut png = vec![0u8; size.cbSize as usize];
            let mut read = 0;
            stream.Read(png.as_mut_ptr().cast(), png.len() as u32, Some(&mut read)).ok()?;
            png.truncate(read as usize);
            Ok(png)
        }
    }
}

/// A part of the screen, with layered windows.
pub fn screen(left: i32, top: i32, width: i32, height: i32) -> Sheet {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: the bitmap has `width * height` pixels and is read before it is deleted.
    unsafe {
        let desktop = GetDC(None);
        let dc = CreateCompatibleDC(Some(desktop));
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).expect("bitmap");
        let old = SelectObject(dc, bitmap.into());
        let copied = BitBlt(dc, 0, 0, width, height, Some(desktop), left, top, SRCCOPY | CAPTUREBLT);
        let count = (width * height) as usize;
        let mut pixels = vec![0u32; count];
        if copied.is_ok() {
            pixels.copy_from_slice(std::slice::from_raw_parts(bits.cast::<u32>(), count));
        }
        SelectObject(dc, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, desktop);
        let pixels = pixels.into_iter().map(|p| p & 0xFF_FFFF).collect();
        Sheet { width: width as usize, height: height as usize, pixels }
    }
}

fn base64(data: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(data.len() * 4 / 3 + 4);
    for three in data.chunks(3) {
        let number = three.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - three.len()));
        for place in 0..4 {
            let letter = LETTERS[(number >> (18 - 6 * place) & 63) as usize];
            text.push(if place <= three.len() { letter as char } else { '=' });
        }
    }
    text
}

#[test]
fn base64_is_standard() {
    assert_eq!([base64(b"Man"), base64(b"Ma"), base64(b"M")], ["TWFu", "TWE=", "TQ=="]);
}
