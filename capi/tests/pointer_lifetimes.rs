//! The pointers returned by the C API stay valid for as long as with libtesseract 5.5.4: a later call
//! for the same or another text, `Clear`, a second `Init` and the deletion of an iterator do not free
//! them. Needs no model files: the tests use a small model built in [`model`].
//!
//! The text of a freed block often survives for a while, so reading it back proves little. The tests
//! compare pointers, and the allocator below clears every freed block and does not reuse the small ones:
//! a stale pointer reads an empty text in every run.

use std::alloc::{GlobalAlloc, Layout, System};
use std::ffi::{CStr, CString, c_char, c_int};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use tesseroxide_c::*;

struct ClearFreed;

#[global_allocator]
static ALLOCATOR: ClearFreed = ClearFreed;
/// Blocks freed with another size than they were allocated with.
static WRONG_SIZE: AtomicUsize = AtomicUsize::new(0);

/// Every block is preceded by a header that ends with its size.
fn with_header(l: Layout) -> (usize, Option<Layout>) {
    let head = l.align().max(16);
    (head, Layout::from_size_align(head + l.size(), head).ok())
}

unsafe impl GlobalAlloc for ClearFreed {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let (head, Some(full)) = with_header(l) else {
            return null_mut();
        };
        unsafe {
            let p = System.alloc(full);
            if p.is_null() {
                return p;
            }
            let p = p.add(head);
            p.cast::<usize>().sub(1).write(l.size());
            p
        }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe {
            let size = p.cast::<usize>().sub(1).read();
            if size != l.size() {
                WRONG_SIZE.fetch_add(1, SeqCst);
            }
            p.write_bytes(0, size);
            if size > 256
                && let (head, Some(full)) = with_header(l)
            {
                System.dealloc(p.sub(head), full);
            }
        }
    }
}

/// A `TessBaseAPI*`, deleted at the end of the test.
struct Api(*mut TessBaseAPI);

impl Api {
    /// With the model of [`model`], which [`tessdata`] offers as the languages `first` and `second`.
    fn new(language: &CStr) -> Api {
        let a = Api(TessBaseAPICreate());
        a.init(tessdata(), language);
        a
    }
    fn init(&self, dir: &CStr, language: &CStr) {
        let r = unsafe { TessBaseAPIInit3(self.0, dir.as_ptr(), language.as_ptr()) };
        assert_eq!(r, 0);
    }
    fn set(&self, name: &CStr, value: &CStr) {
        assert_eq!(
            unsafe { TessBaseAPISetVariable(self.0, name.as_ptr(), value.as_ptr()) },
            TRUE
        );
    }
    fn get(&self, name: &CStr) -> *const c_char {
        unsafe { TessBaseAPIGetStringVariable(self.0, name.as_ptr()) }
    }
    /// Recognizes [`image`]: one word, `LT))O`.
    fn recognize(&self) {
        let (img, w, h) = image();
        unsafe {
            TessBaseAPISetPageSegMode(self.0, PSM_RAW_LINE);
            TessBaseAPISetImage(self.0, img.as_ptr(), w, h, 1, w);
            TessBaseAPISetSourceResolution(self.0, 300);
            assert_eq!(TessBaseAPIRecognize(self.0, null_mut()), 0);
        }
    }
}

impl Drop for Api {
    fn drop(&mut self) {
        unsafe { TessBaseAPIDelete(self.0) };
    }
}

fn text(p: *const c_char) -> String {
    assert!(!p.is_null());
    unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_string()
}
fn texts(v: &[*const c_char]) -> Vec<String> {
    v.iter().map(|&p| text(p)).collect()
}

const ROWS: usize = 16;
/// The characters of the model; unichar id = index. The first three are in every Tesseract model.
const CHARS: [&str; 7] = [" ", "Joined", "|Broken|0|1", "L", "T", ")", "O"];
/// The network output for "no character" (CTC), as in Tesseract's own models.
const NO_CHAR: usize = 2;
/// `LT))O`
const IDS: [usize; 5] = [3, 4, 5, 5, 6];

/// Whether `row` of an image column of character `id` is dark. A column of [`NO_CHAR`] is light.
fn dark(id: usize, row: usize) -> bool {
    match CHARS[id] {
        "L" => true,
        "T" => row < ROWS / 2,
        ")" => (ROWS / 4..ROWS * 3 / 4).contains(&row),
        "O" => row >= ROWS / 2,
        _ => false,
    }
}

