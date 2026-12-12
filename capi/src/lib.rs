// Derived from Tesseract OCR 5.5.3, with its 5.5.4 changes (https://github.com/tesseract-ocr/tesseract),
// Apache License, Version 2.0: include/tesseract/capi.h, src/api/capi.cpp
//   (C) Copyright 2012, Google Inc.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 1.

//! libtesseroxide_c — a C ABI subset source-compatible with Tesseract 5.5 `capi.h`.
//!
//! Identical function names and signatures: a program using the Tesseract C API links against
//! `-ltesseroxide_c` instead of `-ltesseract`, compiling and linking without source changes. Header: `include/tesseract/capi.h`
//! (generated from this file with cbindgen; see `cbindgen.toml`, `README.md`).
//!
//! Memory rules are identical to Tesseract: `char*` returns with `TessDeleteText`, `char**` returns with
//! `TessDeleteTextArray`, `int*` returns with `TessDeleteIntArray`; `const char*` returns are not freed by the
//! caller. They are valid at least as long as in Tesseract: until `TessBaseAPIDelete`, also after the
//! iterator they came from is deleted. Exceptions: the input name is valid until it changes, a renderer's
//! title until it changes or the renderer is deleted, and the texts that are static in Tesseract (global
//! parameters, renderer extensions) are never freed.
//!
//! On the C side enums are an `int` typedef + constants (e.g. `typedef int TessPageSegMode; #define PSM_AUTO 3`):
//! this is compatible with C sources and invalid values do not cause undefined behaviour in Rust.
#![allow(non_camel_case_types, non_snake_case, clippy::missing_safety_doc)]

pub mod lept;

use std::collections::BTreeSet;
use std::ffi::{CStr, CString, c_char, c_double, c_float, c_int, c_void};
use std::sync::{Arc, Mutex, PoisonError};
use tesseroxide::compat::adapter::{OutputFormat, Params};
use tesseroxide::compat::{self, DocumentWriter, TessApi};
use tesseroxide::params::{self, Value};
use tesseroxide::result::Page;
use tesseroxide::result::iter::{Level, ResultIter};

pub use lept::Pix;

/// Tesseract `BOOL` (`#define BOOL int` in the header).
pub type BOOL = c_int;
pub const TRUE: BOOL = 1;
pub const FALSE: BOOL = 0;

pub type TessOcrEngineMode = c_int;
pub const OEM_TESSERACT_ONLY: TessOcrEngineMode = 0;
pub const OEM_LSTM_ONLY: TessOcrEngineMode = 1;
pub const OEM_TESSERACT_LSTM_COMBINED: TessOcrEngineMode = 2;
pub const OEM_DEFAULT: TessOcrEngineMode = 3;

pub type TessPageSegMode = c_int;
pub const PSM_OSD_ONLY: TessPageSegMode = 0;
pub const PSM_AUTO_OSD: TessPageSegMode = 1;
pub const PSM_AUTO_ONLY: TessPageSegMode = 2;
pub const PSM_AUTO: TessPageSegMode = 3;
pub const PSM_SINGLE_COLUMN: TessPageSegMode = 4;
pub const PSM_SINGLE_BLOCK_VERT_TEXT: TessPageSegMode = 5;
pub const PSM_SINGLE_BLOCK: TessPageSegMode = 6;
pub const PSM_SINGLE_LINE: TessPageSegMode = 7;
pub const PSM_SINGLE_WORD: TessPageSegMode = 8;
pub const PSM_CIRCLE_WORD: TessPageSegMode = 9;
pub const PSM_SINGLE_CHAR: TessPageSegMode = 10;
pub const PSM_SPARSE_TEXT: TessPageSegMode = 11;
pub const PSM_SPARSE_TEXT_OSD: TessPageSegMode = 12;
pub const PSM_RAW_LINE: TessPageSegMode = 13;
pub const PSM_COUNT: TessPageSegMode = 14;

pub type TessPageIteratorLevel = c_int;
pub const RIL_BLOCK: TessPageIteratorLevel = 0;
pub const RIL_PARA: TessPageIteratorLevel = 1;
pub const RIL_TEXTLINE: TessPageIteratorLevel = 2;
pub const RIL_WORD: TessPageIteratorLevel = 3;
pub const RIL_SYMBOL: TessPageIteratorLevel = 4;

pub type TessPolyBlockType = c_int;
pub const PT_UNKNOWN: TessPolyBlockType = 0;
pub const PT_FLOWING_TEXT: TessPolyBlockType = 1;
pub const PT_HEADING_TEXT: TessPolyBlockType = 2;
pub const PT_PULLOUT_TEXT: TessPolyBlockType = 3;
pub const PT_EQUATION: TessPolyBlockType = 4;
pub const PT_INLINE_EQUATION: TessPolyBlockType = 5;
pub const PT_TABLE: TessPolyBlockType = 6;
pub const PT_VERTICAL_TEXT: TessPolyBlockType = 7;
pub const PT_CAPTION_TEXT: TessPolyBlockType = 8;
pub const PT_FLOWING_IMAGE: TessPolyBlockType = 9;
pub const PT_HEADING_IMAGE: TessPolyBlockType = 10;
pub const PT_PULLOUT_IMAGE: TessPolyBlockType = 11;
pub const PT_HORZ_LINE: TessPolyBlockType = 12;
pub const PT_VERT_LINE: TessPolyBlockType = 13;
pub const PT_NOISE: TessPolyBlockType = 14;
pub const PT_COUNT: TessPolyBlockType = 15;

pub type TessOrientation = c_int;
pub const ORIENTATION_PAGE_UP: TessOrientation = 0;
pub const ORIENTATION_PAGE_RIGHT: TessOrientation = 1;
pub const ORIENTATION_PAGE_DOWN: TessOrientation = 2;
pub const ORIENTATION_PAGE_LEFT: TessOrientation = 3;

pub type TessParagraphJustification = c_int;
pub const JUSTIFICATION_UNKNOWN: TessParagraphJustification = 0;
pub const JUSTIFICATION_LEFT: TessParagraphJustification = 1;
pub const JUSTIFICATION_CENTER: TessParagraphJustification = 2;
pub const JUSTIFICATION_RIGHT: TessParagraphJustification = 3;

pub type TessWritingDirection = c_int;
pub const WRITING_DIRECTION_LEFT_TO_RIGHT: TessWritingDirection = 0;
pub const WRITING_DIRECTION_RIGHT_TO_LEFT: TessWritingDirection = 1;
pub const WRITING_DIRECTION_TOP_TO_BOTTOM: TessWritingDirection = 2;

pub type TessTextlineOrder = c_int;
pub const TEXTLINE_ORDER_LEFT_TO_RIGHT: TessTextlineOrder = 0;
pub const TEXTLINE_ORDER_RIGHT_TO_LEFT: TessTextlineOrder = 1;
pub const TEXTLINE_ORDER_TOP_TO_BOTTOM: TessTextlineOrder = 2;

/// C `FILE` (stdio.h; not redefined in the header).
#[repr(C)]
pub struct FILE {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn fputs(s: *const c_char, stream: *mut FILE) -> c_int;
}

/// Writes to the C library's `stderr` stream (Tesseract writes its messages with `fprintf(stderr, ...)`):
/// a program that redirects or buffers that stream (`freopen`, `setbuf`) sees tesseroxide's messages the
/// same way. Installed as the compat layer's stderr writer by [`TessBaseAPICreate`].
#[cfg(unix)]
fn c_stderr_write(b: &[u8]) {
    unsafe extern "C" {
        #[cfg_attr(
            any(target_os = "macos", target_os = "ios", target_os = "freebsd"),
            link_name = "__stderrp"
        )]
        static stderr: *mut FILE;
        fn fwrite(ptr: *const c_void, size: usize, nitems: usize, stream: *mut FILE) -> usize;
    }
    // SAFETY: `stderr` is the C library's standard error stream; fwrite copies `b`.
    unsafe { fwrite(b.as_ptr() as *const c_void, 1, b.len(), stderr) };
}

#[cfg(not(unix))]
fn c_stderr_write(b: &[u8]) {
    use std::io::Write;
    let _ = std::io::stderr().lock().write_all(b);
}

/// `eprintln!` through [`c_stderr_write`].
fn c_eprintln(msg: &str) {
    let mut s = String::with_capacity(msg.len() + 1);
    s.push_str(msg);
    s.push('\n');
    c_stderr_write(s.as_bytes());
}

pub type TessCancelFunc =
    Option<unsafe extern "C" fn(cancel_this: *mut c_void, words: c_int) -> bool>;
pub type TessProgressFunc = Option<
    unsafe extern "C" fn(
        ths: *mut ETEXT_DESC,
        left: c_int,
        right: c_int,
        top: c_int,
        bottom: c_int,
    ) -> bool,
>;

// ============================================================ objects

/// `TessBaseAPI` (opaque).
pub struct TessBaseAPI {
    api: TessApi,
    /// Owner of `const char*` returns, also of the iterators'
    strings: Arc<Strings>,
    /// `GetInputName` return. Usually another one for every page, so it is not added to `strings`; Tesseract
    /// frees it too when the name changes.
    input_name: Mutex<CString>,
}

/// `TessResultIterator` and `TessPageIterator` are the same object (in C++ ResultIterator : PageIterator).
/// `tesseroxide::result::iter::ResultIter` (port of Tesseract Page/LTR/ResultIterator) + the page it owns.
pub struct TessResultIterator {
    // field order matters: `it` references `page` and is dropped before it
    it: ResultIter<'static>,
    page: Arc<Page>,
    /// the API object's: in Tesseract the returned `const char*` texts belong to it and outlive the iterator
    strings: Arc<Strings>,
}
/// Bkz. [`TessResultIterator`].
pub type TessPageIterator = TessResultIterator;

