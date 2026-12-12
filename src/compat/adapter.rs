//! **INTEGRATION POINTS** — the SINGLE place where the Tesseract-compatible front ends (CLI `tesseroxide`,
//! C ABI `capi/`, Python `python/`) connect to the rest of the engine. The signatures are the front ends' contract.
//!
//! | point | connected module |
//! |---|---|
//! | parameters, config files, `-c` | `params::Params` (633 parameters) |
//! | [`load_languages`] / [`load_language_bytes`] | `multilang::MultiEngine` (`-l a+b`, white/black list, user dictionaries) |
//! | [`decode_image`] | `io::decode` (PNG, JPEG, multi-page TIFF, BMP, PNM, GIF, WebP) |
//! | [`recognize_page`] | `page::api::recognize_page_multi` (PSM 1–13; 1/12 with OSD context) |
//! | `TessApi::detect_orientation_script` (compat/osd.rs) | `osd` (PSM 0, legacy `osd.traineddata`) |
//! | [`render()`](fn@render) / [`render_single`] | `render::render_document` / `render::page_text` |
//!
//! PSM 0 produces no recognition (only the OSD text).
use crate::error::{Error, Result};
use crate::io;
use crate::multilang::MultiEngine;
use crate::netinput::Pix;
use crate::params;
pub use crate::params::Params;
use crate::render::{self, Format, PageInput, RenderOptions, pdf::PdfImage};
use crate::result::Page;
use std::path::Path;
use std::sync::Arc;

// ============================================================ 1-2. parameters + model loading

/// Loads the `-l a+b+c` languages from `datadir` (`Tesseract::init_tesseract`): language config, `configs`
/// (config file names), `vars` (`-c name=value`; `--oem` arrives here as `tessedit_ocr_engine_mode`).
/// Returns: the engine (`None` if no language could be loaded) + the messages Tesseract would write to stderr.
pub fn load_languages(
    datadir: &str,
    langs: &str,
    configs: &[String],
    vars: &[(String, String)],
) -> (Option<MultiEngine>, Vec<String>) {
    match MultiEngine::load_logged(Path::new(datadir), langs, configs, vars) {
        Ok(mut m) => {
            let w = std::mem::take(&mut m.warnings);
            (Some(m), w)
        }
        Err((e, mut msgs)) => {
            // the messages of the languages that could not be loaded (in order), then the final error
            msgs.push(super::err_msg(&e));
            (None, msgs)
        }
    }
}

/// From a single in-memory traineddata (Tesseract `Init(data, data_size, language, ...)`). Messages as in
/// 5.5.4: `Init` passes the *language* as the datapath (`datapath = data_size == 0 ? data : language`),
/// so `CCUtil::main_setup` makes the data directory `<language>/` (with its TESSDATA_PREFIX warning) and
/// `init_tesseract_lang_data` names `<language>/<language>.traineddata` in its failure lines
/// (`crate::multilang::load_failure_messages`). A buffer `TessdataManager::LoadMemBuffer` cannot parse
/// leaves the manager unloaded, so `TessdataManager::Init` reads that path from disk instead.
pub fn load_language_bytes(
    lang: &str,
    data: &[u8],
    configs: &[String],
    vars: &[(String, String)],
) -> std::result::Result<(MultiEngine, Vec<String>), Vec<String>> {
    let dd = crate::tessdata::resolve(Some(lang).filter(|l| !l.is_empty()));
    let mut warn = dd.warnings;
    let lang = if lang.is_empty() { "eng" } else { lang };
    let path = std::path::PathBuf::from(format!("{}{lang}.traineddata", dd.path));
    let file;
    let data = if crate::model::split_traineddata(data).is_ok() {
        data
    } else {
        match std::fs::read(&path) {
            Ok(b) => {
                file = b;
                &file[..]
            }
            Err(_) => {
                warn.push(format!("Error opening data file {}", path.display()));
                warn.push(format!("Failed loading language '{lang}'"));
                return Err(super::with_tessdata_hint(warn));
            }
        }
    };
    let (p, w) = params::lang_params(data, None, None, configs, vars);
    warn.extend(w);
    let oem = p.int("tessedit_ocr_engine_mode");
    let r = params::load_engine(data, "", &p).and_then(|(engine, w)| {
        warn.extend(w);
        let us = params::lstm_unicharset_ext(data, &engine)?;
        Ok(MultiEngine::from_engines(vec![(
            lang.to_string(),
            engine,
            p,
            us,
        )]))
    });
    match r {
        Ok(m) => Ok((m, warn)),
        Err(e) => {
            warn.extend(crate::multilang::load_failure_messages(
                data, &path, lang, oem, &e,
            ));
            Err(super::with_tessdata_hint(warn))
        }
    }
}