/// Grey image of [`IDS`]: six dark columns for each character and six light ones around it.
fn image() -> (Vec<u8>, c_int, c_int) {
    let w = 6 + 12 * IDS.len();
    let mut img = vec![255u8; w * ROWS];
    for (row, line) in img.chunks_mut(w).enumerate() {
        for (i, &id) in IDS.iter().enumerate() {
            if dark(id, row) {
                line[6 + 12 * i..][..6].fill(0);
            }
        }
    }
    (img, w as c_int, ROWS as c_int)
}

/// A data directory with [`model`] as `first.traineddata` and `second.traineddata`.
fn tessdata() -> &'static CStr {
    static DIR: OnceLock<CString> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = concat!(env!("CARGO_TARGET_TMPDIR"), "/pointer_lifetimes");
        std::fs::create_dir_all(dir).unwrap();
        for language in ["first", "second"] {
            std::fs::write(format!("{dir}/{language}.traineddata"), model()).unwrap();
        }
        CString::new(dir).unwrap()
    })
}

/// A traineddata file with an LSTM component only. The network has one output for each of [`CHARS`] and
/// compares every image column with their patterns ([`dark`]).
fn model() -> Vec<u8> {
    fn ints(out: &mut Vec<u8>, v: &[i32]) {
        v.iter()
            .for_each(|i| out.extend_from_slice(&i.to_le_bytes()));
    }
    fn string(out: &mut Vec<u8>, s: &str) {
        ints(out, &[s.len() as i32]);
        out.extend_from_slice(s.as_bytes());
    }
    // Network::Serialize: type, training, backprop, flags, inputs, outputs, weights, name
    fn layer(out: &mut Vec<u8>, kind: u8, inputs: usize, outputs: usize, name: &str) {
        out.extend_from_slice(&[kind, 0, 0]);
        ints(out, &[0, inputs as i32, outputs as i32, 0]);
        string(out, name);
    }
    let outputs = CHARS.len();
    let mut m = vec![];
    layer(&mut m, 9, ROWS, outputs, "Series");
    ints(&mut m, &[3]);
    layer(&mut m, 1, ROWS, 1, "Input");
    ints(&mut m, &[1, ROWS as i32, 0, 1, 0]); // batch, height, width, depth, loss
    layer(&mut m, 10, 1, ROWS, "Reconfig");
    ints(&mut m, &[1, ROWS as i32]); // a column becomes one step
    layer(&mut m, 22, ROWS, outputs, "Softmax");
    m.push(128); // float weights: one row per output, bias last
    ints(&mut m, &[outputs as i32, ROWS as i32 + 1]);
    m.extend_from_slice(&0f64.to_le_bytes());
    for id in 0..outputs {
        // a dark pixel is -1, a light one 1; space and "Joined" are never read
        let weight = |row| if dark(id, row) { -2.0 } else { 2.0 };
        let bias = if id < NO_CHAR { -100.0 } else { 0.0 };
        for w in (0..ROWS).map(weight).chain([bias]) {
            m.extend_from_slice(&f64::to_le_bytes(w));
        }
    }
    m.extend_from_slice(format!("{}\n", CHARS.len()).as_bytes());
    for (id, c) in CHARS.iter().enumerate() {
        let c = if id == 0 { "NULL" } else { c };
        let line = format!("{c} 0 0,255,0,255,0,0,0,0,0,0 Common {id} 10 {id} {c}\n");
        m.extend_from_slice(line.as_bytes());
    }
    string(&mut m, "[1,16,0,1S1,16O1c7]");
    ints(&mut m, &[0, 0, 0, NO_CHAR as i32]); // flags, iterations, null character
    m.extend_from_slice(&[0; 12]); // training rates

    // 24 components: the LSTM is number 17, the others are absent
    let mut file = 24u32.to_le_bytes().to_vec();
    for i in 0..24 {
        let offset: i64 = if i == 17 { 4 + 24 * 8 } else { -1 };
        file.extend_from_slice(&offset.to_le_bytes());
    }
    file.extend(m);
    file
}

