// Derived from Tesseract OCR 5.5.3, with its 5.5.4 changes (https://github.com/tesseract-ocr/tesseract),
// Apache License, Version 2.0: src/api/baseapi.cpp, src/ccmain/thresholder.cpp
//   (C) Copyright 2006, Google Inc.
//   (C) Copyright 2008, Google Inc.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 1.

//! Leptonica `Pix*` bridge (`TessBaseAPISetImage2`, `TessBaseAPIProcessPage`).
//!
//! libtesseroxide_c does NOT LINK against Leptonica: a program that takes `Pix*` already links Leptonica, so the
//! accessors (`pixGetWidth`, `pixGetData`, ...) are found at run time in the process's Leptonica via
//! `dlsym(RTLD_DEFAULT, ...)`; when Leptonica was loaded with `RTLD_LOCAL` (not visible that way: .NET, Python
//! ctypes on Linux), among the loaded objects (`dl_iterate_phdr` / dyld image list + `RTLD_NOLOAD`). If not
//! found (Leptonica not loaded) the call returns an error.
//! Windows has no `Pix*` support (use raw `TessBaseAPISetImage`).
//!
//! Tesseract `TessBaseAPI::SetImage(Pix*)` conversions: color palette -> `pixRemoveColormap`
//! (REMOVE_CMAP_BASED_ON_SRC), 2/4/16 bpp -> `pixConvertTo8`, 32 bpp + spp 4 + PNG source -> alpha
//! blended onto white (`pixRemoveAlpha`), otherwise alpha is ignored; at 1 bpp bit 1 = black.
#[cfg(unix)]
use std::ffi::c_char;
use std::ffi::{c_int, c_void};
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
    if !p.is_null() {
        return Some(p);
    }
    // Leptonica loaded with RTLD_LOCAL (e.g. .NET and Python ctypes on Linux) is not visible through
    // RTLD_DEFAULT: look it up among the objects already loaded in the process.
    let h = local_leptonica()?;
    let p = unsafe { dlsym(h as *mut c_void, name.as_ptr()) };
    if p.is_null() { None } else { Some(p) }
}

/// Handle of an already loaded object that exports `pixGetWidth` (found once; `RTLD_NOLOAD`, nothing is
/// loaded by this lookup).
#[cfg(unix)]
fn local_leptonica() -> Option<usize> {
    static H: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    *H.get_or_init(|| {
        unsafe extern "C" {
            fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
            fn dlclose(handle: *mut c_void) -> c_int;
        }
        #[cfg(target_os = "macos")]
        const RTLD_NOLOAD: c_int = 0x10;
        #[cfg(not(target_os = "macos"))]
        const RTLD_NOLOAD: c_int = 0x4;
        const RTLD_LAZY: c_int = 0x1;
        for path in loaded_objects() {
            let h = unsafe { dlopen(path.as_ptr(), RTLD_LAZY | RTLD_NOLOAD) };
            if h.is_null() {
                continue;
            }
            if !unsafe { dlsym(h, c"pixGetWidth".as_ptr()) }.is_null() {
                return Some(h as usize); // kept open: the object is in use by the caller anyway
            }
            unsafe { dlclose(h) };
        }
        None
    })
}

/// Paths of the shared objects loaded in the process.
#[cfg(all(unix, target_os = "macos"))]
fn loaded_objects() -> Vec<std::ffi::CString> {
    unsafe extern "C" {
        fn _dyld_image_count() -> u32;
        fn _dyld_get_image_name(index: u32) -> *const c_char;
    }
    let n = unsafe { _dyld_image_count() };
    (0..n)
        .filter_map(|i| {
            let p = unsafe { _dyld_get_image_name(i) };
            (!p.is_null()).then(|| unsafe { std::ffi::CStr::from_ptr(p) }.to_owned())
        })
        .collect()
}