// ============================================================ 3. image reading

/// Original image for PDF output (the Tesseract `GetInputImage` source) and the file bytes.
#[derive(Debug)]
pub struct SourceImage {
    /// Leptonica `pixRead` equivalent
    pub image: io::Image,
    /// input file (for embedding a single-page JPEG/PNG directly into the PDF)
    pub file: Option<Arc<Vec<u8>>>,
}

impl SourceImage {
    /// `render::pdf::PdfImage` (with the SetImage conversions applied)
    pub fn pdf_image(&self) -> PdfImage {
        PdfImage::new(&self.image, self.file.as_ref().map(|f| f.to_vec()))
    }

    /// [`SourceImage::pdf_image`] consuming the source: the pixels are moved, not copied, when Tesseract's
    /// SetImage keeps the image as is.
    pub fn into_pdf_image(self) -> PdfImage {
        let converted = match self.image.tesseract_input_cow() {
            std::borrow::Cow::Owned(o) => Some(o),
            std::borrow::Cow::Borrowed(_) => None,
        };
        let file = self
            .file
            .map(|f| Arc::try_unwrap(f).unwrap_or_else(|a| (*a).clone()));
        PdfImage {
            pix: converted.unwrap_or(self.image),
            file,
        }
    }

    /// Image built from a raw buffer/`Pix` (no file): 8 bpp gray or 32 bpp RGB.
    pub fn from_pix(p: &Pix) -> SourceImage {
        let image = match p {
            Pix::Gray(g) => io::Image::from_raster(g.w, g.h, 8, g.data.clone()),
            Pix::Rgb(c) => io::Image::from_words(
                c.w,
                c.h,
                c.data
                    .chunks_exact(3)
                    .map(|q| ((q[0] as u32) << 24) | ((q[1] as u32) << 16) | ((q[2] as u32) << 8))
                    .collect(),
            ),
        };
        SourceImage { image, file: None }
    }
}

/// One page of an image file.
pub struct DecodedPage {
    /// the image Tesseract sees for recognition (`Image::to_pix`)
    pub pix: Pix,
    /// y resolution in the file (dpi; 0 if unknown)
    pub dpi: i32,
    pub source: Arc<SourceImage>,
}

/// Decodes the in-memory file (`io::decode`; all pages for TIFF). `Ok(None)` = not a known image
/// format (Tesseract counts that as an image list).
pub fn decode_image(bytes: &[u8]) -> Result<Option<Vec<DecodedPage>>> {
    if io::detect_format(bytes) == io::ImageFormat::Unknown {
        return Ok(None);
    }
    let imgs = io::decode(bytes)?;
    let file = if imgs.len() == 1 {
        Some(Arc::new(bytes.to_vec()))
    } else {
        None
    };
    imgs.into_iter()
        .map(|image| page_from_image(image, file.clone()))
        .collect::<Result<_>>()
        .map(Some)
}

/// Page from a decoded image (`file`: bytes of a single-page file, for direct PDF embedding). An error if the
/// recognition image would be too large (see `Image::try_to_pix`).
pub fn page_from_image(image: io::Image, file: Option<Arc<Vec<u8>>>) -> Result<DecodedPage> {
    Ok(DecodedPage {
        pix: image.try_to_pix()?,
        dpi: image.yres,
        source: Arc::new(SourceImage { image, file }),
    })
}

