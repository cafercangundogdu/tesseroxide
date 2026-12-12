// Derived from Tesseract OCR 5.5.3, with its 5.5.4 changes (https://github.com/tesseract-ocr/tesseract),
// Apache License, Version 2.0: src/api/baseapi.cpp, src/tesseract.cpp, src/api/renderer.cpp
//   (C) Copyright 2006, Google Inc.
//   (C) Copyright 1992, Hewlett-Packard Ltd.
//   (C) Copyright 2011, Google Inc.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 1.

//! `TessBaseAPI::ProcessPages` (ProcessPagesInternal / ProcessPagesFileList / ProcessPagesMultipageTiff /
//! ProcessPage) and the CLI `PreloadRenderers` + `TessResultRenderer` chain: output files are opened while
//! the renderer is set up (empty file), the document header is written after the first image is read (before
//! reading it in the image list), pages are appended as a stream; on error what was written so far stays. Image read
//! errors carry Leptonica's messages (see [`super::leptread`]).
use super::TessApi;
use super::adapter::{self, OutputFormat, Params, SourceImage};
use super::leptread::{self, Lines};
use crate::io::{self, ImageFormat};
use crate::render::{self, PageInput, RenderOptions, Renderer};
use std::io::Write;
use std::sync::Arc;

/// The `TessResultRenderer` chain (as given to ProcessPages): `BeginDocument` / `AddImage` / `EndDocument`.
pub trait PageSink {
    fn begin_document(&mut self, _api: &mut TessApi) -> bool {
        true
    }
    fn add_image(&mut self, api: &mut TessApi) -> bool;
    fn end_document(&mut self, _api: &mut TessApi) -> bool {
        true
    }
    /// Whether `add_image` reads the page image (`TessApi::image` / `source`) and not only the recognition
    /// result. The page-parallel batch mode drops the pixels of finished pages early when it is `false`
    /// (less memory while pages wait to be committed in order).
    fn needs_image(&self) -> bool {
        true
    }
}

/// Sink for shutdown (only `AddImage`).
struct FnSink<'f>(&'f mut dyn FnMut(&TessApi) -> bool);
impl PageSink for FnSink<'_> {
    fn add_image(&mut self, api: &mut TessApi) -> bool {
        (self.0)(api)
    }
}

/// Tesseract renderer chain: `renderers[0]`, then those added in reverse order (`insert`).
pub struct Chain(pub Vec<DocumentWriter>);
impl PageSink for Chain {
    fn begin_document(&mut self, api: &mut TessApi) -> bool {
        let title = api.params().str("document_title").to_string();
        let params = api.main_params().clone();
        let dd = api.datapath.clone();
        let mut ok = true;
        for d in &mut self.0 {
            ok &= d.begin_with(&title, &params, dd.as_deref());
        }
        ok
    }
    fn add_image(&mut self, api: &mut TessApi) -> bool {
        let params = api.main_params().clone();
        // On an empty page (block_list_ empty) Recognize does not set `recognition_done_`: GetUTF8Text/GetBoxText
        // (txt, makebox, unlv) recognize again and the layout analysis messages are written again.
        let empty = api.page().is_some_and(|p| p.blocks.is_empty());
        let mut ok = true;
        for d in &mut self.0 {
            if empty
                && matches!(
                    d.format,
                    OutputFormat::Txt | OutputFormat::Box | OutputFormat::Unlv
                )
            {
                for m in api.layout_msgs.clone() {
                    api.log(&m);
                }
            }
            ok &= d.add_page(api, &params);
        }
        ok
    }
    fn end_document(&mut self, api: &mut TessApi) -> bool {
        let params = api.main_params().clone();
        let mut ok = true;
        for d in &mut self.0 {
            ok &= d.end(&params);
        }
        ok
    }
    /// only the PDF renderer embeds the image
    fn needs_image(&self) -> bool {
        self.0.iter().any(|d| d.format == OutputFormat::Pdf)
    }
}

/// A page that has been read
struct ReadPage {
    image: io::Image,
    file: Option<Arc<Vec<u8>>>,
}

impl TessApi {
    /// Leptonica / `fprintf(stderr)` line: to stderr, regardless of `debug_file`.
    pub(crate) fn lept(&self, line: &[u8]) {
        let mut l = Vec::with_capacity(line.len() + 1);
        l.extend_from_slice(line);
        l.push(b'\n');
        super::write_stderr(&l);
    }