/// `TessChoiceIterator`
pub struct TessChoiceIterator {
    choices: Vec<(String, f32)>,
    pos: usize,
    strings: Arc<Strings>,
}

/// `TessMutableIterator` (unsupported; type only).
pub struct TessMutableIterator {
    _private: [u8; 0],
}

/// `ETEXT_DESC` progress/cancel monitor (accepted; progress becomes 100 at the end of recognition).
pub struct ETEXT_DESC {
    cancel: TessCancelFunc,
    cancel_this: *mut c_void,
    progress_fn: TessProgressFunc,
    progress: c_int,
    deadline_ms: c_int,
}

/// `TessResultRenderer`: output documents chained via Insert.
pub struct TessResultRenderer {
    doc: DocumentWriter,
    next: *mut TessResultRenderer,
    params: Params,
    ext: &'static str,
    title: CString,
}

// ============================================================ helpers

unsafe fn cstr<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        None
    } else {
        unsafe { CStr::from_ptr(p) }.to_str().ok()
    }
}

/// Copies `v` to a `malloc` block for the caller. The `TessDelete*` functions get only the pointer back, and
/// the caller may have changed the contents (cut the text short, overwritten the terminator), so the size
/// that Rust's deallocation needs could not be found.
fn c_alloc<T: Copy>(v: &[T]) -> *mut T {
    unsafe extern "C" {
        fn malloc(size: usize) -> *mut c_void;
    }
    // SAFETY: the block has the size of `v` and is aligned for every basic C type.
    unsafe {
        let p = malloc(std::mem::size_of_val(v)) as *mut T;
        if !p.is_null() {
            std::ptr::copy_nonoverlapping(v.as_ptr(), p, v.len());
        }
        p
    }
}

/// Frees a [`c_alloc`] block (NULL: nothing).
unsafe fn c_free<T>(p: *const T) {
    unsafe extern "C" {
        fn free(p: *mut c_void);
    }
    unsafe { free(p as *mut c_void) };
}

fn to_c(s: String) -> *mut c_char {
    let mut v = s.into_bytes();
    // embedded NUL: truncate
    if let Some(n) = v.iter().position(|&b| b == 0) {
        v.truncate(n);
    }
    v.push(0);
    c_alloc(&v) as *mut c_char
}

fn to_c_array(v: Vec<String>) -> *mut *mut c_char {
    let mut ptrs: Vec<*mut c_char> = v.into_iter().map(to_c).collect();
    ptrs.push(std::ptr::null_mut());
    c_alloc(&ptrs)
}

fn c_string(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

/// Sets `kept` to `s`. An unchanged text is not replaced, so pointers to it stay valid.
fn update(kept: &mut CString, s: &str) {
    let c = c_string(s);
    if *kept != c {
        *kept = c;
    }
}

/// Owner of `const char*` returns. Texts are only added, so a pointer is valid as long as the set, whatever
/// is asked for later. Equal texts share one entry, so the set does not grow with the number of calls but
/// with the distinct texts: characters, scripts and languages of the models, data directories, and the
/// values of variables that the program reads back. `Arc` and not `CString`: the set moves its entries when it
/// grows, and moving a `Box` ends the validity of the pointers made from it.
#[derive(Default)]
struct Strings(Mutex<BTreeSet<Arc<CStr>>>);

/// What Tesseract keeps in static storage: these pointers outlive the API object and the renderer.
static STATIC_STRINGS: Strings = Strings(Mutex::new(BTreeSet::new()));

impl Strings {
    fn keep(&self, s: &str) -> *const c_char {
        let c = c_string(s);
        let mut set = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(kept) = set.get(c.as_c_str()) {
            return kept.as_ptr();
        }
        let kept: Arc<CStr> = c.into();
        let p = kept.as_ptr();
        set.insert(kept);
        p
    }
}

unsafe fn api<'a>(h: *mut TessBaseAPI) -> Option<&'a mut TessBaseAPI> {
    unsafe { h.as_mut() }
}
unsafe fn capi<'a>(h: *const TessBaseAPI) -> Option<&'a TessBaseAPI> {
    unsafe { h.as_ref() }
}

/// Catches panics at the C boundary.
fn guard<T>(default: T, f: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|p| {
        let m = p
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| p.downcast_ref::<String>().cloned());
        c_eprintln(&format!(
            "tesseroxide: internal error: {}",
            m.unwrap_or_default()
        ));
        default
    })
}

unsafe fn c_strings(p: *mut *mut c_char, n: c_int) -> Vec<String> {
    let mut v = vec![];
    if p.is_null() || n <= 0 {
        return v;
    }
    for i in 0..n as usize {
        if let Some(s) = unsafe { cstr(*p.add(i)) } {
            v.push(s.to_string());
        }
    }
    v
}

// ============================================================ general

