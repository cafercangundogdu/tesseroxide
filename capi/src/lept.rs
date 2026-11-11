//! Leptonica `Pix*` bridge (`TessBaseAPISetImage2`, `TessBaseAPIProcessPage`).
//!
//! libtesseroxide_c does NOT LINK against Leptonica: a program that takes `Pix*` already links Leptonica, so the
//! accessors (`pixGetWidth`, `pixGetData`, ...) are found at run time in the process's Leptonica via
//! `dlsym(RTLD_DEFAULT, ...)`. If not found (Leptonica not loaded) the call returns an error.
//! Windows has no `Pix*` support (use raw `TessBaseAPISetImage`).
//!
//! Tesseract `TessBaseAPI::SetImage(Pix*)` conversions: color palette -> `pixRemoveColormap`
//! (REMOVE_CMAP_BASED_ON_SRC), 2/4/16 bpp -> `pixConvertTo8`, 32 bpp + spp 4 + PNG source -> alpha
//! blended onto white (`pixRemoveAlpha`), otherwise alpha is ignored; at 1 bpp bit 1 = black.
use std::ffi::{c_char, c_int, c_void};
use tesseroxide::Pix as TPix;

/// Leptonica `struct Pix` (opaque).
#[repr(C)]
pub struct Pix {
    _private: [u8; 0],
}

#[cfg(unix)]
unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

#[cfg(target_os = "macos")]
const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;
#[cfg(all(unix, not(target_os = "macos")))]
const RTLD_DEFAULT: *mut c_void = std::ptr::null_mut();

#[cfg(unix)]
fn sym(name: &std::ffi::CStr) -> Option<*mut c_void> {
    let p = unsafe { dlsym(RTLD_DEFAULT, name.as_ptr()) };
    if p.is_null() { None } else { Some(p) }
}
#[cfg(not(unix))]
fn sym(_name: &std::ffi::CStr) -> Option<*mut c_void> { None }

type GetI = unsafe extern "C" fn(*const Pix) -> c_int;
type GetData = unsafe extern "C" fn(*const Pix) -> *mut u32;
type GetPtr = unsafe extern "C" fn(*const Pix) -> *mut c_void;
type Conv = unsafe extern "C" fn(*const Pix, c_int) -> *mut Pix;
type Destroy = unsafe extern "C" fn(*mut *mut Pix);

struct Lept {
    width: GetI,
    height: GetI,
    depth: GetI,
    spp: GetI,
    wpl: GetI,
    xres: GetI,
    input_format: GetI,
    data: GetData,
    colormap: GetPtr,
    remove_cmap: Conv,
    to8: Conv,
    destroy: Destroy,
}

fn lept() -> Result<Lept, String> {
    macro_rules! f {
        ($n:literal, $t:ty) => {
            match sym(unsafe { std::ffi::CStr::from_bytes_with_nul_unchecked(concat!($n, "\0").as_bytes()) }) {
                // SAFETY: the signature Leptonica exports under this name matches the type alias.
                Some(p) => unsafe { std::mem::transmute::<*mut c_void, $t>(p) },
                None => return Err(format!("Leptonica function {} not found in process", $n)),
            }
        };
    }
    Ok(Lept {
        width: f!("pixGetWidth", GetI),
        height: f!("pixGetHeight", GetI),
        depth: f!("pixGetDepth", GetI),
        spp: f!("pixGetSpp", GetI),
        wpl: f!("pixGetWpl", GetI),
        xres: f!("pixGetXRes", GetI),
        input_format: f!("pixGetInputFormat", GetI),
        data: f!("pixGetData", GetData),
        colormap: f!("pixGetColormap", GetPtr),
        remove_cmap: f!("pixRemoveColormap", Conv),
        to8: f!("pixConvertTo8", Conv),
        destroy: f!("pixDestroy", Destroy),
    })
}

/// Leptonica IFF_PNG
const IFF_PNG: c_int = 3;
/// REMOVE_CMAP_BASED_ON_SRC
const REMOVE_CMAP_BASED_ON_SRC: c_int = 4;