    fn lept_lines(&self, lines: Lines) {
        for l in lines {
            self.lept(&l);
        }
    }

    /// Primary language's parameters (or the pre-Init ones)
    pub(crate) fn main_params(&self) -> &Params {
        self.me.as_ref().map_or(&self.pre, |m| m.main_params())
    }

    /// `PreloadRenderers` logic: the output formats opened from the parameters. txt if none.
    pub fn requested_formats(&self) -> Vec<OutputFormat> {
        let mut v: Vec<OutputFormat> = OutputFormat::ALL
            .iter()
            .filter(|(_, p)| self.params().bool(p))
            .map(|(f, _)| *f)
            .collect();
        if v.is_empty() {
            v.push(OutputFormat::Txt);
        }
        v
    }

    /// `ProcessPages(filename, NULL, 0, renderer)`: each page is recognized and `on_page` is called (at that point this
    /// API's `page()` / `image()` / `input_name()` show that page). If `on_page` returns false it stops.
    /// If the return is `false`, the caller prints "Error during processing.".
    pub fn process_pages_with(
        &mut self,
        filename: &str,
        on_page: &mut dyn FnMut(&TessApi) -> bool,
    ) -> bool {
        self.process_pages_sink(filename, &mut FnSink(on_page))
    }

    /// CLI path (`PreloadRenderers` + `ProcessPages`): `outputs` = list of (format, outputbase)
    /// (`stdout`/`-` = standard output). For an output file that cannot be opened the Tesseract message is written; if no
    /// renderer remains it returns success without doing any work (like Tesseract).
    pub fn process_pages(&mut self, filename: &str, outputs: &[(OutputFormat, String)]) -> bool {
        let mut rs: Vec<DocumentWriter> = vec![];
        let mut error = false;
        for (f, base) in outputs {
            if *f == OutputFormat::Txt
                && error
                && rs.is_empty()
                && !self.params().bool("tessedit_create_txt")
            {
                // the txt added only if no other output was requested; not added when there is an error
                continue;
            }
            let d = DocumentWriter::new(*f, base);
            if d.happy() {
                rs.push(d);
            } else {
                self.log(&format!(
                    "Error, could not create {} output file: {}",
                    f.name(),
                    d.open_error()
                ));
                if *f != OutputFormat::Txt {
                    error = true;
                }
            }
        }
        if rs.is_empty() {
            return true;
        }
        // renderers[0]->insert(renderers[r]): the root, then those added in reverse order
        let mut chain = vec![rs.remove(0)];
        chain.extend(rs.into_iter().rev());
        self.process_pages_sink(filename, &mut Chain(chain))
    }