/// The first page of an in-memory image file and whether the file has more than one page (`None`: unknown
/// format; the error of the first page otherwise). TIFF pages after the second are not decoded.
pub fn decode_first_page(bytes: &[u8]) -> Result<Option<(io::Image, bool)>> {
    let format = io::detect_format(bytes);
    if format == io::ImageFormat::Unknown {
        return Ok(None);
    }
    if format.is_tiff() {
        let mut it = io::TiffPages::new(bytes);
        return match it.next() {
            Some(first) => Ok(Some((first, it.next().is_some()))),
            // the first page's error
            None => io::decode_first(bytes).map(|_| None),
        };
    }
    Ok(Some((io::decode_first(bytes)?, false)))
}

/// What the PDF renderer needs of a source image that was given away to the recognition [`Pix`]
/// ([`SourceImage::split`]): the header (no pixels), the alpha byte of the 32 bpp pixels and the file bytes.
#[derive(Debug)]
pub struct PixBackedSource {
    header: io::Image,
    alpha: u8,
    file: Option<Arc<Vec<u8>>>,
}

impl PixBackedSource {
    /// The original image, rebuilt from the recognition image `pix` (identical pixels; see [`SourceImage::split`]).
    pub fn rebuild(&self, pix: &Pix) -> SourceImage {
        let h = &self.header;
        let mut image = match pix {
            Pix::Gray(g) if h.depth == 8 => io::Image::from_raster(g.w, g.h, 8, g.data.clone()),
            Pix::Gray(g) => io::Image::from_words(
                g.w,
                g.h,
                g.data
                    .iter()
                    .map(|&v| (v as u32 * 0x0101_0100) | self.alpha as u32)
                    .collect(),
            ),
            Pix::Rgb(c) => io::Image::from_words(
                c.w,
                c.h,
                c.data
                    .chunks_exact(3)
                    .map(|q| {
                        (q[0] as u32) << 24
                            | (q[1] as u32) << 16
                            | (q[2] as u32) << 8
                            | self.alpha as u32
                    })
                    .collect(),
            ),
        };
        (image.spp, image.cmap, image.xres, image.yres, image.format) =
            (h.spp, h.cmap.clone(), h.xres, h.yres, h.format);
        SourceImage {
            image,
            file: self.file.clone(),
        }
    }
}

impl SourceImage {
    /// Splits a decoded page into the recognition image and its source without keeping the pixels twice when
    /// the source can be rebuilt exactly from the recognition image: 8 bpp gray without palette (the same
    /// bytes; the buffer is moved, not copied) and 32 bpp RGB (spp 3, no palette) whose alpha bytes are all
    /// equal. Otherwise (palette, 1/2/4/16 bpp, alpha channel) the source is kept as decoded. An error if the
    /// recognition image would be too large (see `Image::try_to_pix`).
    pub fn split(
        image: io::Image,
        file: Option<Arc<Vec<u8>>>,
    ) -> Result<(Pix, std::result::Result<SourceImage, PixBackedSource>)> {
        let alpha = match (image.depth, image.spp, &image.cmap) {
            (8, _, None) => Some(0),
            (32, 3, None) => {
                let w = image.words();
                let a = w.first().map_or(0, |&v| v as u8);
                w.iter().all(|&v| v as u8 == a).then_some(a)
            }
            _ => None,
        };
        Ok(match alpha {
            Some(alpha) => {
                let header = image.header_only();
                (
                    image.try_into_pix()?,
                    Err(PixBackedSource {
                        header,
                        alpha,
                        file,
                    }),
                )
            }
            None => (image.try_to_pix()?, Ok(SourceImage { image, file })),
        })
    }
}

// ============================================================ 4. page recognition

/// Page segmentation mode numbers (Tesseract `PageSegMode`).
pub mod psm {
    pub const OSD_ONLY: i32 = 0;
    pub const AUTO_OSD: i32 = 1;
    pub const AUTO_ONLY: i32 = 2;
    pub const AUTO: i32 = 3;
    pub const SINGLE_BLOCK: i32 = 6;
    pub const SINGLE_LINE: i32 = 7;
    pub const SPARSE_TEXT: i32 = 11;
    pub const SPARSE_TEXT_OSD: i32 = 12;
    pub const RAW_LINE: i32 = 13;
    pub const COUNT: i32 = 14;
}