#[test]
fn unichar_texts_stay_valid() {
    let a = Api::new(c"first");
    let get = || IDS.map(|id| unsafe { TessBaseAPIGetUnichar(a.0, id as c_int) });
    let p = get();
    assert_eq!(texts(&p), ["L", "T", ")", ")", "O"]);
    assert_eq!(p[2], p[3]);

    a.set(c"tessedit_char_blacklist", c"xyz");
    a.recognize();
    unsafe { TessBaseAPIClear(a.0) };
    a.init(tessdata(), c"first");
    assert_eq!(get(), p);
    assert_eq!(texts(&p), ["L", "T", ")", ")", "O"]);
}

#[test]
fn api_texts_stay_valid() {
    let a = Api::new(c"first");
    a.set(c"tessedit_char_whitelist", c"LTO)");
    unsafe { TessBaseAPISetInputName(a.0, c"page.png".as_ptr()) };
    let get = || unsafe {
        [
            a.get(c"tessedit_char_whitelist"),
            TessBaseAPIGetDatapath(a.0),
            TessBaseAPIGetInitLanguagesAsString(a.0),
            TessBaseAPIGetInputName(a.0),
        ]
    };
    let p = get();
    assert_eq!(get(), p);
    a.recognize();
    unsafe { TessBaseAPIClear(a.0) };
    assert_eq!(get(), p);
    let dir = text(p[1]);
    assert_eq!(texts(&p), ["LTO)", &dir, "first", "page.png"]);

    // other texts do not replace the earlier ones; the input name is still the same
    let other = CString::new(format!("{}/.", tessdata().to_str().unwrap())).unwrap();
    a.init(&other, c"second");
    a.set(c"tessedit_char_whitelist", c"L");
    let q = get();
    let other = text(q[1]);
    assert_ne!(dir, other);
    assert_eq!(texts(&q), ["L", &other, "second", "page.png"]);
    assert_eq!(texts(&p), ["LTO)", &dir, "first", "page.png"]);
    assert_eq!(p[3], q[3]);
}

/// Tesseract's global parameters are static objects: their texts outlive the API object.
#[test]
fn global_variable_outlives_the_api() {
    let a = Api::new(c"first");
    a.set(c"document_title", c"A title");
    let p = [a.get(c"document_title"), a.get(c"classify_font_name")];
    assert_eq!(a.get(c"document_title"), p[0]);
    drop(a);
    assert_eq!(texts(&p), ["A title", "UnknownFont"]);
}

/// The language names and the choices point into the loaded model in Tesseract, not into the iterators.
#[test]
fn iterator_texts_outlive_the_iterators() {
    let a = Api::new(c"first");
    a.recognize();
    let (mut languages, mut choices) = (vec![], vec![]);
    unsafe {
        let it = TessBaseAPIGetIterator(a.0);
        let copy = TessResultIteratorCopy(it);
        languages.push(TessResultIteratorWordRecognitionLanguage(copy));
        TessResultIteratorDelete(copy);
        loop {
            languages.push(TessResultIteratorWordRecognitionLanguage(it));
            let ci = TessResultIteratorGetChoiceIterator(it);
            choices.push(TessChoiceIteratorGetUTF8Text(ci));
            assert_eq!(
                TessChoiceIteratorGetUTF8Text(ci),
                choices[choices.len() - 1]
            );
            TessChoiceIteratorDelete(ci);
            if TessResultIteratorNext(it, RIL_SYMBOL) == FALSE {
                break;
            }
        }
        TessResultIteratorDelete(it);
        TessBaseAPIClear(a.0);
    }
    assert_eq!(texts(&choices), ["L", "T", ")", ")", "O"]);
    assert_eq!(choices[2], choices[3]);
    assert_eq!(texts(&languages), ["first"; 6]);
    assert_eq!(languages, [languages[0]; 6]);
}

/// Unlike in Tesseract an iterator owns its page and can be used after the API object is deleted.
#[test]
fn iterators_outlive_the_api() {
    let a = Api::new(c"first");
    a.recognize();
    unsafe {
        let it = TessBaseAPIGetIterator(a.0);
        let ci = TessResultIteratorGetChoiceIterator(it);
        let p = [
            TessResultIteratorWordRecognitionLanguage(it),
            TessChoiceIteratorGetUTF8Text(ci),
        ];
        drop(a);
        TessResultIteratorDelete(it);
        assert_eq!(texts(&p), ["first", "L"]);
        assert_eq!(TessChoiceIteratorGetUTF8Text(ci), p[1]);
        TessChoiceIteratorDelete(ci);
    }
}