/// `Pix*` -> tesseroxide Pix (+ x resolution). On a 1 bpp Pix (even palettized) Tesseract uses the raw
/// bits (`ImageThresholder::SetImage` does not remove the palette, the binary image is not thresholded): the
/// palette is ignored, bit 1 = black; [`is_binary`] reports this.
///
/// # Safety
/// `pix` must be a valid Leptonica Pix pointer.
pub unsafe fn pix_to_tesseroxide(pix: *const Pix) -> Result<(TPix, i32), String> {
    if pix.is_null() {
        return Err("null Pix".into());
    }
    let l = lept()?;
    unsafe {
        let mut owned: *mut Pix = std::ptr::null_mut();
        let mut cur = pix;
        if (l.depth)(cur) != 1 && !(l.colormap)(cur).is_null() {
            owned = (l.remove_cmap)(cur, REMOVE_CMAP_BASED_ON_SRC);
            if owned.is_null() {
                return Err("pixRemoveColormap failed".into());
            }
            cur = owned;
        }
        let d = (l.depth)(cur);
        if d == 2 || d == 4 || d == 16 {
            let p8 = (l.to8)(cur, 0);
            if !owned.is_null() {
                (l.destroy)(&mut owned);
            }
            if p8.is_null() {
                return Err("pixConvertTo8 failed".into());
            }
            owned = p8;
            cur = owned;
        }
        let r = convert(&l, cur, pix);
        if !owned.is_null() {
            (l.destroy)(&mut owned);
        }
        r
    }
}

/// Is the Pix 1 bpp (Tesseract `pix_channels_ == 0`: raw bits without thresholding).
///
/// # Safety
/// `pix` must be a valid Leptonica Pix pointer.
pub unsafe fn is_binary(pix: *const Pix) -> bool {
    if pix.is_null() {
        return false;
    }
    lept().is_ok_and(|l| unsafe { (l.depth)(pix) } == 1)
}

unsafe fn convert(l: &Lept, cur: *const Pix, orig: *const Pix) -> Result<(TPix, i32), String> {
    unsafe {
        let (w, h, d) = ((l.width)(cur), (l.height)(cur), (l.depth)(cur));
        if w <= 0 || h <= 0 {
            return Err(format!("empty Pix ({w}x{h})"));
        }
        let (w, h) = (w as usize, h as usize);
        let wpl = (l.wpl)(cur) as usize;
        let data = (l.data)(cur);
        if data.is_null() {
            return Err("Pix has no data".into());
        }
        let words = std::slice::from_raw_parts(data, wpl * h);
        let res = (l.xres)(orig);
        let pix = match d {
            1 => {
                let mut g = vec![0u8; w * h];
                for y in 0..h {
                    let line = &words[y * wpl..];
                    for x in 0..w {
                        let bit = (line[x / 32] >> (31 - x % 32)) & 1;
                        g[y * w + x] = if bit == 1 { 0 } else { 255 };
                    }
                }
                TPix::Gray(tesseroxide::Gray { w, h, data: g })
            }
            8 => {
                let mut g = vec![0u8; w * h];
                for y in 0..h {
                    let line = &words[y * wpl..];
                    for x in 0..w {
                        g[y * w + x] = (line[x / 4] >> (24 - 8 * (x % 4))) as u8;
                    }
                }
                TPix::Gray(tesseroxide::Gray { w, h, data: g })
            }
            32 => {
                let blend = (l.spp)(orig) == 4 && (l.input_format)(orig) == IFF_PNG;
                let mut rgba = Vec::with_capacity(w * h * 4);
                for y in 0..h {
                    for &px in &words[y * wpl..y * wpl + w] {
                        let a = if blend { px as u8 } else { 255 };
                        rgba.extend_from_slice(&[(px >> 24) as u8, (px >> 16) as u8, (px >> 8) as u8, a]);
                    }
                }
                TPix::from_rgba(w, h, &rgba).map_err(|e| e.to_string())?
            }
            _ => return Err(format!("unsupported Pix depth {d}")),
        };
        Ok((pix, res))
    }
}