/// Number of threads for in-page line recognition (the result is independent of the count, byte-identical to
/// a serial run). `TESSEROXIDE_THREADS=n` > `OMP_THREAD_LIMIT=n` (Tesseract's OpenMP limit; the common
/// setting for 1 thread per process in batch jobs) > default: number of cores, at most [`DEFAULT_MAX_THREADS`]
/// (hybrid Linux CPUs: at most the number of physical P-cores). `TESSEROXIDE_PIN` (see
/// [`crate::platform`]) optionally restricts placement.
///
/// Inside an explicit thread budget ([`crate::page::par::with_threads`], e.g. a `--jobs` batch worker,
/// whose share of the cores is `jobs / workers`) that budget is returned instead, so that work started
/// there (image decoding) does not oversubscribe the machine.
pub fn page_threads() -> usize {
    if let Some(n) = crate::page::par::scoped_threads() {
        return n;
    }
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let d = *N.get_or_init(|| {
        crate::platform::apply_caller_placement();
        let env = |k: &str| {
            std::env::var(k)
                .ok()
                .and_then(|v| v.trim().parse::<usize>().ok())
                .filter(|&n| n > 0)
        };
        env("TESSEROXIDE_THREADS")
            .or_else(|| env("OMP_THREAD_LIMIT"))
            .unwrap_or_else(|| {
                // Hybrid CPUs: at most one thread per physical P-core. Page layout is half serial and
                // the parallel parts gain nothing past ~4-8 threads; E-core / SMT-sibling threads only
                // add stragglers (i9-14900K PSM 3, 38 pages: 8 threads on P 2.28 s, 16 on P+HT 2.25 s,
                // 32 on P+E 2.59-2.66 s).
                let topo = crate::platform::cpu_topology();
                let cap = if topo.is_hybrid() {
                    topo.perf_phys.len().clamp(1, DEFAULT_MAX_THREADS)
                } else {
                    DEFAULT_MAX_THREADS
                };
                std::thread::available_parallelism()
                    .map_or(1, |n| n.get())
                    .min(cap)
            })
    });
    page_threads_override().unwrap_or(d)
}

static THREADS_OVERRIDE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Fixes the in-page thread budget for the whole process (CLI `--threads N`), above the environment
/// variables of [`page_threads`]; also the per-worker budget of page batches (`--jobs`). 0 = policy.
pub fn set_page_threads(n: usize) {
    THREADS_OVERRIDE.store(n, std::sync::atomic::Ordering::Relaxed);
}

/// The value set by [`set_page_threads`], if any.
pub fn page_threads_override() -> Option<usize> {
    Some(THREADS_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed)).filter(|&n| n > 0)
}

/// Default thread cap (see [`page_threads`]).
pub const DEFAULT_MAX_THREADS: usize = 8;

/// Recognition result.
pub struct Recognized {
    pub page: Page,
}

/// PSM values supported in this version (all of them; 0/1/12 require `osd.traineddata`).
pub fn psm_supported(p: i32) -> bool {
    (0..=13).contains(&p)
}

/// The size limits of [`recognize_page`]. Checked before the pixels of a whole page are converted: a file of a few
/// hundred kilobytes can hold an image whose conversion takes gigabytes.
pub fn check_page_size(p: &Params, w: usize, h: usize) -> Result<()> {
    crate::page::api::check_size(w, h, p.line_options().max_input_pixels)
}

/// Recognizes a page (or a `SetRectangle` region); PSM and the other settings come from the main language's
/// parameters (`PageOptions::from_params`). `dpi`: source resolution (0 = unknown).
/// `osd`: PSM 1/12 orientation and script detection context (`None`: no OSD). `binary`: input is 1 bpp (not thresholded).
/// `messages`: the layout analysis `tprintf` messages (in Tesseract order) are appended here.
/// `input_name`: `SetInputName` (UNLV zone file lookup, see [`crate::page::uzn`]).
pub fn recognize_page(
    m: &MultiEngine,
    img: &Pix,
    dpi: i32,
    osd: Option<Arc<crate::osd::OsdCtx>>,
    binary: bool,
    messages: Option<crate::page::lparams::Messages>,
    input_name: Option<&str>,
) -> Result<Recognized> {
    let mut opt = crate::page::api::PageOptions::from_params(m.main_params(), dpi);
    opt.threads = page_threads();
    opt.osd = osd;
    opt.messages = messages;
    opt.input_name = input_name.map(str::to_string);
    opt.threshold.binary_input = binary;
    recognize_with(m, img, opt)
}