    /// `ProcessPagesInternal`
    pub fn process_pages_sink(&mut self, filename: &str, sink: &mut dyn PageSink) -> bool {
        let stdin = filename == "stdin" || filename == "-";
        let mut out = Lines::new();
        let data = if stdin {
            let mut b = vec![];
            if std::io::Read::read_to_end(&mut std::io::stdin(), &mut b).is_err() {
                return false;
            }
            b
        } else {
            match std::fs::read(filename) {
                Ok(b) => b,
                Err(e) => {
                    self.lept(
                        format!(
                            "Error, cannot read input file {filename}: {}",
                            super::io_strerror(&e)
                        )
                        .as_bytes(),
                    );
                    return false;
                }
            }
        };
        crate::memprof::mark("read file");
        // format detection: findFileFormat on the file (shorter than 12 bytes: "truncated file"), buffer on stdin
        let format = if stdin {
            leptread::find_format_buffer(&data)
        } else {
            leptread::find_format_stream(&data, &mut out)
        };
        self.lept_lines(std::mem::take(&mut out));
        if format == ImageFormat::Unknown {
            // image list: C string (up to the first NUL)
            let n = data.iter().position(|&c| c == 0).unwrap_or(data.len());
            return self.process_pages_file_list(&data[..n], sink);
        }
        let want = self.params().int("tessedit_page_number");
        if format.is_tiff() {
            if !sink.begin_document(self) {
                return false;
            }
            // Pages are decoded one at a time as the loop reaches them (one page ahead: whether the file has more
            // than one readable page decides the "Page N" lines and the direct PDF embedding of a single page).
            // The page where reading stops: the reason is printed when the loop reaches it.
            let mut it = io::TiffPages::new(&data);
            let first = it.next();
            // "Page 1" is printed if there is a second directory, readable or not
            let chained = it.has_next();
            let second = if first.is_some() { it.next() } else { None };
            crate::memprof::mark("decode");
            let mut report_stop = true;
            if stdin && first.is_none() && !leptread::tiff_opens(&data) {
                // the first page could not be read: the loop ends, the document closes empty (success like Tesseract)
                self.lept_lines(leptread::tiff_mem_open_failure(&data));
                report_stop = false;
            }
            let multi = second.is_some();
            let file = (first.is_some() && !multi).then(|| Arc::new(data.clone()));
            // page-parallel (`--jobs`; never with `tessedit_page_number`): same output, committed in page order.
            // The plan only needs the page count to share out the threads: the directory count (an upper bound
            // of the readable pages, >= 2 here) avoids decoding the document twice.
            if want < 0
                && multi
                && let Some(plan) = self.batch_plan(io::tiff_directory_count(&data).max(2))
            {
                let items = first
                    .into_iter()
                    .chain(second)
                    .chain(it.by_ref())
                    .enumerate()
                    .map(|(index, image)| super::batch::Item::Tiff { index, image });
                if !self.process_batch(items, plan, filename.as_bytes(), sink) {
                    return false;
                }
            } else {
                for (i, image) in first
                    .into_iter()
                    .chain(second)
                    .chain(it.by_ref())
                    .enumerate()
                {
                    if want >= 0 && i != want as usize {
                        continue;
                    }
                    if (want < 0 && chained) || i > 0 {
                        self.log(&format!("Page {}", i + 1));
                    }
                    if !self.process_page(
                        ReadPage {
                            image,
                            file: file.clone(),
                        },
                        filename.as_bytes(),
                        sink,
                    ) {
                        return false;
                    }
                    if want >= 0 {
                        // the pages after it are not read
                        report_stop = false;
                        break;
                    }
                }
            }
            if report_stop {
                let lines = it.stop_lines(usize::try_from(want).ok());
                self.lept_lines(lines.into_iter().map(String::into_bytes).collect());
            }
        } else {
            // "Fail early if we can, before producing any output"
            let img = if stdin {
                leptread::pix_read_mem(&data, &mut out)
            } else {
                leptread::pix_read(filename.as_bytes(), &mut out).map(|(i, _)| i)
            };
            self.lept_lines(std::mem::take(&mut out));
            let Some(image) = img else { return false };
            crate::memprof::mark("decode");
            if !sink.begin_document(self) {
                return false;
            }
            if !self.process_page(
                ReadPage {
                    image,
                    file: Some(Arc::new(data)),
                },
                filename.as_bytes(),
                sink,
            ) {
                return false;
            }
        }
        sink.end_document(self)
    }

    /// `ProcessPagesFileList` (from a buffer)
    fn process_pages_file_list(&mut self, text: &[u8], sink: &mut dyn PageSink) -> bool {
        let mut lines: Vec<&[u8]> = text.split(|&c| c == b'\n').collect();
        if lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        if lines.is_empty() {
            return false;
        }
        let want = self.params().int("tessedit_page_number");
        let mut page = want.max(0) as usize;
        if !sink.begin_document(self) {
            return false;
        }
        if want < 0
            && let Some(plan) = self.batch_plan(lines.len())
        {
            // page-parallel (`--jobs`): files are read by the workers, committed in list order
            let items = lines
                .iter()
                .enumerate()
                .map(|(page, l)| super::batch::Item::List {
                    page,
                    name: list_name(l),
                });
            if !self.process_batch(items, plan, b"", sink) {
                return false;
            }
            return sink.end_document(self);
        }
        while page < lines.len() {
            let name = list_name(lines[page]);
            let mut out = Lines::new();
            let r = leptread::pix_read(name, &mut out);
            self.lept_lines(out);
            let Some((image, file)) = r else {
                self.log_bytes(&[b"Image file ", name, b" cannot be read!"].concat());
                return false;
            };
            self.log_bytes(&[format!("Page {page} : ").as_bytes(), name].concat());
            if !self.process_page(
                ReadPage {
                    image,
                    file: Some(Arc::new(file)),
                },
                name,
                sink,
            ) {
                return false;
            }
            if want >= 0 {
                break;
            }
            page += 1;
        }
        sink.end_document(self)
    }