#[test]
fn renderer_texts() {
    let base = CString::new(concat!(env!("CARGO_TARGET_TMPDIR"), "/renderer_texts")).unwrap();
    let title = |r| text(unsafe { TessResultRendererTitle(r) });
    unsafe {
        let r = TessTextRendererCreate(base.as_ptr());
        let next = TessTsvRendererCreate(base.as_ptr());
        TessResultRendererInsert(r, next);
        assert_eq!(
            TessResultRendererBeginDocument(r, c"A title".as_ptr()),
            TRUE
        );
        // starting the chain again with its own title must not free the title while it is being read
        for own in [r, next] {
            let p = TessResultRendererTitle(own);
            TessResultRendererEndDocument(r);
            TessResultRendererBeginDocument(r, p);
            assert_eq!([title(r), title(next)], ["A title"; 2]);
            assert_eq!(TessResultRendererTitle(own), p);
        }
        TessResultRendererBeginDocument(r, c"Another".as_ptr());
        assert_eq!([title(r), title(next)], ["Another"; 2]);
        TessResultRendererEndDocument(r);

        // a string literal in Tesseract: outlives the renderer
        let p = [r, next].map(|r| TessResultRendererExtention(r));
        TessDeleteResultRenderer(r);
        assert_eq!(texts(&p), ["txt", "tsv"]);
    }
}

/// The caller owns these results and may change them before `TessDelete*` gets them back.
#[test]
fn changed_results_can_be_deleted() {
    let a = Api::new(c"first");
    a.recognize();
    unsafe {
        let t = TessBaseAPIGetUTF8Text(a.0);
        assert_eq!(text(t), "LT))O\n");
        *t.add(2) = 0;
        assert_eq!(text(t), "LT");
        TessDeleteText(t);

        let conf = TessBaseAPIAllWordConfidences(a.0);
        assert!(*conf >= 0 && *conf.add(1) == -1);
        *conf = -1;
        TessDeleteIntArray(conf);

        let langs = TessBaseAPIGetLoadedLanguagesAsVector(a.0);
        assert_eq!(text(*langs), "first");
        **langs = 0;
        TessDeleteTextArray(langs);

        TessDeleteText(null());
        TessDeleteTextArray(null_mut());
        TessDeleteIntArray(null());
    }
    assert_eq!(WRONG_SIZE.load(SeqCst), 0);
}

/// Pages in three orientations, the script names read after the last one. Skipped without
/// osd.traineddata.
#[test]
fn script_names_stay_valid() {
    let a = Api(TessBaseAPICreate());
    if unsafe { TessBaseAPIInit3(a.0, null(), c"osd".as_ptr()) } != 0 {
        eprintln!("no osd.traineddata; skipped");
        return;
    }
    let page = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../tests/data/uzn/phototest.tif"
    );
    let page = tesseroxide::io::read_images(page).unwrap()[0].to_pix();
    let tesseroxide::image::Pix::Gray(g) = page else {
        panic!("not a grey image")
    };
    // clockwise by 90 degrees
    let turn = |g: &tesseroxide::preprocess::Gray| {
        let data = (0..g.w)
            .flat_map(|x| (0..g.h).rev().map(move |y| y * g.w + x))
            .map(|i| g.data[i])
            .collect();
        tesseroxide::preprocess::Gray {
            w: g.h,
            h: g.w,
            data,
        }
    };
    let pages = [turn(&g), turn(&turn(&g)), g];
    let mut scripts = vec![];
    for g in &pages {
        let (w, h) = (g.w as c_int, g.h as c_int);
        let mut script = null();
        unsafe {
            TessBaseAPISetImage(a.0, g.data.as_ptr(), w, h, 1, w);
            assert_eq!(
                TessBaseAPIDetectOrientationScript(
                    a.0,
                    null_mut(),
                    null_mut(),
                    &mut script,
                    null_mut()
                ),
                TRUE
            );
        }
        scripts.push(script);
    }
    unsafe { TessBaseAPIClear(a.0) };
    assert_eq!(texts(&scripts), ["Latin"; 3]);
    assert_eq!(scripts, [scripts[0]; 3]);
}