/// [`recognize_page`] with an explicit in-page thread budget instead of [`page_threads`]: used by the
/// page-parallel batch mode (`compat::batch`), whose workers each get a fixed share of the cores.
pub fn recognize_page_threads(
    m: &MultiEngine,
    img: &Pix,
    dpi: i32,
    osd: Option<Arc<crate::osd::OsdCtx>>,
    binary: bool,
    messages: Option<crate::page::lparams::Messages>,
    threads: usize,
    input_name: Option<&str>,
) -> Result<Recognized> {
    let mut opt = crate::page::api::PageOptions::from_params(m.main_params(), dpi);
    opt.threads = threads.max(1);
    opt.osd = osd;
    opt.messages = messages;
    opt.input_name = input_name.map(str::to_string);
    opt.threshold.binary_input = binary;
    recognize_with(m, img, opt)
}

/// `TessBaseAPI::Recognize`: PSM 2 (`PSM_AUTO_ONLY`) only means "no recognition" on the `ProcessPage` /
/// `AnalyseLayout` path; `Recognize` itself recognizes, and PSM 2 and 3 are the same mode for every
/// `PSM_*_ENABLED` predicate (publictypes.h), so it runs as PSM 3 here. The page engine's own PSM 2 is
/// the layout-only result ([`analyse_layout_page`]).
fn recognize_with(
    m: &MultiEngine,
    img: &Pix,
    mut opt: crate::page::api::PageOptions,
) -> Result<Recognized> {
    if opt.psm == psm::AUTO_ONLY {
        opt.psm = psm::AUTO;
    }
    let page = crate::page::api::recognize_page_multi(m, crate::ImageRef::from(img), &opt)?;
    Ok(Recognized { page })
}

/// `TessBaseAPI::AnalyseLayout` (`FindLines` without recognition) with the main language's PSM: blocks
/// with their orientation (PSM 2: layout-only page; another PSM, which the CLI `--psm 2` branch can meet
/// when a config file set the mode, gives the blocks of a normal recognition).
pub fn analyse_layout_page(
    m: &MultiEngine,
    img: &Pix,
    dpi: i32,
    binary: bool,
    messages: Option<crate::page::lparams::Messages>,
) -> Result<Recognized> {
    let mut opt = crate::page::api::PageOptions::from_params(m.main_params(), dpi);
    opt.threads = page_threads();
    opt.messages = messages;
    opt.threshold.binary_input = binary;
    let page = crate::page::api::recognize_page_multi(m, crate::ImageRef::from(img), &opt)?;
    Ok(Recognized { page })
}

// ============================================================ 5. output renderers

/// Tesseract renderers (CLI config names: txt, tsv, hocr, alto, page, pdf, makebox, lstmbox, wordstrbox).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputFormat {
    Hocr,
    Alto,
    PageXml,
    Tsv,
    Pdf,
    Unlv,
    LstmBox,
    Box,
    WordStrBox,
    Txt,
}