    /// `ProcessPage`: `SetInputName` + `SetImage` + `Recognize` + `renderer->AddImage`.
    fn process_page(&mut self, p: ReadPage, name: &[u8], sink: &mut dyn PageSink) -> bool {
        // the previous page's images are no longer needed: release them before converting this one
        self.clear();
        self.source_res = p.image.yres;
        self.input_name = String::from_utf8_lossy(name).into_owned();
        let r = if !self.osd_only_sink() {
            self.set_page_image(p.image, p.file)
                .inspect(|()| crate::memprof::mark("to_pix"))
                .and_then(|()| self.recognize().map(|_| ()))
        } else if let Some(m) = super::osd::too_large(p.image.w, p.image.h) {
            // FindLines fails
            self.threshold_warning();
            self.log(&m);
            return false;
        } else {
            self.set_decoded_image(p.image, p.file)
        };
        if let Err(e) = r {
            self.log(&format!("Error: {}", super::err_msg(&e)));
            return false;
        }
        crate::memprof::mark("recognize");
        let ok = sink.add_image(self);
        crate::memprof::mark("render");
        ok
    }

    /// CLI `--psm 2` (tesseract.cpp `main`, `PSM_AUTO_ONLY` branch): `pixRead` (first page only),
    /// `SetImage` (no `SetInputName`), `AnalyseLayout`, and `PageIterator::Orientation` of the first block
    /// printed with `tprintf`. No renderer is set up and no output file is written. Returns the exit
    /// code: 2 if Leptonica cannot read the image, 1 if `AnalyseLayout` returns null (layout analysis
    /// failed or the page has no blocks), otherwise 0.
    pub fn process_auto_only(&mut self, filename: &str) -> u8 {
        let mut out = Lines::new();
        let img = leptread::pix_read(filename.as_bytes(), &mut out);
        self.lept_lines(out);
        let Some((image, _)) = img else {
            super::errln!("Leptonica can't process input file: {filename}");
            return 2;
        };
        self.clear();
        self.source_res = image.yres;
        self.input_name.clear();
        // AnalyseLayout: FindLines with the API's page segmentation mode (normally 2: layout only)
        let r = self.set_page_image(image, None);
        let first = match r.and_then(|()| self.recognize_uncached(true)) {
            Ok(page) => page.blocks.first().map(|b| {
                (
                    b.orientation,
                    b.writing_direction,
                    b.textline_order,
                    b.deskew_angle,
                )
            }),
            Err(e) => {
                self.log(&format!("Error: {}", super::err_msg(&e)));
                return 1;
            }
        };
        let Some((orientation, direction, order, deskew_angle)) = first else {
            return 1;
        };
        self.log(&format!(
            "Orientation: {}\nWritingDirection: {}\nTextlineOrder: {}\nDeskew angle: {:.4}",
            orientation as i32, direction as i32, order as i32, deskew_angle as f64
        ));
        0
    }

    /// PSM 0: `ProcessPage` does not recognize (the OSD renderer computes it itself).
    fn osd_only_sink(&self) -> bool {
        self.page_seg_mode() == adapter::psm::OSD_ONLY
    }
}

/// Image name of a list line: `snprintf(pagename, MAX_PATH=4096)` + `chomp_string`.
fn list_name(line: &[u8]) -> &[u8] {
    let mut name = &line[..line.len().min(4095)];
    while let [rest @ .., b'\r' | b'\n'] = name {
        name = rest;
    }
    name
}

/// `fflush` after every write (`TessResultRenderer::AppendData`).
struct Flushing<W: Write>(W);
impl<W: Write> Write for Flushing<W> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.write_all(b)?;
        self.0.flush()?;
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// A single output document (Tesseract `TessResultRenderer`): the file is opened when it is set up (`fopen("wb")`),
/// document header / pages / document trailer are written as a stream.
pub struct DocumentWriter {
    pub format: OutputFormat,
    pub outputbase: String,
    pub title: String,
    /// the opened output (switches to it when the renderer is set up)
    out: Option<Box<dyn Write>>,
    open_err: String,
    renderer: Option<Box<dyn Renderer>>,
    happy: bool,
    begun: bool,
    imagenum: usize,
}

