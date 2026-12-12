//! Page-parallel `ProcessPages` (CLI `--jobs N`, `TESSEROXIDE_JOBS`): the pages of a multi-page TIFF or
//! of an image list are read and recognized by `N` workers (one in-page thread each when there are enough
//! pages), sharing the loaded model; the results are handed to the renderers **in page order** on the
//! calling thread, together with the messages each page would have written. The output files, stdout
//! and stderr are therefore byte-identical to the sequential run (Tesseract behaviour), only faster.
//!
//! Message order per page (as in `ProcessPagesMultipageTiff` / `ProcessPagesFileList` + `ProcessPage`):
//! "Page N" (TIFF) or the Leptonica read messages + "Page N : name" (list), the resolution warning, the
//! layout analysis messages, then "Error: ..." or the renderer output. Workers only *collect* these
//! messages; the calling thread writes them when the page is committed. Pages after a failing page are
//! discarded (their files may have been read ahead, nothing is written for them).
//!
//! Falls back to the sequential path when it cannot be exactly equivalent or would not help: a single
//! page, `tessedit_page_number`, PSM 0 (OSD only), PSM 1/12 without a loadable `osd.traineddata`
//! (the failure messages are per page), or `jobs == 1` (the default).
use super::adapter;
use super::leptread::{self, Lines};
use super::{PageSink, TessApi, err_msg, recognize_image, resolution_warning};
use crate::io;
use crate::osd::OsdCtx;
use crate::result::Page;
use std::sync::Arc;

/// `TESSEROXIDE_JOBS=N|auto` (default job count of every `TessApi`, e.g. for the C API / Python; the
/// CLI's `--jobs` overrides it). Unset or invalid: `None` (sequential).
pub fn jobs_from_env() -> Option<usize> {
    std::env::var("TESSEROXIDE_JOBS")
        .ok()
        .and_then(|v| crate::batch::parse_jobs(&v))
}

/// One input page of the batch.
pub(super) enum Item<'a> {
    /// a decoded page of a multi-page TIFF (0-based index)
    Tiff { index: usize, image: io::Image },
    /// a line of an image list (page number, file name); read by the worker
    List { page: usize, name: &'a [u8] },
}

/// Identity of a finished page (what the commit needs to write its messages).
enum Key<'a> {
    Tiff(usize),
    List(usize, &'a [u8]),
}

/// What a worker produced for a page (everything the sequential path would write is kept for the commit).
struct Done {
    /// Leptonica messages of reading the file (image list)
    lept: Lines,
    /// `None`: the file could not be read
    page: Option<Recognized>,
}

struct Recognized {
    /// the page image (`None` once dropped: the sink does not need it, see `PageSink::needs_image`)
    pix: Option<crate::Pix>,
    source: Option<Arc<adapter::SourceImage>>,
    /// `pixGetXRes`, 1 bpp input, file resolution
    xres: i32,
    binary: bool,
    file_dpi: i32,
    warning: Option<String>,
    layout: Vec<String>,
    result: crate::Result<Page>,
}

/// Plan of a batch run: workers, in-page threads per worker, PSM 1/12 OSD context.
pub(super) struct Plan {
    workers: usize,
    threads: usize,
    osd: Option<Arc<OsdCtx>>,
}

impl TessApi {
    /// Page-level parallel jobs for [`TessApi::process_pages`] (`ProcessPages`): 1 = sequential (default
    /// unless `TESSEROXIDE_JOBS` is set), 0 = auto ([`crate::batch::auto_jobs`]), N = up to N cores.
    /// Results are identical for every value.
    pub fn set_jobs(&mut self, jobs: usize) {
        self.jobs = jobs;
    }
    pub fn jobs(&self) -> usize {
        self.jobs
    }

    /// Whether `n` pages go through the parallel path (see the module doc), and how.
    pub(super) fn batch_plan(&mut self, n: usize) -> Option<Plan> {
        if self.jobs == 1
            || n < 2
            || self.me.is_none()
            || self.params().int("tessedit_page_number") >= 0
        {
            return None;
        }
        let psm = self.page_seg_mode();
        if psm == adapter::psm::OSD_ONLY {
            return None;
        }
        let osd = if psm == adapter::psm::AUTO_OSD || psm == adapter::psm::SPARSE_TEXT_OSD {
            // on success `osd_ctx_for_layout` writes nothing, and the context is the same for every page
            super::osd::load_osd_model(self.datapath.as_deref().unwrap_or_default()).ok()?;
            Some(self.osd_ctx_for_layout()?)
        } else {
            None
        };
        let (workers, threads) = crate::batch::plan(self.jobs, Some(n));
        // an explicit `--threads` (adapter::set_page_threads) is the per-worker budget
        let threads = adapter::page_threads_override().unwrap_or(threads);
        (workers >= 2).then_some(Plan {
            workers,
            threads,
            osd,
        })
    }