/// Version string: `5.5.4+tesseroxide.<version>`.
#[unsafe(no_mangle)]
pub extern "C" fn TessVersion() -> *const c_char {
    static V: std::sync::OnceLock<CString> = std::sync::OnceLock::new();
    V.get_or_init(|| CString::new(compat::version_string()).unwrap())
        .as_ptr()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessDeleteText(text: *const c_char) {
    unsafe { c_free(text) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessDeleteTextArray(arr: *mut *mut c_char) {
    if arr.is_null() {
        return;
    }
    unsafe {
        let mut p = arr;
        while !(*p).is_null() {
            c_free(*p);
            p = p.add(1);
        }
        c_free(arr);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessDeleteIntArray(arr: *const c_int) {
    unsafe { c_free(arr) };
}

// ============================================================ renderer'lar

fn renderer(fmt: OutputFormat, outputbase: *const c_char) -> *mut TessResultRenderer {
    let base = unsafe { cstr(outputbase) }.unwrap_or("stdout");
    let doc = DocumentWriter::new(fmt, base);
    Box::into_raw(Box::new(TessResultRenderer {
        doc,
        next: std::ptr::null_mut(),
        params: Params::new(),
        ext: fmt.extension(),
        title: CString::default(),
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessTextRendererCreate(
    outputbase: *const c_char,
) -> *mut TessResultRenderer {
    renderer(OutputFormat::Txt, outputbase)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessHOcrRendererCreate(
    outputbase: *const c_char,
) -> *mut TessResultRenderer {
    renderer(OutputFormat::Hocr, outputbase)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessHOcrRendererCreate2(
    outputbase: *const c_char,
    font_info: BOOL,
) -> *mut TessResultRenderer {
    let r = renderer(OutputFormat::Hocr, outputbase);
    unsafe {
        (*r).params
            .set("hocr_font_info", if font_info != 0 { "1" } else { "0" })
    };
    r
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessAltoRendererCreate(
    outputbase: *const c_char,
) -> *mut TessResultRenderer {
    renderer(OutputFormat::Alto, outputbase)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessPAGERendererCreate(
    outputbase: *const c_char,
) -> *mut TessResultRenderer {
    renderer(OutputFormat::PageXml, outputbase)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessTsvRendererCreate(
    outputbase: *const c_char,
) -> *mut TessResultRenderer {
    renderer(OutputFormat::Tsv, outputbase)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessPDFRendererCreate(
    outputbase: *const c_char,
    _datadir: *const c_char,
    textonly: BOOL,
) -> *mut TessResultRenderer {
    let r = renderer(OutputFormat::Pdf, outputbase);
    unsafe {
        (*r).params
            .set("textonly_pdf", if textonly != 0 { "1" } else { "0" })
    };
    r
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessUnlvRendererCreate(
    outputbase: *const c_char,
) -> *mut TessResultRenderer {
    renderer(OutputFormat::Unlv, outputbase)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBoxTextRendererCreate(
    outputbase: *const c_char,
) -> *mut TessResultRenderer {
    renderer(OutputFormat::Box, outputbase)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessLSTMBoxRendererCreate(
    outputbase: *const c_char,
) -> *mut TessResultRenderer {
    renderer(OutputFormat::LstmBox, outputbase)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessWordStrBoxRendererCreate(
    outputbase: *const c_char,
) -> *mut TessResultRenderer {
    renderer(OutputFormat::WordStrBox, outputbase)
}

/// Deletes the chain (including the ones that follow).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessDeleteResultRenderer(renderer: *mut TessResultRenderer) {
    let mut r = renderer;
    while !r.is_null() {
        let b = unsafe { Box::from_raw(r) };
        r = b.next;
    }
}

/// `next` is appended to the end of the chain; ownership passes to the chain.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultRendererInsert(
    renderer: *mut TessResultRenderer,
    next: *mut TessResultRenderer,
) {
    if renderer.is_null() || next.is_null() {
        return;
    }
    let mut r = renderer;
    unsafe {
        while !(*r).next.is_null() {
            r = (*r).next;
        }
        (*r).next = next;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultRendererNext(
    renderer: *mut TessResultRenderer,
) -> *mut TessResultRenderer {
    unsafe { renderer.as_ref() }.map_or(std::ptr::null_mut(), |r| r.next)
}

unsafe fn chain<'a>(r: *mut TessResultRenderer) -> Vec<&'a mut TessResultRenderer> {
    let mut v = vec![];
    let mut p = r;
    while let Some(x) = unsafe { p.as_mut() } {
        p = x.next;
        v.push(x);
    }
    v
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultRendererBeginDocument(
    renderer: *mut TessResultRenderer,
    title: *const c_char,
) -> BOOL {
    let t = unsafe { cstr(title) }.unwrap_or("");
    for r in unsafe { chain(renderer) } {
        r.doc.begin(t);
        // `t` may be the title of a renderer of this chain, which `update` then leaves in place
        update(&mut r.title, t);
    }
    if renderer.is_null() { FALSE } else { TRUE }
}

/// Adds the API's last result (recognizes it if not recognized yet).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultRendererAddImage(
    renderer: *mut TessResultRenderer,
    api: *mut TessBaseAPI,
) -> BOOL {
    let Some(a) = (unsafe { self::api(api) }) else {
        return FALSE;
    };
    if renderer.is_null() {
        return FALSE;
    }
    guard(FALSE, || {
        if let Err(e) = a.api.recognize() {
            a.api.log(&format!("Error: {}", compat::err_msg(&e)));
            return FALSE;
        }
        let mut ok = TRUE;
        for r in unsafe { chain(renderer) } {
            if !r.doc.is_begun() {
                r.doc.begin("");
            }
            merge_params(&mut r.params, a.api.params());
            if !r.doc.add_page(&a.api, &r.params) {
                ok = FALSE;
            }
        }
        ok
    })
}

/// Renderer chain given to `ProcessPages`: once the first image of a document is read, pages stream.
struct CapiChain<'a>(Vec<&'a mut TessResultRenderer>);

impl compat::PageSink for CapiChain<'_> {
    fn begin_document(&mut self, api: &mut TessApi) -> bool {
        let title = api.get_variable("document_title").unwrap_or_default();
        let dd = api.datapath().map(str::to_string);
        let mut ok = true;
        for r in self.0.iter_mut() {
            merge_params(&mut r.params, api.params());
            update(&mut r.title, &title);
            ok &= r.doc.begin_with(&title, &r.params, dd.as_deref());
        }
        ok
    }
    fn add_image(&mut self, api: &mut TessApi) -> bool {
        let mut ok = true;
        for r in self.0.iter_mut() {
            merge_params(&mut r.params, api.params());
            ok &= r.doc.add_page(api, &r.params);
        }
        ok
    }
    fn end_document(&mut self, _api: &mut TessApi) -> bool {
        let mut ok = true;
        for r in self.0.iter_mut() {
            ok &= r.doc.end(&r.params);
        }
        ok
    }
}

/// API parameters are taken while preserving the renderer's own settings (hocr_font_info, textonly_pdf).
fn merge_params(dst: &mut Params, src: &Params) {
    let keep: Vec<(&str, Option<String>)> = ["hocr_font_info", "textonly_pdf"]
        .iter()
        .map(|k| (*k, dst.get_as_string(k)))
        .collect();
    *dst = src.clone();
    for (k, v) in keep {
        if let Some(v) = v {
            dst.set(k, &v);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultRendererEndDocument(renderer: *mut TessResultRenderer) -> BOOL {
    let mut ok = if renderer.is_null() { FALSE } else { TRUE };
    for r in unsafe { chain(renderer) } {
        if !r.doc.end(&r.params) {
            ok = FALSE;
        }
    }
    ok
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultRendererExtention(
    renderer: *mut TessResultRenderer,
) -> *const c_char {
    unsafe { renderer.as_ref() }.map_or(std::ptr::null(), |r| STATIC_STRINGS.keep(r.ext))
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultRendererTitle(
    renderer: *mut TessResultRenderer,
) -> *const c_char {
    unsafe { renderer.as_ref() }.map_or(std::ptr::null(), |r| r.title.as_ptr())
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultRendererImageNum(renderer: *mut TessResultRenderer) -> c_int {
    unsafe { renderer.as_ref() }.map_or(0, |r| r.doc.image_count() as c_int)
}

// ============================================================ TessBaseAPI

#[unsafe(no_mangle)]
pub extern "C" fn TessBaseAPICreate() -> *mut TessBaseAPI {
    compat::set_stderr_writer(c_stderr_write);
    Box::into_raw(Box::new(TessBaseAPI {
        api: TessApi::new(),
        strings: Arc::default(),
        input_name: Mutex::default(),
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIDelete(handle: *mut TessBaseAPI) {
    if !handle.is_null() {
        drop(unsafe { Box::from_raw(handle) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPISetInputName(handle: *mut TessBaseAPI, name: *const c_char) {
    if let Some(a) = unsafe { api(handle) } {
        a.api.set_input_name(unsafe { cstr(name) }.unwrap_or(""));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetInputName(handle: *mut TessBaseAPI) -> *const c_char {
    unsafe { capi(handle) }.map_or(std::ptr::null(), |a| {
        let mut kept = a.input_name.lock().unwrap_or_else(PoisonError::into_inner);
        update(&mut kept, a.api.input_name());
        kept.as_ptr()
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetSourceYResolution(handle: *mut TessBaseAPI) -> c_int {
    unsafe { capi(handle) }
        .and_then(|a| a.api.page().map(|p| p.dpi))
        .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetDatapath(handle: *mut TessBaseAPI) -> *const c_char {
    unsafe { capi(handle) }.map_or(std::ptr::null(), |a| match a.api.datapath() {
        Some(d) => a.strings.keep(d),
        None => std::ptr::null(),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPISetOutputName(handle: *mut TessBaseAPI, name: *const c_char) {
    if let Some(a) = unsafe { api(handle) } {
        a.api.set_output_name(unsafe { cstr(name) }.unwrap_or(""));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPISetVariable(
    handle: *mut TessBaseAPI,
    name: *const c_char,
    value: *const c_char,
) -> BOOL {
    let (Some(a), Some(n)) = (unsafe { api(handle) }, unsafe { cstr(name) }) else {
        return FALSE;
    };
    a.api.set_variable(n, unsafe { cstr(value) }.unwrap_or("")) as BOOL
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPISetDebugVariable(
    handle: *mut TessBaseAPI,
    name: *const c_char,
    value: *const c_char,
) -> BOOL {
    unsafe { TessBaseAPISetVariable(handle, name, value) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetIntVariable(
    handle: *const TessBaseAPI,
    name: *const c_char,
    value: *mut c_int,
) -> BOOL {
    let (Some(a), Some(n)) = (unsafe { capi(handle) }, unsafe { cstr(name) }) else {
        return FALSE;
    };
    // Tesseract: only parameters of type IntParam
    match a.api.get_value(n) {
        Some(&Value::Int(v)) if !value.is_null() => {
            unsafe { *value = v };
            TRUE
        }
        _ => FALSE,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetBoolVariable(
    handle: *const TessBaseAPI,
    name: *const c_char,
    value: *mut BOOL,
) -> BOOL {
    let (Some(a), Some(n)) = (unsafe { capi(handle) }, unsafe { cstr(name) }) else {
        return FALSE;
    };
    match a.api.get_value(n) {
        Some(&Value::Bool(v)) if !value.is_null() => {
            unsafe { *value = v as BOOL };
            TRUE
        }
        _ => FALSE,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetDoubleVariable(
    handle: *const TessBaseAPI,
    name: *const c_char,
    value: *mut c_double,
) -> BOOL {
    let (Some(a), Some(n)) = (unsafe { capi(handle) }, unsafe { cstr(name) }) else {
        return FALSE;
    };
    match a.api.get_value(n) {
        Some(&Value::Double(v)) if !value.is_null() => {
            unsafe { *value = v };
            TRUE
        }
        _ => FALSE,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetStringVariable(
    handle: *const TessBaseAPI,
    name: *const c_char,
) -> *const c_char {
    let (Some(a), Some(n)) = (unsafe { capi(handle) }, unsafe { cstr(name) }) else {
        return std::ptr::null();
    };
    match a.api.get_variable(n) {
        Some(v) if params::find(n).is_some_and(|d| d.global) => STATIC_STRINGS.keep(&v),
        Some(v) => a.strings.keep(&v),
        None => std::ptr::null(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIPrintVariables(handle: *const TessBaseAPI, fp: *mut FILE) {
    let Some(a) = (unsafe { capi(handle) }) else {
        return;
    };
    if fp.is_null() {
        return;
    }
    if let Ok(c) = CString::new(a.api.print_variables()) {
        unsafe { fputs(c.as_ptr(), fp) };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIPrintVariablesToFile(
    handle: *const TessBaseAPI,
    filename: *const c_char,
) -> BOOL {
    let (Some(a), Some(f)) = (unsafe { capi(handle) }, unsafe { cstr(filename) }) else {
        return FALSE;
    };
    std::fs::write(f, a.api.print_variables()).is_ok() as BOOL
}

unsafe fn init_impl(
    handle: *mut TessBaseAPI,
    datapath: *const c_char,
    language: *const c_char,
    oem: TessOcrEngineMode,
    configs: Vec<String>,
    vars: Vec<(String, String)>,
) -> c_int {
    let Some(a) = (unsafe { api(handle) }) else {
        return -1;
    };
    let dp = unsafe { cstr(datapath) };
    let lang = unsafe { cstr(language) };
    guard(-1, || match a.api.init(dp, lang, oem, &configs, &vars) {
        Ok(()) => 0,
        Err(()) => -1,
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIInit1(
    handle: *mut TessBaseAPI,
    datapath: *const c_char,
    language: *const c_char,
    oem: TessOcrEngineMode,
    configs: *mut *mut c_char,
    configs_size: c_int,
) -> c_int {
    unsafe {
        init_impl(
            handle,
            datapath,
            language,
            oem,
            c_strings(configs, configs_size),
            vec![],
        )
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIInit2(
    handle: *mut TessBaseAPI,
    datapath: *const c_char,
    language: *const c_char,
    oem: TessOcrEngineMode,
) -> c_int {
    unsafe { init_impl(handle, datapath, language, oem, vec![], vec![]) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIInit3(
    handle: *mut TessBaseAPI,
    datapath: *const c_char,
    language: *const c_char,
) -> c_int {
    unsafe { init_impl(handle, datapath, language, OEM_DEFAULT, vec![], vec![]) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIInit4(
    handle: *mut TessBaseAPI,
    datapath: *const c_char,
    language: *const c_char,
    mode: TessOcrEngineMode,
    configs: *mut *mut c_char,
    configs_size: c_int,
    vars_vec: *mut *mut c_char,
    vars_values: *mut *mut c_char,
    vars_vec_size: usize,
    _set_only_non_debug_params: BOOL,
) -> c_int {
    let n = vars_vec_size.min(c_int::MAX as usize) as c_int;
    let names = unsafe { c_strings(vars_vec, n) };
    let vals = unsafe { c_strings(vars_values, n) };
    let vars = names.into_iter().zip(vals).collect();
    unsafe {
        init_impl(
            handle,
            datapath,
            language,
            mode,
            c_strings(configs, configs_size),
            vars,
        )
    }
}

/// Model from memory (`data`, `data_size` bytes; single language). If `data` is NULL,
/// `language` is loaded from a file, like `TessBaseAPIInit4`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIInit5(
    handle: *mut TessBaseAPI,
    data: *const c_char,
    data_size: c_int,
    language: *const c_char,
    mode: TessOcrEngineMode,
    configs: *mut *mut c_char,
    configs_size: c_int,
    vars_vec: *mut *mut c_char,
    vars_values: *mut *mut c_char,
    vars_vec_size: usize,
    set_only_non_debug_params: BOOL,
) -> c_int {
    if data.is_null() || data_size <= 0 {
        return unsafe {
            TessBaseAPIInit4(
                handle,
                std::ptr::null(),
                language,
                mode,
                configs,
                configs_size,
                vars_vec,
                vars_values,
                vars_vec_size,
                set_only_non_debug_params,
            )
        };
    }
    let Some(a) = (unsafe { api(handle) }) else {
        return -1;
    };
    let n = vars_vec_size.min(c_int::MAX as usize) as c_int;
    let mut vars: Vec<(String, String)> = unsafe { c_strings(vars_vec, n) }
        .into_iter()
        .zip(unsafe { c_strings(vars_values, n) })
        .collect();
    // init_tesseract_lang_data: an explicit engine mode overrides the variable after configs and vars
    if mode as c_int != 3 {
        vars.push((
            "tessedit_ocr_engine_mode".into(),
            (mode as c_int).to_string(),
        ));
    }
    let configs = unsafe { c_strings(configs, configs_size) };
    let bytes = unsafe { std::slice::from_raw_parts(data as *const u8, data_size as usize) };
    let lang = unsafe { cstr(language) };
    guard(-1, || {
        match a.api.init_from_bytes(bytes, lang, &configs, &vars) {
            Ok(()) => 0,
            Err(()) => -1,
        }
    })
}

/// There is no layout-analysis-only mode; no-op without loading a model.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIInitForAnalysePage(_handle: *mut TessBaseAPI) {}

/// Layout analysis (without recognition) not available yet: NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIAnalyseLayout(
    handle: *mut TessBaseAPI,
) -> *mut TessPageIterator {
    if let Some(a) = unsafe { api(handle) } {
        a.api.log("Error: tesseroxide does not implement AnalyseLayout (layout analysis without recognition) yet.");
    }
    std::ptr::null_mut()
}

// ------------------------------------------------------------ not implemented: Leptonica results, legacy engine
//
// tesseroxide does not create Leptonica objects and has no legacy engine. These functions exist so that
// bindings which resolve every `capi.h` symbol when they load the library (.NET `Tesseract`, JNA direct
// mapping in Tess4J's `TessAPI1`) can load it. Each call writes an error message and returns what
// Tesseract returns when there is nothing to return (NULL / FALSE, out-parameters NULL).

/// Leptonica `struct Boxa` (opaque; never created by tesseroxide).
#[repr(C)]
pub struct Boxa {
    _private: [u8; 0],
}

/// Leptonica `struct Pixa` (opaque; never created by tesseroxide).
#[repr(C)]
pub struct Pixa {
    _private: [u8; 0],
}

fn not_supported(handle: *const TessBaseAPI, what: &str) {
    let msg = format!("Error: tesseroxide does not implement {what}.");
    match unsafe { capi(handle) } {
        Some(a) => a.api.log(&msg),
        None => c_eprintln(&msg),
    }
}

unsafe fn set_null<T>(p: *mut *mut T) {
    if !p.is_null() {
        unsafe { *p = std::ptr::null_mut() };
    }
}

/// Not implemented (Leptonica result): NULL.
#[unsafe(no_mangle)]
#[allow(unused_variables)]
pub unsafe extern "C" fn TessBaseAPIGetThresholdedImage(handle: *mut TessBaseAPI) -> *mut Pix {
    not_supported(handle, "GetThresholdedImage (Leptonica Pix result)");
    std::ptr::null_mut()
}

/// Not implemented (Leptonica result): NULL, `*pixa` = NULL.
#[unsafe(no_mangle)]
#[allow(unused_variables)]
pub unsafe extern "C" fn TessBaseAPIGetRegions(
    handle: *mut TessBaseAPI,
    pixa: *mut *mut Pixa,
) -> *mut Boxa {
    not_supported(handle, "GetRegions (Leptonica Boxa result)");
    unsafe { set_null(pixa) };
    std::ptr::null_mut()
}

/// Not implemented (Leptonica result): NULL, out-parameters NULL.
#[unsafe(no_mangle)]
#[allow(unused_variables)]
pub unsafe extern "C" fn TessBaseAPIGetTextlines(
    handle: *mut TessBaseAPI,
    pixa: *mut *mut Pixa,
    blockids: *mut *mut c_int,
) -> *mut Boxa {
    not_supported(handle, "GetTextlines (Leptonica Boxa result)");
    unsafe {
        set_null(pixa);
        set_null(blockids);
    }
    std::ptr::null_mut()
}

/// Not implemented (Leptonica result): NULL, out-parameters NULL.
#[unsafe(no_mangle)]
#[allow(unused_variables)]
pub unsafe extern "C" fn TessBaseAPIGetTextlines1(
    handle: *mut TessBaseAPI,
    raw_image: BOOL,
    raw_padding: c_int,
    pixa: *mut *mut Pixa,
    blockids: *mut *mut c_int,
    paraids: *mut *mut c_int,
) -> *mut Boxa {
    not_supported(handle, "GetTextlines1 (Leptonica Boxa result)");
    unsafe {
        set_null(pixa);
        set_null(blockids);
        set_null(paraids);
    }
    std::ptr::null_mut()
}

/// Not implemented (Leptonica result): NULL, out-parameters NULL.
#[unsafe(no_mangle)]
#[allow(unused_variables)]
pub unsafe extern "C" fn TessBaseAPIGetStrips(
    handle: *mut TessBaseAPI,
    pixa: *mut *mut Pixa,
    blockids: *mut *mut c_int,
) -> *mut Boxa {
    not_supported(handle, "GetStrips (Leptonica Boxa result)");
    unsafe {
        set_null(pixa);
        set_null(blockids);
    }
    std::ptr::null_mut()
}

/// Not implemented (Leptonica result): NULL, `*pixa` = NULL.
#[unsafe(no_mangle)]
#[allow(unused_variables)]
pub unsafe extern "C" fn TessBaseAPIGetWords(
    handle: *mut TessBaseAPI,
    pixa: *mut *mut Pixa,
) -> *mut Boxa {
    not_supported(handle, "GetWords (Leptonica Boxa result)");
    unsafe { set_null(pixa) };
    std::ptr::null_mut()
}

/// Not implemented (Leptonica result): NULL, `*cc` = NULL.
#[unsafe(no_mangle)]
#[allow(unused_variables)]
pub unsafe extern "C" fn TessBaseAPIGetConnectedComponents(
    handle: *mut TessBaseAPI,
    cc: *mut *mut Pixa,
) -> *mut Boxa {
    not_supported(handle, "GetConnectedComponents (Leptonica Boxa result)");
    unsafe { set_null(cc) };
    std::ptr::null_mut()
}

/// Not implemented (Leptonica result): NULL, out-parameters NULL.
#[unsafe(no_mangle)]
#[allow(unused_variables)]
pub unsafe extern "C" fn TessBaseAPIGetComponentImages(
    handle: *mut TessBaseAPI,
    level: TessPageIteratorLevel,
    text_only: BOOL,
    pixa: *mut *mut Pixa,
    blockids: *mut *mut c_int,
) -> *mut Boxa {
    not_supported(handle, "GetComponentImages (Leptonica Boxa result)");
    unsafe {
        set_null(pixa);
        set_null(blockids);
    }
    std::ptr::null_mut()
}

/// Not implemented (Leptonica result): NULL, out-parameters NULL.
#[unsafe(no_mangle)]
#[allow(unused_variables)]
pub unsafe extern "C" fn TessBaseAPIGetComponentImages1(
    handle: *mut TessBaseAPI,
    level: TessPageIteratorLevel,
    text_only: BOOL,
    raw_image: BOOL,
    raw_padding: c_int,
    pixa: *mut *mut Pixa,
    blockids: *mut *mut c_int,
    paraids: *mut *mut c_int,
) -> *mut Boxa {
    not_supported(handle, "GetComponentImages1 (Leptonica Boxa result)");
    unsafe {
        set_null(pixa);
        set_null(blockids);
        set_null(paraids);
    }
    std::ptr::null_mut()
}

/// Not implemented (Leptonica input image for the PDF renderer): ignored.
#[unsafe(no_mangle)]
#[allow(unused_variables)]
pub unsafe extern "C" fn TessBaseAPISetInputImage(handle: *mut TessBaseAPI, pix: *mut Pix) {
    not_supported(
        handle,
        "SetInputImage (the image given to SetImage is used)",
    );
}

/// Not implemented (Leptonica result): NULL.
#[unsafe(no_mangle)]
#[allow(unused_variables)]
pub unsafe extern "C" fn TessBaseAPIGetInputImage(handle: *mut TessBaseAPI) -> *mut Pix {
    not_supported(handle, "GetInputImage (Leptonica Pix result)");
    std::ptr::null_mut()
}

/// Not implemented (legacy engine adaptation): FALSE.
#[unsafe(no_mangle)]
#[allow(unused_variables)]
pub unsafe extern "C" fn TessBaseAPIAdaptToWordStr(
    handle: *mut TessBaseAPI,
    mode: TessPageSegMode,
    wordstr: *const c_char,
) -> BOOL {
    not_supported(handle, "AdaptToWordStr (legacy engine)");
    FALSE
}

/// Not implemented (legacy engine): out-parameters NULL.
#[unsafe(no_mangle)]
#[allow(unused_variables)]
pub unsafe extern "C" fn TessBaseGetBlockTextOrientations(
    handle: *mut TessBaseAPI,
    block_orientation: *mut *mut c_int,
    vertical_writing: *mut *mut bool,
) {
    not_supported(handle, "GetBlockTextOrientations (legacy engine)");
    unsafe {
        set_null(block_orientation);
        set_null(vertical_writing);
    }
}

/// Not implemented (Leptonica result): NULL.
#[unsafe(no_mangle)]
#[allow(unused_variables)]
pub unsafe extern "C" fn TessPageIteratorGetBinaryImage(
    handle: *const TessPageIterator,
    level: TessPageIteratorLevel,
) -> *mut Pix {
    not_supported(
        std::ptr::null(),
        "PageIterator GetBinaryImage (Leptonica Pix result)",
    );
    std::ptr::null_mut()
}

/// Not implemented (Leptonica result): NULL, `*left` = `*top` = 0.
#[unsafe(no_mangle)]
#[allow(unused_variables)]
pub unsafe extern "C" fn TessPageIteratorGetImage(
    handle: *const TessPageIterator,
    level: TessPageIteratorLevel,
    padding: c_int,
    original_image: *mut Pix,
    left: *mut c_int,
    top: *mut c_int,
) -> *mut Pix {
    not_supported(
        std::ptr::null(),
        "PageIterator GetImage (Leptonica Pix result)",
    );
    unsafe {
        if !left.is_null() {
            *left = 0;
        }
        if !top.is_null() {
            *top = 0;
        }
    }
    std::ptr::null_mut()
}

/// `Dict::valid_word(word)` with the primary language's dictionary: the permuter of the dictionary that
/// contains the word (e.g. 8 = `SYSTEM_DAWG_PERM`), 0 if it is not a word or no dictionary is loaded.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIIsValidWord(
    handle: *mut TessBaseAPI,
    word: *const c_char,
) -> c_int {
    let (Some(a), Some(w)) = (unsafe { capi(handle) }, unsafe { cstr(word) }) else {
        return 0;
    };
    let Some(l) = a.api.multi().map(|m| &m.langs[0]) else {
        return 0;
    };
    let Some(dict) = l.engine.model.dict.as_ref() else {
        return 0;
    };
    guard(0, || {
        let ids = l.engine.us.encode_word(w.as_bytes());
        dict.valid_word(&l.engine.model.unicharset, &ids, false) as c_int
    })
}

/// No text orientation estimate: FALSE.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetTextDirection(
    _handle: *mut TessBaseAPI,
    _out_offset: *mut c_int,
    _out_slope: *mut c_float,
) -> BOOL {
    FALSE
}

/// id -> UTF-8 from the primary language's unicharset (API-owned).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetUnichar(
    handle: *mut TessBaseAPI,
    unichar_id: c_int,
) -> *const c_char {
    let Some(a) = (unsafe { capi(handle) }) else {
        return std::ptr::null();
    };
    let Some(l) = a.api.multi().map(|m| &m.langs[0]) else {
        return std::ptr::null();
    };
    match usize::try_from(unichar_id)
        .ok()
        .and_then(|i| l.engine.model.unicharset.s.get(i))
    {
        Some(s) => a.strings.keep(s),
        None => std::ptr::null(),
    }
}

/// Number of dawgs in the primary language's dictionary (including user dictionaries).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPINumDawgs(handle: *const TessBaseAPI) -> c_int {
    unsafe { capi(handle) }
        .and_then(|a| {
            a.api.multi().map(|m| {
                m.langs[0]
                    .engine
                    .model
                    .dict
                    .as_ref()
                    .map_or(0, |d| d.dawgs.len() as c_int)
            })
        })
        .unwrap_or(0)
}

/// `min_orientation_margin` (weak orientation decision threshold for PSM 1/12).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPISetMinOrientationMargin(
    handle: *mut TessBaseAPI,
    margin: c_double,
) {
    if let Some(a) = unsafe { api(handle) } {
        a.api
            .set_variable("min_orientation_margin", &margin.to_string());
    }
}

/// `DetectOrientationScript`: orientation (degrees, clockwise), confidence, script name (API-owned; as in
/// Tesseract it points into the unicharset and must not be freed) and script confidence. The `osd` language must be loaded
/// (`-l osd` / `Init(..., "osd")`). FALSE on failure.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIDetectOrientationScript(
    handle: *mut TessBaseAPI,
    orient_deg: *mut c_int,
    orient_conf: *mut c_float,
    script_name: *mut *const c_char,
    script_conf: *mut c_float,
) -> BOOL {
    let Some(a) = (unsafe { api(handle) }) else {
        return FALSE;
    };
    guard(FALSE, || match a.api.detect_orientation_script() {
        Ok(Some(r)) => {
            unsafe {
                if !orient_deg.is_null() {
                    *orient_deg = r.orientation_deg;
                }
                if !orient_conf.is_null() {
                    *orient_conf = r.orientation_conf;
                }
                if !script_name.is_null() {
                    *script_name = a.strings.keep(&r.script);
                }
                if !script_conf.is_null() {
                    *script_conf = r.script_conf;
                }
            }
            TRUE
        }
        Ok(None) => FALSE,
        Err(e) => {
            a.api.log(&format!("Error: {}", compat::err_msg(&e)));
            FALSE
        }
    })
}

/// tesseroxide add-on (Tesseract C++ `TessBaseAPI::GetOsdText`): the PSM 0 text ("Page number: ...");
/// Freed with `TessDeleteText`. NULL if OSD fails.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetOsdText(
    handle: *mut TessBaseAPI,
    page_number: c_int,
) -> *mut c_char {
    let Some(a) = (unsafe { api(handle) }) else {
        return std::ptr::null_mut();
    };
    guard(std::ptr::null_mut(), || match a.api.osd_text(page_number) {
        Ok(Some(t)) => to_c(t),
        Ok(None) => std::ptr::null_mut(),
        Err(e) => {
            a.api.log(&format!("Error: {}", compat::err_msg(&e)));
            std::ptr::null_mut()
        }
    })
}

/// No skew estimate: 0.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetGradient(_handle: *mut TessBaseAPI) -> c_float {
    0.0
}

/// Thresholding scale: tesseroxide thresholds without scaling the image (1).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetThresholdedImageScaleFactor(
    _handle: *const TessBaseAPI,
) -> c_int {
    1
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetInitLanguagesAsString(
    handle: *const TessBaseAPI,
) -> *const c_char {
    unsafe { capi(handle) }.map_or(std::ptr::null(), |a| a.strings.keep(a.api.init_languages()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetLoadedLanguagesAsVector(
    handle: *const TessBaseAPI,
) -> *mut *mut c_char {
    unsafe { capi(handle) }.map_or(std::ptr::null_mut(), |a| {
        to_c_array(a.api.loaded_languages())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetAvailableLanguagesAsVector(
    handle: *const TessBaseAPI,
) -> *mut *mut c_char {
    unsafe { capi(handle) }.map_or(std::ptr::null_mut(), |a| {
        to_c_array(a.api.available_languages())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIReadConfigFile(
    handle: *mut TessBaseAPI,
    filename: *const c_char,
) {
    if let (Some(a), Some(f)) = (unsafe { api(handle) }, unsafe { cstr(filename) }) {
        a.api.read_config_file(f);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIReadDebugConfigFile(
    handle: *mut TessBaseAPI,
    filename: *const c_char,
) {
    unsafe { TessBaseAPIReadConfigFile(handle, filename) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPISetPageSegMode(
    handle: *mut TessBaseAPI,
    mode: TessPageSegMode,
) {
    if let Some(a) = unsafe { api(handle) } {
        a.api.set_page_seg_mode(mode);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetPageSegMode(handle: *const TessBaseAPI) -> TessPageSegMode {
    unsafe { capi(handle) }.map_or(PSM_SINGLE_BLOCK, |a| a.api.page_seg_mode())
}

/// `TesseractRect`: sets the image and returns the text in the rectangle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIRect(
    handle: *mut TessBaseAPI,
    imagedata: *const u8,
    bytes_per_pixel: c_int,
    bytes_per_line: c_int,
    left: c_int,
    top: c_int,
    width: c_int,
    height: c_int,
) -> *mut c_char {
    let bits = if bytes_per_pixel > 0 {
        bytes_per_pixel * 8
    } else {
        1
    };
    let img_w = bytes_per_line.saturating_mul(8) / bits;
    unsafe {
        TessBaseAPISetImage(
            handle,
            imagedata,
            img_w,
            height + top,
            bytes_per_pixel,
            bytes_per_line,
        )
    };
    unsafe { TessBaseAPISetRectangle(handle, left, top, width, height) };
    unsafe { TessBaseAPIGetUTF8Text(handle) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIClearAdaptiveClassifier(_handle: *mut TessBaseAPI) {}

/// Raw pixel buffer: bytes_per_pixel 0 (1 bpp, 1 = white), 1 (grayscale), 3 (RGB), 4 (RGBA; alpha ignored).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPISetImage(
    handle: *mut TessBaseAPI,
    imagedata: *const u8,
    width: c_int,
    height: c_int,
    bytes_per_pixel: c_int,
    bytes_per_line: c_int,
) {
    let Some(a) = (unsafe { api(handle) }) else {
        return;
    };
    if imagedata.is_null()
        || width <= 0
        || height <= 0
        || bytes_per_line <= 0
        || bytes_per_pixel < 0
    {
        a.api.log("Error: TessBaseAPISetImage: invalid image");
        a.api.clear();
        return;
    }
    let len = bytes_per_line as usize * height as usize;
    let data = unsafe { std::slice::from_raw_parts(imagedata, len) };
    if let Err(e) = a.api.set_image_raw(
        data,
        width as usize,
        height as usize,
        bytes_per_pixel as usize,
        bytes_per_line as usize,
    ) {
        a.api.log(&compat::err_msg(&e));
        a.api.clear();
    }
}

/// Leptonica `Pix*` (Leptonica is found in the process at runtime; see `lept.rs`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPISetImage2(handle: *mut TessBaseAPI, pix: *mut Pix) {
    let Some(a) = (unsafe { api(handle) }) else {
        return;
    };
    match unsafe { lept::pix_to_tesseroxide(pix) } {
        Ok((p, res)) => {
            a.api.set_image(p);
            a.api.set_image_xres(res);
            a.api.set_image_binary(unsafe { lept::is_binary(pix) });
            if res > 0 {
                a.api.set_source_resolution(res);
            }
        }
        Err(e) => {
            a.api.log(&format!("Error: TessBaseAPISetImage2: {e}"));
            a.api.clear();
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPISetSourceResolution(handle: *mut TessBaseAPI, ppi: c_int) {
    if let Some(a) = unsafe { api(handle) } {
        a.api.set_source_resolution(ppi);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPISetRectangle(
    handle: *mut TessBaseAPI,
    left: c_int,
    top: c_int,
    width: c_int,
    height: c_int,
) {
    if let Some(a) = unsafe { api(handle) } {
        a.api.set_rectangle(left, top, width, height);
    }
}

/// 0 success, -1 error (like Tesseract).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIRecognize(
    handle: *mut TessBaseAPI,
    monitor: *mut ETEXT_DESC,
) -> c_int {
    let Some(a) = (unsafe { api(handle) }) else {
        return -1;
    };
    let r = guard(-1, || match a.api.recognize() {
        Ok(_) => 0,
        Err(e) => {
            a.api.log(&format!("Error: {}", compat::err_msg(&e)));
            -1
        }
    });
    if let Some(m) = unsafe { monitor.as_mut() } {
        m.progress = 100;
    }
    r
}

/// File / image list / stdin; if `renderer` is NULL it only recognizes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIProcessPages(
    handle: *mut TessBaseAPI,
    filename: *const c_char,
    _retry_config: *const c_char,
    _timeout_millisec: c_int,
    renderer: *mut TessResultRenderer,
) -> BOOL {
    let (Some(a), Some(f)) = (unsafe { api(handle) }, unsafe { cstr(filename) }) else {
        return FALSE;
    };
    guard(FALSE, || {
        let chain = unsafe { chain(renderer) };
        let mut sink = CapiChain(chain);
        a.api.process_pages_sink(f, &mut sink) as BOOL
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIProcessPage(
    handle: *mut TessBaseAPI,
    pix: *mut Pix,
    _page_index: c_int,
    filename: *const c_char,
    _retry_config: *const c_char,
    _timeout_millisec: c_int,
    renderer: *mut TessResultRenderer,
) -> BOOL {
    unsafe {
        TessBaseAPISetInputName(handle, filename);
        TessBaseAPISetImage2(handle, pix);
        if TessBaseAPIRecognize(handle, std::ptr::null_mut()) < 0 {
            return FALSE;
        }
        if renderer.is_null() {
            TRUE
        } else {
            TessResultRendererAddImage(renderer, handle)
        }
    }
}

/// NULL if recognition has not happened (like Tesseract; call `TessBaseAPIRecognize` first).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetIterator(
    handle: *mut TessBaseAPI,
) -> *mut TessResultIterator {
    let Some(a) = (unsafe { api(handle) }) else {
        return std::ptr::null_mut();
    };
    match a.api.page() {
        Some(p) => {
            let preserve = a.api.params().bool("preserve_interword_spaces");
            let it = TessResultIterator::new(p.clone(), preserve, a.strings.clone());
            Box::into_raw(Box::new(it))
        }
        None => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetMutableIterator(
    _handle: *mut TessBaseAPI,
) -> *mut TessMutableIterator {
    std::ptr::null_mut()
}

fn text_call(
    handle: *mut TessBaseAPI,
    f: impl FnOnce(&mut TessApi) -> tesseroxide::Result<String>,
) -> *mut c_char {
    let Some(a) = (unsafe { api(handle) }) else {
        return std::ptr::null_mut();
    };
    guard(std::ptr::null_mut(), || match f(&mut a.api) {
        Ok(s) => to_c(s),
        Err(e) => {
            a.api.log(&format!("Error: {}", compat::err_msg(&e)));
            std::ptr::null_mut()
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetUTF8Text(handle: *mut TessBaseAPI) -> *mut c_char {
    text_call(handle, |a| a.utf8_text())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetHOCRText(
    handle: *mut TessBaseAPI,
    page_number: c_int,
) -> *mut c_char {
    text_call(handle, |a| a.hocr_text(page_number.max(0) as usize))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetTsvText(
    handle: *mut TessBaseAPI,
    page_number: c_int,
) -> *mut c_char {
    text_call(handle, |a| a.tsv_text(page_number.max(0) as usize))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetBoxText(
    handle: *mut TessBaseAPI,
    page_number: c_int,
) -> *mut c_char {
    text_call(handle, |a| a.box_text(page_number.max(0) as usize))
}

/// ALTO, PAGE, LSTM box, WordStr box, UNLV: NULL + error message until the renderers are wired up.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetAltoText(
    handle: *mut TessBaseAPI,
    page_number: c_int,
) -> *mut c_char {
    text_call(handle, |a| {
        a.render_text(OutputFormat::Alto, page_number.max(0) as usize)
    })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetPAGEText(
    handle: *mut TessBaseAPI,
    page_number: c_int,
) -> *mut c_char {
    text_call(handle, |a| {
        a.render_text(OutputFormat::PageXml, page_number.max(0) as usize)
    })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetLSTMBoxText(
    handle: *mut TessBaseAPI,
    page_number: c_int,
) -> *mut c_char {
    text_call(handle, |a| {
        a.render_text(OutputFormat::LstmBox, page_number.max(0) as usize)
    })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetWordStrBoxText(
    handle: *mut TessBaseAPI,
    page_number: c_int,
) -> *mut c_char {
    text_call(handle, |a| {
        a.render_text(OutputFormat::WordStrBox, page_number.max(0) as usize)
    })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIGetUNLVText(handle: *mut TessBaseAPI) -> *mut c_char {
    text_call(handle, |a| a.render_text(OutputFormat::Unlv, 0))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIMeanTextConf(handle: *mut TessBaseAPI) -> c_int {
    let Some(a) = (unsafe { api(handle) }) else {
        return 0;
    };
    guard(0, || a.api.mean_text_conf().unwrap_or(0))
}

/// Array terminated by -1; freed with `TessDeleteIntArray`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIAllWordConfidences(handle: *mut TessBaseAPI) -> *mut c_int {
    let Some(a) = (unsafe { api(handle) }) else {
        return std::ptr::null_mut();
    };
    guard(std::ptr::null_mut(), || {
        match a.api.all_word_confidences() {
            Ok(mut v) => {
                v.push(-1);
                c_alloc(&v)
            }
            Err(_) => std::ptr::null_mut(),
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIClear(handle: *mut TessBaseAPI) {
    if let Some(a) = unsafe { api(handle) } {
        a.api.clear();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIEnd(handle: *mut TessBaseAPI) {
    if let Some(a) = unsafe { api(handle) } {
        a.api.end();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIClearPersistentCache(_handle: *mut TessBaseAPI) {
    compat::clear_engine_pool()
}

/// tesseroxide extension (not in Tesseract's capi.h): page-level parallel jobs for
/// `TessBaseAPIProcessPages` on multi-page TIFFs and image lists. 1 = sequential (default, unless the
/// `TESSEROXIDE_JOBS` environment variable is set), 0 = automatic (physical cores), N = up to N cores.
/// The renderer output is identical for every value; pages are handed to the renderers in order.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TesseroxideBaseAPISetJobs(handle: *mut TessBaseAPI, jobs: c_int) {
    if let Some(a) = unsafe { api(handle) } {
        a.api.set_jobs(jobs.max(0) as usize);
    }
}

/// tesseroxide extension: the current `TesseroxideBaseAPISetJobs` value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TesseroxideBaseAPIGetJobs(handle: *const TessBaseAPI) -> c_int {
    unsafe { capi(handle) }.map_or(1, |a| a.api.jobs() as c_int)
}

/// OCR engine mode requested in the last `Init*` call (Tesseract `last_oem_requested_`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessBaseAPIOem(handle: *const TessBaseAPI) -> TessOcrEngineMode {
    unsafe { capi(handle) }.map_or(OEM_DEFAULT, |a| a.api.oem())
}

// ============================================================ iterators

fn level(l: TessPageIteratorLevel) -> Option<Level> {
    Some(match l {
        RIL_BLOCK => Level::Block,
        RIL_PARA => Level::Para,
        RIL_TEXTLINE => Level::TextLine,
        RIL_WORD => Level::Word,
        RIL_SYMBOL => Level::Symbol,
        _ => return None,
    })
}

impl TessResultIterator {
    /// `GetIterator()` (reading order) — a copy of the page is kept together with the iterator.
    fn new(page: Page, preserve_interword_spaces: bool, strings: Arc<Strings>) -> Self {
        let page = Arc::new(page);
        let mut it = ResultIter::new(&page);
        it.set_preserve_interword_spaces(preserve_interword_spaces);
        // SAFETY: the `page` Arc is stable on the stack and lives together with this struct; by field order `it` is
        // dropped first. 'static only expresses the self-reference and is not leaked outside.
        let it: ResultIter<'static> =
            unsafe { std::mem::transmute::<ResultIter<'_>, ResultIter<'static>>(it) };
        TessResultIterator { it, page, strings }
    }
}

impl Clone for TessResultIterator {
    fn clone(&self) -> Self {
        TessResultIterator {
            it: self.it.clone(),
            page: self.page.clone(),
            strings: self.strings.clone(),
        }
    }
}

unsafe fn it_ref<'a>(h: *const TessResultIterator) -> Option<&'a TessResultIterator> {
    unsafe { h.as_ref() }
}
unsafe fn it_mut<'a>(h: *mut TessResultIterator) -> Option<&'a mut TessResultIterator> {
    unsafe { h.as_mut() }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessPageIteratorDelete(handle: *mut TessPageIterator) {
    if !handle.is_null() {
        drop(unsafe { Box::from_raw(handle) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessPageIteratorCopy(
    handle: *const TessPageIterator,
) -> *mut TessPageIterator {
    unsafe { it_ref(handle) }.map_or(std::ptr::null_mut(), |it| {
        Box::into_raw(Box::new(it.clone()))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessPageIteratorBegin(handle: *mut TessPageIterator) {
    if let Some(it) = unsafe { it_mut(handle) } {
        it.it.begin();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessPageIteratorNext(
    handle: *mut TessPageIterator,
    level: TessPageIteratorLevel,
) -> BOOL {
    match (unsafe { it_mut(handle) }, self::level(level)) {
        (Some(it), Some(l)) => it.it.next(l) as BOOL,
        _ => FALSE,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessPageIteratorIsAtBeginningOf(
    handle: *const TessPageIterator,
    level: TessPageIteratorLevel,
) -> BOOL {
    match (unsafe { it_ref(handle) }, self::level(level)) {
        (Some(it), Some(l)) => it.it.is_at_beginning_of(l) as BOOL,
        _ => FALSE,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessPageIteratorIsAtFinalElement(
    handle: *const TessPageIterator,
    level: TessPageIteratorLevel,
    element: TessPageIteratorLevel,
) -> BOOL {
    match (
        unsafe { it_ref(handle) },
        self::level(level),
        self::level(element),
    ) {
        (Some(it), Some(l), Some(e)) => it.it.is_at_final_element(l, e) as BOOL,
        _ => FALSE,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessPageIteratorBoundingBox(
    handle: *const TessPageIterator,
    level: TessPageIteratorLevel,
    left: *mut c_int,
    top: *mut c_int,
    right: *mut c_int,
    bottom: *mut c_int,
) -> BOOL {
    let Some(b) = (unsafe { it_ref(handle) })
        .zip(self::level(level))
        .and_then(|(it, l)| it.it.bounding_box(l))
    else {
        return FALSE;
    };
    unsafe {
        for (p, v) in [
            (left, b.left),
            (top, b.top),
            (right, b.right),
            (bottom, b.bottom),
        ] {
            if !p.is_null() {
                *p = v;
            }
        }
    }
    TRUE
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessPageIteratorBlockType(
    handle: *const TessPageIterator,
) -> TessPolyBlockType {
    unsafe { it_ref(handle) }.map_or(PT_UNKNOWN, |it| it.it.block_kind().poly_type())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessPageIteratorBaseline(
    handle: *const TessPageIterator,
    level: TessPageIteratorLevel,
    x1: *mut c_int,
    y1: *mut c_int,
    x2: *mut c_int,
    y2: *mut c_int,
) -> BOOL {
    let Some(b) = (unsafe { it_ref(handle) })
        .zip(self::level(level))
        .and_then(|(it, l)| it.it.baseline(l))
    else {
        return FALSE;
    };
    unsafe {
        for (p, v) in [(x1, b[0]), (y1, b[1]), (x2, b[2]), (y2, b[3])] {
            if !p.is_null() {
                *p = v;
            }
        }
    }
    TRUE
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessPageIteratorOrientation(
    handle: *mut TessPageIterator,
    orientation: *mut TessOrientation,
    writing_direction: *mut TessWritingDirection,
    textline_order: *mut TessTextlineOrder,
    deskew_angle: *mut c_float,
) {
    let Some(it) = (unsafe { it_ref(handle) }) else {
        return;
    };
    let (o, w, t, a) = it.it.orientation();
    unsafe {
        if !orientation.is_null() {
            *orientation = o as c_int;
        }
        if !writing_direction.is_null() {
            *writing_direction = w as c_int;
        }
        if !textline_order.is_null() {
            *textline_order = t as c_int;
        }
        if !deskew_angle.is_null() {
            *deskew_angle = a;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessPageIteratorParagraphInfo(
    handle: *mut TessPageIterator,
    justification: *mut TessParagraphJustification,
    is_list_item: *mut BOOL,
    is_crown: *mut BOOL,
    first_line_indent: *mut c_int,
) {
    let Some(it) = (unsafe { it_ref(handle) }) else {
        return;
    };
    let p = it.it.paragraph_info();
    unsafe {
        if !justification.is_null() {
            *justification = p.justification as c_int;
        }
        for (ptr, v) in [
            (is_list_item, p.is_list_item as c_int),
            (is_crown, p.is_crown as c_int),
            (first_line_indent, p.first_line_indent),
        ] {
            if !ptr.is_null() {
                *ptr = v;
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultIteratorDelete(handle: *mut TessResultIterator) {
    unsafe { TessPageIteratorDelete(handle) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultIteratorCopy(
    handle: *const TessResultIterator,
) -> *mut TessResultIterator {
    unsafe { TessPageIteratorCopy(handle) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultIteratorGetPageIterator(
    handle: *mut TessResultIterator,
) -> *mut TessPageIterator {
    handle
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultIteratorGetPageIteratorConst(
    handle: *const TessResultIterator,
) -> *const TessPageIterator {
    handle
}

/// Choices of the current symbol (`lstm_choice_mode`); otherwise the symbol itself (the best choice in Tesseract).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultIteratorGetChoiceIterator(
    handle: *const TessResultIterator,
) -> *mut TessChoiceIterator {
    let Some(it) = (unsafe { it_ref(handle) }) else {
        return std::ptr::null_mut();
    };
    let Some(sym) = it.it.symbol() else {
        return std::ptr::null_mut();
    };
    let choices = if it.it.choices().is_empty() {
        vec![(sym.text.clone(), sym.confidence)]
    } else {
        it.it.choices().to_vec()
    };
    Box::into_raw(Box::new(TessChoiceIterator {
        choices,
        pos: 0,
        strings: it.strings.clone(),
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultIteratorNext(
    handle: *mut TessResultIterator,
    level: TessPageIteratorLevel,
) -> BOOL {
    unsafe { TessPageIteratorNext(handle, level) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultIteratorGetUTF8Text(
    handle: *const TessResultIterator,
    level: TessPageIteratorLevel,
) -> *mut c_char {
    unsafe { it_ref(handle) }
        .zip(self::level(level))
        .and_then(|(it, l)| it.it.utf8_text(l))
        .map_or(std::ptr::null_mut(), to_c)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultIteratorConfidence(
    handle: *const TessResultIterator,
    level: TessPageIteratorLevel,
) -> c_float {
    unsafe { it_ref(handle) }
        .zip(self::level(level))
        .map_or(0.0, |(it, l)| it.it.confidence(l))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultIteratorWordRecognitionLanguage(
    handle: *const TessResultIterator,
) -> *const c_char {
    let Some(it) = (unsafe { it_ref(handle) }) else {
        return std::ptr::null();
    };
    it.it
        .word_recognition_language()
        .map_or(std::ptr::null(), |l| it.strings.keep(l))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultIteratorWordFontAttributes(
    handle: *const TessResultIterator,
    is_bold: *mut BOOL,
    is_italic: *mut BOOL,
    is_underlined: *mut BOOL,
    is_monospace: *mut BOOL,
    is_serif: *mut BOOL,
    is_smallcaps: *mut BOOL,
    pointsize: *mut c_int,
    font_id: *mut c_int,
) -> *const c_char {
    let Some(it) = (unsafe { it_ref(handle) }) else {
        return std::ptr::null();
    };
    let f = it.it.word_font_attributes();
    unsafe {
        for (p, v) in [
            (is_bold, f.bold as c_int),
            (is_italic, f.italic as c_int),
            (is_underlined, f.underlined as c_int),
            (is_monospace, f.monospace as c_int),
            (is_serif, f.serif as c_int),
            (is_smallcaps, f.smallcaps as c_int),
            (pointsize, f.pointsize),
            (font_id, f.font_id),
        ] {
            if !p.is_null() {
                *p = v;
            }
        }
    }
    f.name.map_or(std::ptr::null(), |n| it.strings.keep(n))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultIteratorWordIsFromDictionary(
    handle: *const TessResultIterator,
) -> BOOL {
    unsafe { it_ref(handle) }.is_some_and(|it| it.it.word_is_from_dictionary()) as BOOL
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultIteratorWordIsNumeric(
    handle: *const TessResultIterator,
) -> BOOL {
    unsafe { it_ref(handle) }.is_some_and(|it| it.it.word_is_numeric()) as BOOL
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultIteratorSymbolIsSuperscript(
    handle: *const TessResultIterator,
) -> BOOL {
    unsafe { it_ref(handle) }.is_some_and(|it| it.it.symbol_is_superscript()) as BOOL
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultIteratorSymbolIsSubscript(
    handle: *const TessResultIterator,
) -> BOOL {
    unsafe { it_ref(handle) }.is_some_and(|it| it.it.symbol_is_subscript()) as BOOL
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessResultIteratorSymbolIsDropcap(
    handle: *const TessResultIterator,
) -> BOOL {
    unsafe { it_ref(handle) }.is_some_and(|it| it.it.symbol_is_dropcap()) as BOOL
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessChoiceIteratorDelete(handle: *mut TessChoiceIterator) {
    if !handle.is_null() {
        drop(unsafe { Box::from_raw(handle) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessChoiceIteratorNext(handle: *mut TessChoiceIterator) -> BOOL {
    let Some(c) = (unsafe { handle.as_mut() }) else {
        return FALSE;
    };
    if c.pos + 1 < c.choices.len() {
        c.pos += 1;
        TRUE
    } else {
        FALSE
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessChoiceIteratorGetUTF8Text(
    handle: *const TessChoiceIterator,
) -> *const c_char {
    unsafe { handle.as_ref() }
        .and_then(|c| c.choices.get(c.pos).map(|(s, _)| c.strings.keep(s)))
        .unwrap_or(std::ptr::null())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessChoiceIteratorConfidence(
    handle: *const TessChoiceIterator,
) -> c_float {
    unsafe { handle.as_ref() }
        .and_then(|c| c.choices.get(c.pos))
        .map_or(0.0, |(_, v)| *v)
}

// ============================================================ progress monitor

#[unsafe(no_mangle)]
pub extern "C" fn TessMonitorCreate() -> *mut ETEXT_DESC {
    Box::into_raw(Box::new(ETEXT_DESC {
        cancel: None,
        cancel_this: std::ptr::null_mut(),
        progress_fn: None,
        progress: 0,
        deadline_ms: 0,
    }))
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessMonitorDelete(monitor: *mut ETEXT_DESC) {
    if !monitor.is_null() {
        drop(unsafe { Box::from_raw(monitor) });
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessMonitorSetCancelFunc(
    monitor: *mut ETEXT_DESC,
    cancel_func: TessCancelFunc,
) {
    if let Some(m) = unsafe { monitor.as_mut() } {
        m.cancel = cancel_func;
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessMonitorSetCancelThis(
    monitor: *mut ETEXT_DESC,
    cancel_this: *mut c_void,
) {
    if let Some(m) = unsafe { monitor.as_mut() } {
        m.cancel_this = cancel_this;
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessMonitorGetCancelThis(monitor: *mut ETEXT_DESC) -> *mut c_void {
    unsafe { monitor.as_ref() }.map_or(std::ptr::null_mut(), |m| m.cancel_this)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessMonitorSetProgressFunc(
    monitor: *mut ETEXT_DESC,
    progress_func: TessProgressFunc,
) {
    if let Some(m) = unsafe { monitor.as_mut() } {
        m.progress_fn = progress_func;
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessMonitorGetProgress(monitor: *mut ETEXT_DESC) -> c_int {
    unsafe { monitor.as_ref() }.map_or(0, |m| m.progress)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TessMonitorSetDeadlineMSecs(monitor: *mut ETEXT_DESC, deadline: c_int) {
    if let Some(m) = unsafe { monitor.as_mut() } {
        m.deadline_ms = deadline;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_and_arrays() {
        let v = unsafe { CStr::from_ptr(TessVersion()) }.to_str().unwrap();
        assert!(v.starts_with("5.5.4+tesseroxide."));
        let a = to_c_array(vec!["eng".into(), "tur".into()]);
        unsafe {
            assert_eq!(CStr::from_ptr(*a.add(1)).to_str().unwrap(), "tur");
            assert!((*a.add(2)).is_null());
            TessDeleteTextArray(a);
        }
        let h = TessBaseAPICreate();
        unsafe {
            let n = CString::new("tessedit_create_tsv").unwrap();
            let one = CString::new("1").unwrap();
            assert_eq!(TessBaseAPISetVariable(h, n.as_ptr(), one.as_ptr()), TRUE);
            let mut b = 0;
            assert_eq!(TessBaseAPIGetBoolVariable(h, n.as_ptr(), &mut b), TRUE);
            assert_eq!(b, 1);
            let bad = CString::new("nope").unwrap();
            assert_eq!(TessBaseAPISetVariable(h, bad.as_ptr(), one.as_ptr()), FALSE);
            // no image/model: NULL, no crash
            assert!(TessBaseAPIGetUTF8Text(h).is_null());
            assert!(TessBaseAPIGetIterator(h).is_null());
            TessBaseAPIDelete(h);
        }
    }

    /// A program that runs for a long time may ask for the same texts again on every page.
    #[test]
    fn repeated_calls_keep_one_copy() {
        let h = TessBaseAPICreate();
        let kept_after = |page: i32| unsafe {
            let name = CString::new(format!("page{page}.png")).unwrap();
            TessBaseAPISetInputName(h, name.as_ptr());
            assert_eq!(CStr::from_ptr(TessBaseAPIGetInputName(h)), &*name);
            TessBaseAPISetVariable(h, c"tessedit_char_whitelist".as_ptr(), c"abc".as_ptr());
            TessBaseAPIGetStringVariable(h, c"tessedit_char_whitelist".as_ptr());
            TessBaseAPIGetInitLanguagesAsString(h);
            capi(h).unwrap().strings.0.lock().unwrap().len()
        };
        for page in 0..100 {
            // the whitelist and the (empty) languages
            assert_eq!(kept_after(page), 2);
        }
        unsafe { TessBaseAPIDelete(h) };
    }

    /// The functions without an implementation exist (bindings resolve them at load time) and return
    /// NULL / FALSE with NULL out-parameters.
    #[test]
    fn unimplemented_functions_return_null() {
        let h = TessBaseAPICreate();
        let quiet = CString::new("debug_file").unwrap();
        let null_dev = CString::new("/dev/null").unwrap();
        unsafe {
            TessBaseAPISetVariable(h, quiet.as_ptr(), null_dev.as_ptr());
            let mut pixa = std::ptr::dangling_mut::<Pixa>();
            let mut ids: *mut c_int;
            let mut ids2 = std::ptr::dangling_mut::<c_int>();
            assert!(TessBaseAPIGetRegions(h, &mut pixa).is_null() && pixa.is_null());
            ids = std::ptr::dangling_mut::<c_int>();
            pixa = std::ptr::dangling_mut::<Pixa>();
            assert!(TessBaseAPIGetTextlines1(h, TRUE, 0, &mut pixa, &mut ids, &mut ids2).is_null());
            assert!(pixa.is_null() && ids.is_null() && ids2.is_null());
            ids = std::ptr::dangling_mut::<c_int>();
            assert!(
                TessBaseAPIGetComponentImages(h, 3, TRUE, std::ptr::null_mut(), &mut ids).is_null()
                    && ids.is_null()
            );
            assert!(TessBaseAPIGetThresholdedImage(h).is_null());
            assert!(TessBaseAPIGetInputImage(h).is_null());
            assert_eq!(TessBaseAPIAdaptToWordStr(h, 7, c"x".as_ptr()), FALSE);
            let mut bo = std::ptr::dangling_mut::<c_int>();
            let mut vw = std::ptr::dangling_mut::<bool>();
            TessBaseGetBlockTextOrientations(h, &mut bo, &mut vw);
            assert!(bo.is_null() && vw.is_null());
            let (mut l, mut t) = (5, 5);
            assert!(
                TessPageIteratorGetImage(
                    std::ptr::null(),
                    3,
                    0,
                    std::ptr::null_mut(),
                    &mut l,
                    &mut t
                )
                .is_null()
            );
            assert_eq!((l, t), (0, 0));
            // no model loaded
            assert_eq!(TessBaseAPIIsValidWord(h, c"the".as_ptr()), 0);
            TessBaseAPIDelete(h);
        }
    }

    /// Messages go through the C `stderr` stream like Tesseract's `fprintf(stderr)`: a caller that gives that
    /// stream its own buffer (gosseract's `Init` does `freopen` + `setbuf` to collect the load errors) finds
    /// them there.
    #[cfg(unix)]
    #[test]
    fn messages_use_c_stderr_stream() {
        unsafe extern "C" {
            #[cfg_attr(target_os = "macos", link_name = "__stderrp")]
            static stderr: *mut FILE;
            fn setvbuf(stream: *mut FILE, buf: *mut c_char, mode: c_int, size: usize) -> c_int;
            fn fflush(stream: *mut FILE) -> c_int;
        }
        const IOFBF: c_int = 0;
        const IONBF: c_int = 2;
        let mut buf = vec![0 as c_char; 1 << 16];
        let h = TessBaseAPICreate();
        let dir = CString::new(env!("CARGO_MANIFEST_DIR")).unwrap();
        unsafe {
            fflush(stderr);
            setvbuf(stderr, buf.as_mut_ptr(), IOFBF, buf.len());
            assert_eq!(
                TessBaseAPIInit3(h, dir.as_ptr(), c"undefined-language".as_ptr()),
                -1
            );
            let got = CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned();
            setvbuf(stderr, std::ptr::null_mut(), IONBF, 0);
            assert!(
                got.contains("Failed loading language 'undefined-language'"),
                "{got:?}"
            );
            assert!(
                got.contains("Tesseract couldn't load any languages!"),
                "{got:?}"
            );
            TessBaseAPIDelete(h);
        }
    }

    /// `IsValidWord` against Tesseract 5.5.4 (eng from tessdata_fast; same values with deu, fra, eng+deu
    /// on 45 words): the dictionary permuter, 0 for non-words. Skipped without eng.traineddata.
    #[test]
    fn is_valid_word() {
        let h = TessBaseAPICreate();
        unsafe {
            if TessBaseAPIInit3(h, std::ptr::null(), c"eng".as_ptr()) != 0 {
                eprintln!("no eng.traineddata; skipped");
                TessBaseAPIDelete(h);
                return;
            }
            for (w, want) in [
                (c"the", 8),
                (c"The", 8),
                (c"hello!", 8),
                (c"don't", 8),
                (c"xqzv", 0),
                (c"123", 0),
                (c"", 0),
            ] {
                assert_eq!(TessBaseAPIIsValidWord(h, w.as_ptr()), want, "{w:?}");
            }
            TessBaseAPIDelete(h);
        }
    }
}