impl DocumentWriter {
    /// Renderer constructor: opens `outputbase.<extension>` (or stdout).
    pub fn new(format: OutputFormat, outputbase: &str) -> DocumentWriter {
        let mut d = DocumentWriter {
            format,
            outputbase: outputbase.to_string(),
            title: String::new(),
            out: None,
            open_err: String::new(),
            renderer: None,
            happy: true,
            begun: false,
            imagenum: 0,
        };
        if d.is_stdout() {
            d.out = Some(Box::new(Flushing(std::io::stdout())));
        } else {
            match std::fs::File::create(format!("{}.{}", d.outputbase, format.extension())) {
                Ok(f) => d.out = Some(Box::new(Flushing(f))),
                Err(e) => {
                    d.happy = false;
                    d.open_err = super::io_strerror(&e);
                }
            }
        }
        d
    }
    /// `happy()`: the output could be opened and there was no write error.
    pub fn happy(&self) -> bool {
        self.happy
    }
    /// If it could not be opened, the `strerror` text.
    pub fn open_error(&self) -> &str {
        &self.open_err
    }
    pub fn is_begun(&self) -> bool {
        self.begun
    }
    /// Number of pages added (`imagenum`).
    pub fn image_count(&self) -> usize {
        self.imagenum
    }
    pub fn is_stdout(&self) -> bool {
        self.outputbase == "-" || self.outputbase == "stdout"
    }

    /// `BeginDocument(title)` deferred: the document header is written with the first page (the parameters are known then).
    pub fn begin(&mut self, title: &str) {
        self.title = title.to_string();
        self.begun = true;
        self.imagenum = 0;
    }

    /// `BeginDocument(title)`: the document header is written immediately.
    pub fn begin_with(&mut self, title: &str, params: &Params, datadir: Option<&str>) -> bool {
        self.begin(title);
        self.start(params, datadir)
    }

    /// Sets up the renderer and writes the document header (once).
    fn start(&mut self, params: &Params, datadir: Option<&str>) -> bool {
        if !self.happy {
            return false;
        }
        if self.renderer.is_some() {
            return true;
        }
        let Some(f) = self.format.format() else {
            // no UNLV (legacy)
            self.happy = false;
            return false;
        };
        let Some(out) = self.out.take() else {
            return false;
        };
        let opts = RenderOptions::from_params(params);
        let mut r = render::renderer(f, out, &opts, datadir.map(std::path::Path::new));
        let ok = r.begin_document(&self.title).is_ok();
        self.renderer = Some(r);
        if !ok {
            self.happy = false;
        }
        ok
    }

    /// `AddImage(api)`: writes the API's last recognition result. `false` if there is no result or it cannot be produced.
    pub fn add_page(&mut self, api: &TessApi, params: &Params) -> bool {
        if !self.happy {
            return false;
        }
        if !self.begun {
            self.begin("");
        }
        if !self.start(params, api.datapath.as_deref()) {
            return false;
        }
        let Some(p) = api.page() else { return false };
        // the image is needed only for PDF
        let src: Option<Arc<SourceImage>> = if self.format == OutputFormat::Pdf {
            api.source_for_render()
        } else {
            None
        };
        // a source rebuilt for this call is not shared: its pixels move into the PDF image
        let pdf = src.map(|s| {
            Arc::try_unwrap(s).map_or_else(|s| s.pdf_image(), SourceImage::into_pdf_image)
        });
        let input = PageInput {
            page: p,
            input_name: Some(api.input_name()),
            image: pdf.as_ref(),
        };
        self.imagenum += 1;
        let r = self.renderer.as_mut().unwrap();
        r.add_page(&input).is_ok()
    }

    /// `EndDocument()`.
    pub fn end(&mut self, params: &Params) -> bool {
        if !self.happy {
            return false;
        }
        if !self.begun {
            return true;
        }
        self.begun = false;
        if !self.start(params, None) {
            return false;
        }
        let ok = self.renderer.as_mut().unwrap().end_document().is_ok();
        self.happy &= ok;
        ok
    }
}