    /// Recognizes `items` with `plan` and commits them to `sink` in order (`ProcessPage` loop body).
    /// `tiff_name`: input name of the TIFF pages. `false` at the first failing page.
    pub(super) fn process_batch<'a>(
        &mut self,
        items: impl Iterator<Item = Item<'a>> + Send,
        plan: Plan,
        tiff_name: &[u8],
        sink: &mut dyn PageSink,
    ) -> bool {
        if self.charset_dirty {
            if let Some(m) = self.me_mut() {
                m.apply_charset_filter();
            }
            self.charset_dirty = false;
        }
        // shared read-only by the workers; dropped (Arc unique again) before returning
        let Some(me) = self.me.clone() else {
            return false;
        };
        let user_dpi = me.main_params().int("user_defined_dpi");
        let Plan {
            workers,
            threads,
            osd,
        } = plan;
        let keep_image = sink.needs_image();
        // the whole page (file reading / decoding too) runs within the worker's share of the cores
        let work = |_: usize, item: Item<'a>| -> (Key<'a>, Done) {
            crate::page::par::with_threads(threads, || {
                let mut lept = Lines::new();
                let (image, file, key, input_name) = match item {
                    Item::Tiff { index, image } => (Some(image), None, Key::Tiff(index), tiff_name),
                    Item::List { page, name } => match leptread::pix_read(name, &mut lept) {
                        Some((image, file)) => (
                            Some(image),
                            Some(Arc::new(file)),
                            Key::List(page, name),
                            name,
                        ),
                        None => (None, None, Key::List(page, name), name),
                    },
                };
                // ProcessPage: SetInputName(filename)
                let input_name = String::from_utf8_lossy(input_name);
                let page = image.map(|image| {
                    let (binary, xres, file_dpi) = (image.depth == 1, image.xres, image.yres);
                    let dpi = if user_dpi > 0 { user_dpi } else { file_dpi };
                    let warning = resolution_warning(me.main_params(), dpi);
                    let msgs = crate::page::lparams::Messages::default();
                    // an image over the recognition limits is refused before its pixels are converted; the decoded
                    // pixels are not kept twice while the page is recognized (SourceImage::split)
                    let split = adapter::check_page_size(me.main_params(), image.w, image.h)
                        .and_then(|()| adapter::SourceImage::split(image, file));
                    let (pix, source, result) = match split {
                        Ok((pix, src)) => {
                            let result = recognize_image(
                                &me,
                                &pix,
                                None,
                                dpi,
                                osd.clone(),
                                binary,
                                Some(threads),
                                &msgs,
                                &input_name,
                            );
                            if keep_image {
                                let s = src.unwrap_or_else(|p| p.rebuild(&pix));
                                (Some(pix), Some(Arc::new(s)), result)
                            } else {
                                (None, None, result)
                            }
                        }
                        Err(e) => (None, None, Err(e)),
                    };
                    Recognized {
                        pix,
                        source,
                        xres,
                        binary,
                        file_dpi,
                        warning,
                        layout: msgs.take(),
                        result,
                    }
                });
                (key, Done { lept, page })
            })
        };
        let window = crate::batch::page_window(workers, !keep_image);
        let ok = crate::batch::ordered_each(items, workers, window, work, |_, (key, done)| {
            self.commit(key, done, tiff_name, sink)
        });
        drop(me);
        ok
    }

    /// Writes one finished page exactly as the sequential loop would.
    fn commit(
        &mut self,
        key: Key<'_>,
        done: Done,
        tiff_name: &[u8],
        sink: &mut dyn PageSink,
    ) -> bool {
        let name = match key {
            Key::Tiff(index) => {
                // ProcessPagesMultipageTiff: more than one page (always in a batch)
                self.log(&format!("Page {}", index + 1));
                tiff_name
            }
            Key::List(page, name) => {
                for l in done.lept {
                    self.lept(&l);
                }
                if done.page.is_none() {
                    self.log_bytes(&[b"Image file ", name, b" cannot be read!"].concat());
                    return false;
                }
                self.log_bytes(&[format!("Page {page} : ").as_bytes(), name].concat());
                name
            }
        };
        let Some(r) = done.page else { return false };
        // ProcessPage: SetInputName + SetImage (+ the state process_page sets), then Recognize's messages
        match r.pix {
            Some(pix) => self.set_image(pix),
            None => self.clear(),
        }
        self.xres = r.xres;
        self.binary = r.binary;
        self.source = r.source;
        self.source_res = r.file_dpi;
        self.input_name = String::from_utf8_lossy(name).into_owned();
        if let Some(w) = &r.warning {
            self.log(w);
        }
        self.layout_msgs = r.layout;
        for m in &self.layout_msgs {
            self.log(m);
        }
        match r.result {
            Ok(p) => self.page = Some(p),
            Err(e) => {
                self.log(&format!("Error: {}", err_msg(&e)));
                return false;
            }
        }
        sink.add_image(self)
    }
}

/// One independent image for [`TessApi::recognize_images`].
pub enum ImageInput {
    /// image file (first page; the input name is the path)
    File(String),
    /// encoded image in memory (first page)
    Encoded(Vec<u8>),
    /// pixels (`SetImage`)
    Pix(crate::Pix),
}

/// A finished image of [`TessApi::recognize_images`] (its messages are written when it is committed).
struct ImageDone {
    msgs: Vec<String>,
    out: crate::Result<Vec<u8>>,
}