impl OutputFormat {
    /// `PreloadRenderers` order and the parameter that enables each one.
    pub const ALL: [(OutputFormat, &'static str); 10] = [
        (OutputFormat::Hocr, "tessedit_create_hocr"),
        (OutputFormat::Alto, "tessedit_create_alto"),
        (OutputFormat::PageXml, "tessedit_create_page_xml"),
        (OutputFormat::Tsv, "tessedit_create_tsv"),
        (OutputFormat::Pdf, "tessedit_create_pdf"),
        (OutputFormat::Unlv, "tessedit_write_unlv"),
        (OutputFormat::LstmBox, "tessedit_create_lstmbox"),
        (OutputFormat::Box, "tessedit_create_boxfile"),
        (OutputFormat::WordStrBox, "tessedit_create_wordstrbox"),
        (OutputFormat::Txt, "tessedit_create_txt"),
    ];
    /// File extension (`outputbase.<ext>`).
    pub fn extension(self) -> &'static str {
        match self.format() {
            Some(f) => f.extension(),
            None => "unlv",
        }
    }
    /// `render::Format` equivalent (no UNLV).
    pub fn format(self) -> Option<Format> {
        Some(match self {
            OutputFormat::Hocr => Format::Hocr,
            OutputFormat::Alto => Format::Alto,
            OutputFormat::PageXml => Format::PageXml,
            OutputFormat::Tsv => Format::Tsv,
            OutputFormat::Pdf => Format::Pdf,
            OutputFormat::Unlv => return None,
            OutputFormat::LstmBox => Format::LstmBox,
            OutputFormat::Box => Format::Box,
            OutputFormat::WordStrBox => Format::WordStrBox,
            OutputFormat::Txt => Format::Txt,
        })
    }
    /// The name Tesseract uses in its error message ("Error, could not create {name} output file").
    pub fn name(self) -> &'static str {
        match self {
            OutputFormat::Hocr => "hOCR",
            OutputFormat::Alto => "ALTO",
            OutputFormat::PageXml => "PAGE",
            OutputFormat::Tsv => "TSV",
            OutputFormat::Pdf => "PDF",
            OutputFormat::Unlv => "UNLV",
            OutputFormat::LstmBox => "LSTM BOX",
            OutputFormat::Box => "BOX",
            OutputFormat::WordStrBox => "WordStr BOX",
            OutputFormat::Txt => "TXT",
        }
    }
}

/// One page of the document (renderer input).
pub struct RenderPage<'a> {
    pub page: &'a Page,
    /// Tesseract `SetInputName` (hOCR/ALTO/PAGE headers, PDF)
    pub image_name: &'a str,
    /// original image for PDF
    pub source: Option<&'a SourceImage>,
}

fn unsupported(fmt: OutputFormat) -> Error {
    Error::Unsupported(format!("{} output is not implemented", fmt.name()))
}

/// Renders the whole document in a single format (BeginDocument + AddImage* + EndDocument). `params`: the
/// main language's parameters; `datadir`: search path for the PDF font (`pdf.ttf`).
pub fn render(
    fmt: OutputFormat,
    pages: &[RenderPage<'_>],
    title: &str,
    params: &Params,
    datadir: Option<&str>,
) -> Result<Vec<u8>> {
    let f = fmt.format().ok_or_else(|| unsupported(fmt))?;
    let opts = RenderOptions::from_params(params);
    let pdf: Vec<Option<PdfImage>> = pages
        .iter()
        .map(|p| {
            if f == Format::Pdf {
                p.source.map(|s| s.pdf_image())
            } else {
                None
            }
        })
        .collect();
    let inputs: Vec<PageInput<'_>> = pages
        .iter()
        .zip(&pdf)
        .map(|(p, img)| PageInput {
            page: p.page,
            input_name: Some(p.image_name),
            image: img.as_ref(),
        })
        .collect();
    render::render_document(f, &inputs, title, &opts, datadir.map(Path::new)).map_err(|e| {
        Error::Io {
            path: String::new(),
            source: e,
        }
    })
}

/// Output of a single page (API `GetUTF8Text` / `GetTSVText(page)` / `GetHOCRText(page)` / `GetAltoText(page)` ...);
/// `page_number` is 0-based. `Unsupported` for PDF and UNLV.
pub fn render_single(
    fmt: OutputFormat,
    page: &RenderPage<'_>,
    page_number: usize,
    params: &Params,
) -> Result<String> {
    let f = fmt.format().ok_or_else(|| unsupported(fmt))?;
    let opts = RenderOptions::from_params(params);
    let input = PageInput {
        page: page.page,
        input_name: Some(page.image_name),
        image: None,
    };
    render::page_text(f, &input, page_number as i32, &opts).ok_or_else(|| unsupported(fmt))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The limit is Tesseract's, not the lower default of the Rust API.
    #[test]
    fn page_size_limit() {
        let p = Params::new();
        assert!(check_page_size(&p, 7016, 9933).is_ok()); // A3 at 600 dpi
        assert!(check_page_size(&p, 32767, 32767).is_ok());
        assert!(check_page_size(&p, 32768, 1).is_err());
        assert!(check_page_size(&p, 1, 32768).is_err());
        assert_eq!(crate::Options::default().max_input_pixels, 50_000_000);
    }
}