/// Paths of the shared objects loaded in the process.
#[cfg(all(unix, not(target_os = "macos")))]
fn loaded_objects() -> Vec<std::ffi::CString> {
    /// The leading fields of `struct dl_phdr_info` (the rest is not read).
    #[repr(C)]
    struct DlPhdrInfo {
        addr: usize,
        name: *const c_char,
    }
    unsafe extern "C" fn cb(info: *mut DlPhdrInfo, _size: usize, data: *mut c_void) -> c_int {
        let out = unsafe { &mut *(data as *mut Vec<std::ffi::CString>) };
        let name = unsafe { (*info).name };
        if !name.is_null() {
            let s = unsafe { std::ffi::CStr::from_ptr(name) };
            if !s.is_empty() {
                out.push(s.to_owned());
            }
        }
        0
    }
    unsafe extern "C" {
        fn dl_iterate_phdr(
            callback: unsafe extern "C" fn(*mut DlPhdrInfo, usize, *mut c_void) -> c_int,
            data: *mut c_void,
        ) -> c_int;
    }
    let mut v: Vec<std::ffi::CString> = Vec::new();
    unsafe { dl_iterate_phdr(cb, &mut v as *mut _ as *mut c_void) };
    v
}
#[cfg(not(unix))]
fn sym(_name: &std::ffi::CStr) -> Option<*mut c_void> {
    None
}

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
            match sym(unsafe {
                std::ffi::CStr::from_bytes_with_nul_unchecked(concat!($n, "\0").as_bytes())
            }) {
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
                        rgba.extend_from_slice(&[
                            (px >> 24) as u8,
                            (px >> 16) as u8,
                            (px >> 8) as u8,
                            a,
                        ]);
                    }
                }
                TPix::from_rgba(w, h, &rgba).map_err(|e| e.to_string())?
            }
            _ => return Err(format!("unsupported Pix depth {d}")),
        };
        Ok((pix, res))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Leptonica loaded with `RTLD_LOCAL` (as .NET or ctypes load it on Linux) is invisible to
    /// `dlsym(RTLD_DEFAULT)` but is still found. Skipped when no Leptonica shared library is installed.
    #[test]
    fn finds_leptonica_loaded_locally() {
        unsafe extern "C" {
            fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        }
        const RTLD_NOW: c_int = 0x2;
        // RTLD_LOCAL is 0 on Linux and 0x4 on macOS (where RTLD_GLOBAL is the default)
        let local: c_int = if cfg!(target_os = "macos") { 0x4 } else { 0 };
        let names = [
            c"libleptonica.so.6",
            c"liblept.so.5",
            c"/usr/local/lib/libleptonica.so.6",
            c"/opt/homebrew/lib/libleptonica.6.dylib",
            c"/usr/local/lib/libleptonica.6.dylib",
        ];
        let Some(h) = names
            .iter()
            .map(|n| unsafe { dlopen(n.as_ptr(), RTLD_NOW | local) })
            .find(|h| !h.is_null())
        else {
            eprintln!("no Leptonica shared library found; skipped");
            return;
        };
        let want = unsafe { dlsym(h, c"pixGetWidth".as_ptr()) };
        assert!(!want.is_null());
        // the test binary does not link Leptonica: only the fallback can find it
        assert!(unsafe { dlsym(RTLD_DEFAULT, c"pixGetWidth".as_ptr()) }.is_null());
        assert_eq!(sym(c"pixGetWidth"), Some(want));
        // a Pix made by that Leptonica converts
        type Read = unsafe extern "C" fn(*const c_char) -> *mut Pix;
        // SAFETY: Leptonica's `PIX *pixRead(const char *filename)`.
        let read =
            unsafe { std::mem::transmute::<*mut c_void, Read>(dlsym(h, c"pixRead".as_ptr())) };
        let path = std::ffi::CString::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../tests/data/eng000.png"
        ))
        .unwrap();
        let mut pix = unsafe { read(path.as_ptr()) };
        assert!(!pix.is_null());
        let (p, _) = unsafe { pix_to_tesseroxide(pix) }.unwrap();
        let l = lept().unwrap();
        assert_eq!((p.w() as c_int, p.h() as c_int), unsafe {
            ((l.width)(pix), (l.height)(pix))
        });
        unsafe { (l.destroy)(&mut pix) };
    }
}