impl TessApi {
    /// Recognizes independent images in parallel (`jobs` cores, 0 = auto) and renders each one as its own
    /// `fmt` document: the same bytes as `set_image_*` + [`TessApi::render_document`] on a fresh API per
    /// image (what pytesseract-style calls do), but with one shared model and `jobs` images at a time.
    /// Results, and the messages written to stderr / `debug_file`, are in input order. Uses the current
    /// parameters (PSM, `user_defined_dpi`, ...); the API's own image and result are not changed. PSM 0
    /// (OSD only) has no recognition result and gives `Unsupported` for every image.
    pub fn recognize_images(
        &mut self,
        inputs: Vec<ImageInput>,
        fmt: adapter::OutputFormat,
        jobs: usize,
    ) -> Vec<crate::Result<Vec<u8>>> {
        let n = inputs.len();
        if self.me.is_none() {
            return (0..n)
                .map(|_| {
                    Err(crate::Error::InvalidInput(
                        "Please call Init before attempting to recognize".into(),
                    ))
                })
                .collect();
        }
        let psm = self.page_seg_mode();
        if psm == adapter::psm::OSD_ONLY {
            let m = "page segmentation mode 0 (OSD only) has no recognition result; use DetectOrientationScript / GetOsdText";
            return (0..n)
                .map(|_| Err(crate::Error::Unsupported(m.into())))
                .collect();
        }
        let osd = if psm == adapter::psm::AUTO_OSD || psm == adapter::psm::SPARSE_TEXT_OSD {
            self.osd_ctx_for_layout()
        } else {
            None
        };
        if self.charset_dirty {
            if let Some(m) = self.me_mut() {
                m.apply_charset_filter();
            }
            self.charset_dirty = false;
        }
        let Some(me) = self.me.clone() else {
            return vec![];
        };
        let params = me.main_params();
        let user_dpi = params.int("user_defined_dpi");
        let title = params.str("document_title").to_string();
        let datapath = self.datapath.clone();
        let (workers, threads) = crate::batch::plan(jobs, Some(n));
        let work = |_: usize, input: ImageInput| -> ImageDone {
            crate::page::par::with_threads(threads, || {
                let mut msgs = vec![];
                let loaded = match input {
                    ImageInput::File(path) => std::fs::read(&path)
                        .map_err(|e| crate::Error::Io {
                            path: path.clone(),
                            source: e,
                        })
                        .and_then(|b| first_page(&b))
                        .map(|l| (l, path)),
                    ImageInput::Encoded(b) => first_page(&b).map(|l| (l, String::new())),
                    ImageInput::Pix(p) => Ok((Loaded::Pix(p), String::new())),
                };
                let out = loaded.and_then(|(loaded, name)| {
                    let file_dpi = match &loaded {
                        Loaded::Page(image, _) => image.yres.max(0),
                        Loaded::Pix(_) => 0,
                    };
                    let dpi = if user_dpi > 0 { user_dpi } else { file_dpi };
                    msgs.extend(resolution_warning(params, dpi));
                    let (pix, source) = match loaded {
                        Loaded::Page(image, file) => {
                            adapter::check_page_size(params, image.w, image.h)?;
                            let p = adapter::page_from_image(image, file)?;
                            (p.pix, p.source)
                        }
                        Loaded::Pix(p) => {
                            let src = Arc::new(adapter::SourceImage::from_pix(&p));
                            (p, src)
                        }
                    };
                    let lm = crate::page::lparams::Messages::default();
                    // a file input is named by its path (`set_image_file`: SetInputName), the others have no name
                    let r = recognize_image(
                        &me,
                        &pix,
                        None,
                        dpi,
                        osd.clone(),
                        source.image.depth == 1,
                        Some(threads),
                        &lm,
                        &name,
                    );
                    msgs.extend(lm.take());
                    let page = r?;
                    let rp = adapter::RenderPage {
                        page: &page,
                        image_name: &name,
                        source: Some(&source),
                    };
                    adapter::render(fmt, &[rp], &title, params, datapath.as_deref())
                });
                ImageDone { msgs, out }
            })
        };
        let mut results = Vec::with_capacity(n);
        crate::batch::ordered_each(
            inputs.into_iter(),
            workers,
            crate::batch::page_window(workers, true),
            work,
            |_, d: ImageDone| {
                for m in &d.msgs {
                    self.log(m);
                }
                results.push(d.out);
                true
            },
        );
        results
    }
}

/// An [`ImageInput`] before its pixels are converted for recognition.
enum Loaded {
    /// decoded page; the bytes of a single-page file (for PDF embedding)
    Page(io::Image, Option<Arc<Vec<u8>>>),
    Pix(crate::Pix),
}

/// First page of an encoded image (as `set_image_bytes`).
fn first_page(bytes: &[u8]) -> crate::Result<Loaded> {
    match adapter::decode_first_page(bytes)? {
        Some((image, more)) => Ok(Loaded::Page(
            image,
            (!more).then(|| Arc::new(bytes.to_vec())),
        )),
        None => Err(crate::Error::Unsupported("unknown image format".into())),
    }
}
