// Derived from Tesseract OCR 5.5.3, with its 5.5.4 changes (https://github.com/tesseract-ocr/tesseract),
// Apache License, Version 2.0: src/tesseract.cpp
//   (C) Copyright 1992, Hewlett-Packard Ltd.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 1.

//! `tesseroxide` — command line compatible with Tesseract 5.5 (port of src/tesseract.cpp `ParseArgs` / `main1`).
//!
//! ```text
//! tesseroxide imagename|imagelist|stdin outputbase|stdout [options...] [configfile...]
//! ```
//! Options, output file names (`outputbase.txt` ...), `stdout`, image lists, config files,
//! stderr messages and exit codes are identical to Tesseract's; the differences:
//! - no legacy engine: `--oem 0/2` falls back to LSTM with a warning, `--help-oem` says so, `--print-fonts-table` is absent;
//! - OSD: with `--psm 0` (`-l osd`, `outputbase.osd`) and with 1/12 `osd.traineddata` (see `crate::osd`);
//! - parameters: all are accepted; a warning names those set to another value than the default although tesseroxide
//!   does not implement them (`Params::ignored`, docs/parameters.md); training modes and UNLV output are errors;
//! - during the transition only the PSM / image / output formats supported by `adapter` work
//!   (bkz. `crate::compat::adapter`).
use crate::compat::adapter::psm;
use crate::compat::{self, TessApi};
use std::process::ExitCode;

const PSM_HELP: &str = "Page segmentation modes (PSM):
  0|osd_only                Orientation and script detection (OSD) only.
  1|auto_osd                Automatic page segmentation with OSD.
  2|auto_only               Automatic page segmentation, but no OSD, or OCR. (not implemented)
  3|auto                    Fully automatic page segmentation, but no OSD. (Default)
  4|single_column           Assume a single column of text of variable sizes.
  5|single_block_vert_text  Assume a single uniform block of vertically aligned text.
  6|single_block            Assume a single uniform block of text.
  7|single_line             Treat the image as a single text line.
  8|single_word             Treat the image as a single word.
  9|circle_word             Treat the image as a single word in a circle.
 10|single_char             Treat the image as a single character.
 11|sparse_text             Sparse text. Find as much text as possible in no particular order.
 12|sparse_text_osd         Sparse text with OSD.
 13|raw_line                Raw line. Treat the image as a single text line,
                            bypassing hacks that are Tesseract-specific.
";

const OEM_HELP: &str = "OCR Engine modes (OEM):
  0|tesseract_only          Legacy engine only.
  1|lstm_only               Neural nets LSTM engine only.
  2|tesseract_lstm_combined Legacy + LSTM engines.
  3|default                 Default, based on what is available.
";

/// As in Tesseract's default build. Its note that the OSD modes are disabled is printed only by builds without
/// the legacy engine, where PSM 0/1/12 do not work; here they do.
fn print_help_for_psm() {
    print!("{PSM_HELP}");
}

fn print_help_for_oem() {
    print!("{OEM_HELP}");
    println!("\nNOTE: tesseroxide has no legacy engine; OEM 0 and 2 fall back to 1 (LSTM).");
}

fn print_help_message(p: &str) {
    print!(
        "Usage:
  {p} --help | --help-extra | --version
  {p} --list-langs
  {p} imagename outputbase [options...] [configfile...]

OCR options:
  -l LANG[+LANG]        Specify language(s) used for OCR.
NOTE: These options must occur before any configfile.

Single options:
  --help                Show this help message.
  --help-extra          Show extra help for advanced users.
  --version             Show version information.
  --list-langs          List available languages for tesseract engine.
"
    );
}

fn print_help_extra(p: &str) {
    print!(
        "Usage:
  {p} --help | --help-extra | --help-psm | --help-oem | --version
  {p} --list-langs [--tessdata-dir PATH]
  {p} --print-parameters [options...] [configfile...]
  {p} imagename|imagelist|stdin outputbase|stdout [options...] [configfile...]

OCR options:
  --tessdata-dir PATH   Specify the location of tessdata path.
  --user-words PATH     Specify the location of user words file.
  --user-patterns PATH  Specify the location of user patterns file.
  --dpi VALUE           Specify DPI for input image.
  --loglevel LEVEL      Specify logging level. LEVEL can be
                        ALL, TRACE, DEBUG, INFO, WARN, ERROR, FATAL or OFF
                        (tesseroxide: accepted, no effect).
  -l LANG[+LANG]        Specify language(s) used for OCR.
  -c VAR=VALUE          Set value for config variables.
                        Multiple -c arguments are allowed.
  --psm PSM|NUM         Specify page segmentation mode.
  --oem OEM|NUM         Specify OCR Engine mode.
  --jobs N|auto         Recognize the pages of a multi-page TIFF or image list in
                        N parallel jobs (tesseroxide; default 1 or $TESSEROXIDE_JOBS,
                        auto = physical cores). Output is identical for every N.
  --threads N           Threads per page (tesseroxide; default $TESSEROXIDE_THREADS,
                        $OMP_THREAD_LIMIT or the cores, at most 8; with --jobs:
                        jobs / pages). Output is identical for every N.
NOTE: These options must occur before any configfile.

"
    );
    print_help_for_psm();
    println!();
    print_help_for_oem();
    print!(
        "
Single options:
  -h, --help            Show minimal help message.
  --help-extra          Show extra help for advanced users.
  --help-psm            Show page segmentation modes.
  --help-oem            Show OCR Engine modes.
  -v, --version         Show version information.
  --list-langs          List available languages for tesseract engine.
  --print-parameters    Print tesseract parameters.
"
    );
}

fn print_version_info() {
    println!("tesseract {}", compat::version_string());
    println!(
        " tesseroxide {} (Rust port of the Tesseract LSTM engine; no Leptonica, no legacy engine)",
        env!("CARGO_PKG_VERSION")
    );
    // Image codecs compiled in (no C library is linked). Tesseract lists Leptonica's libraries here; the
    // first line stays the version line that pytesseract and other tools parse.
    println!(
        "  JPEG (libjpeg-turbo 3 port) : TIFF (libtiff 4.7.2 port, zlib 1.2.12 inflate port) : JPEG 2000 (OpenJPEG 2.5.4 port) : BMP, PNM (Leptonica 1.87 port)"
    );
    println!("  Rust crates: png : gif : image-webp : ruzstd (TIFF ZSTD) : lzma-rs (TIFF LZMA)");
    if cfg!(target_arch = "aarch64") {
        println!(" Found NEON");
    } else if cfg!(any(target_arch = "x86_64", target_arch = "x86")) {
        #[cfg(any(target_arch = "x86_64", target_arch = "x86"))]
        {
            if std::arch::is_x86_feature_detected!("avx512vnni") {
                println!(" Found AVX512VNNI");
            }
            if std::arch::is_x86_feature_detected!("avx2") {
                println!(" Found AVX2");
            }
            if std::arch::is_x86_feature_detected!("fma") {
                println!(" Found FMA");
            }
            if std::arch::is_x86_feature_detected!("sse4.1") {
                println!(" Found SSE4.1");
            }
        }
    }
}

fn string_to_psm(s: &str) -> i32 {
    const NAMES: [&str; 14] = [
        "osd_only",
        "auto_osd",
        "auto_only",
        "auto",
        "single_column",
        "single_block_vert_text",
        "single_block",
        "single_line",
        "single_word",
        "circle_word",
        "single_char",
        "sparse_text",
        "sparse_text_osd",
        "raw_line",
    ];
    if let Some(i) = NAMES.iter().position(|n| *n == s) {
        return i as i32;
    }
    match s.parse::<i32>() {
        Ok(v) if (0..14).contains(&v) && v.to_string() == s => v,
        _ => -1,
    }
}

fn string_to_oem(s: &str) -> i32 {
    match s {
        "0" | "tesseract_only" => 0,
        "1" | "lstm_only" => 1,
        "2" | "tesseract_lstm_combined" => 2,
        "3" | "default" => 3,
        _ => -1,
    }
}

fn check_arg_values(v: i32, mode: &str, count: i32) -> bool {
    if v < 0 || v >= count {
        println!(
            "Invalid {mode} value, please enter a symbolic {mode} value or a number between 0-{}",
            count - 1
        );
        return false;
    }
    true
}

#[derive(Default)]
struct Args {
    lang: Option<String>,
    image: Option<String>,
    outputbase: Option<String>,
    datapath: Option<String>,
    dpi: i32,
    list_langs: bool,
    print_parameters: bool,
    vars: Vec<(String, String)>,
    configs: Vec<String>,
    psm: i32,
    oem: i32,
    /// `--jobs` (tesseroxide extension; `None` = `TESSEROXIDE_JOBS` or 1)
    jobs: Option<usize>,
    /// `--threads` (tesseroxide extension; `None` = `compat::adapter::page_threads` policy)
    threads: Option<usize>,
}

/// `ParseArgs`: `Err(())` = exit code 1 (message printed); there is no `Ok(None)` — help etc. use `noocr`.
fn parse_args(argv: &[String]) -> Result<(Args, bool), ExitCode> {
    let prog = argv.first().map_or("tesseroxide", |s| s.as_str());
    let mut a = Args {
        psm: psm::AUTO,
        oem: 3,
        ..Args::default()
    };
    let mut noocr = false;
    let n = argv.len();
    let mut i = 1;
    while i < n && (a.outputbase.is_none() || argv[i].starts_with('-')) {
        let arg = argv[i].as_str();
        let has_next = i + 1 < n;
        if a.image.is_some() && a.outputbase.is_none() {
            a.outputbase = Some(arg.to_string());
        } else if arg == "-h" || arg == "--help" {
            print_help_message(prog);
            noocr = true;
        } else if arg == "--help-extra" {
            print_help_extra(prog);
            noocr = true;
        } else if arg == "--help-psm" {
            print_help_for_psm();
            noocr = true;
        } else if arg == "--help-oem" {
            print_help_for_oem();
            noocr = true;
        } else if arg == "-v" || arg == "--version" {
            print_version_info();
            noocr = true;
        } else if arg == "-l" && has_next {
            a.lang = Some(argv[i + 1].clone());
            i += 1;
        } else if arg == "--tessdata-dir" && has_next {
            a.datapath = Some(argv[i + 1].clone());
            i += 1;
        } else if arg == "--dpi" && has_next {
            a.dpi = atoi(&argv[i + 1]);
            i += 1;
        } else if arg == "--loglevel" && has_next {
            i += 1;
            if ![
                "ALL", "TRACE", "DEBUG", "INFO", "WARN", "ERROR", "FATAL", "OFF",
            ]
            .contains(&argv[i].as_str())
            {
                eprintln!("Error, unsupported --loglevel {}", argv[i]);
                return Err(ExitCode::FAILURE);
            }
        } else if arg == "--user-words" && has_next {
            a.vars.push(("user_words_file".into(), argv[i + 1].clone()));
            i += 1;
        } else if arg == "--user-patterns" && has_next {
            a.vars
                .push(("user_patterns_file".into(), argv[i + 1].clone()));
            i += 1;
        } else if arg == "--list-langs" {
            noocr = true;
            a.list_langs = true;
        } else if arg == "--psm" && has_next {
            let p = string_to_psm(&argv[i + 1]);
            if !check_arg_values(p, "PSM", psm::COUNT) {
                return Err(ExitCode::FAILURE);
            }
            a.psm = p;
            i += 1;
        } else if arg == "--oem" && has_next {
            let o = string_to_oem(&argv[i + 1]);
            if !check_arg_values(o, "OEM", 4) {
                return Err(ExitCode::FAILURE);
            }
            a.oem = o;
            i += 1;
        } else if arg == "--jobs" && has_next {
            // tesseroxide extension (Tesseract would reject it as an unknown argument)
            match crate::batch::parse_jobs(&argv[i + 1]) {
                Some(j) => a.jobs = Some(j),
                None => {
                    eprintln!(
                        "Error, invalid --jobs value '{}' (a positive number or auto)",
                        argv[i + 1]
                    );
                    return Err(ExitCode::FAILURE);
                }
            }
            i += 1;
        } else if arg == "--threads" && has_next {
            // tesseroxide extension (in-page thread budget)
            match argv[i + 1].trim().parse::<usize>() {
                Ok(t) if t > 0 => a.threads = Some(t),
                _ => {
                    eprintln!(
                        "Error, invalid --threads value '{}' (a positive number)",
                        argv[i + 1]
                    );
                    return Err(ExitCode::FAILURE);
                }
            }
            i += 1;
        } else if arg == "--print-parameters" {
            noocr = true;
            a.print_parameters = true;
        } else if arg == "-c" && has_next {
            let s = &argv[i + 1];
            match s.find('=') {
                Some(p) => a.vars.push((s[..p].to_string(), s[p + 1..].to_string())),
                None => {
                    // Tesseract: std::invalid_argument -> main() "exception: ..."
                    eprintln!("exception: Missing '=' in configvar assignment");
                    return Err(ExitCode::FAILURE);
                }
            }
            i += 1;
        } else if a.image.is_none() {
            a.image = Some(arg.to_string());
        } else {
            eprintln!("Error, unknown command line argument '{arg}'");
            return Err(ExitCode::FAILURE);
        }
        i += 1;
    }
    a.configs = argv[i.min(n)..].to_vec();
    if a.psm == psm::OSD_ONLY {
        match &a.lang {
            Some(l) if l != "osd" => eprintln!("Warning, detects only orientation with -l {l}"),
            _ => a.lang = Some("osd".into()),
        }
    }
    if a.outputbase.is_none() && !noocr {
        print_help_message(prog);
        return Err(ExitCode::FAILURE);
    }
    Ok((a, noocr))
}

/// `SIMDDetect::Update` (called by tesseract.cpp after Init): the final value of the `dotproduct` parameter.
/// "auto" -> "generic" (Tesseract does not write its automatic choice into the parameter); an unsupported value,
/// with a warning, becomes "generic". tesseroxide's kernel selection is unaffected by this (`TESSEROXIDE_ISA`).
fn simd_update(cur: &str) -> (String, Option<String>) {
    let x86 = cfg!(any(target_arch = "x86_64", target_arch = "x86"));
    let ok = match cur {
        "generic" | "native" | "std::inner_product" => true,
        "avx2" | "avx" | "fma" | "sse" => x86,
        "neon" => cfg!(target_arch = "aarch64"),
        _ => false,
    };
    if cur == "auto" || cur == "accelerate" {
        return ("generic".into(), None);
    }
    if ok {
        return (cur.to_string(), None);
    }
    // The Tesseract list does not include NEON; macOS builds have Accelerate (Homebrew).
    let supported = if x86 {
        " avx2 avx fma sse"
    } else if cfg!(target_os = "macos") {
        " accelerate"
    } else {
        ""
    };
    let warn = format!(
        "Warning, ignoring unsupported config variable value: dotproduct={cur}\nSupported values for dotproduct: auto generic native{supported} std::inner_product."
    );
    ("generic".into(), Some(warn))
}

fn apply_simd_update(api: &mut TessApi) {
    let cur = api.params().str("dotproduct").to_string();
    let (v, w) = simd_update(&cur);
    if let Some(w) = w {
        api.log(&w);
    }
    if v != cur {
        api.set_variable("dotproduct", &v);
    }
}

/// C `atoi`: leading whitespace, sign and digits; the rest is ignored.
fn atoi(s: &str) -> i32 {
    let t = s.trim_start();
    let (neg, rest) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let v: i64 = digits.parse().unwrap_or(0);
    (if neg { -v } else { v }).clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

pub fn run(argv: Vec<String>) -> ExitCode {
    // transparent huge pages (Linux): `TESSEROXIDE_THP=off` applies here; the default (`batch`) acts in
    // multi-worker page batches only (see `platform::Thp`)
    crate::platform::apply_thp_policy();
    // hybrid CPUs (Linux): the thread running the serial parts of page layout stays on the P-cores
    // (no-op elsewhere; `TESSEROXIDE_PIN` overrides, see `platform::pin_worker`)
    crate::platform::set_default_pin("pmask_main");
    crate::memprof::mark("start");
    let (a, _noocr) = match parse_args(&argv) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let in_recognition_mode = !a.list_langs && !a.print_parameters;
    if a.image.is_none() && in_recognition_mode {
        return ExitCode::SUCCESS;
    }

    if a.list_langs {
        // Tesseract tries Init but prints the list regardless of failure; no need to load a model.
        let dd = crate::tessdata::resolve(a.datapath.as_deref());
        for w in &dd.warnings {
            eprintln!("{w}");
        }
        return match crate::tessdata::list_langs(&dd.path) {
            Ok(v) => {
                println!(
                    "List of available languages in \"{}\" ({}):",
                    dd.path,
                    v.len()
                );
                for l in v {
                    println!("{l}");
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("exception: {e}");
                ExitCode::FAILURE
            }
        };
    }

    let image = a.image.clone().unwrap_or_default();
    let outputbase = a.outputbase.clone();
    let mut api = TessApi::new();
    if let Some(o) = &outputbase {
        api.set_output_name(o);
    }

    if a.print_parameters {
        // Tesseract: without `-l`, Init loads no language and the defaults are printed (config/-c not applied); with `-l`,
        // if it cannot be loaded: "Could not initialize tesseract.".
        let text = match &a.lang {
            None => {
                let mut p = crate::params::Params::default();
                let (v, w) = simd_update(p.str("dotproduct"));
                if let Some(w) = w {
                    eprintln!("{w}");
                }
                p.set("dotproduct", &v);
                p.print_parameters()
            }
            Some(lang) => {
                if api
                    .init(
                        a.datapath.as_deref(),
                        Some(lang),
                        a.oem,
                        &a.configs,
                        &a.vars,
                    )
                    .is_err()
                {
                    eprintln!("Could not initialize tesseract.");
                    return ExitCode::FAILURE;
                }
                apply_simd_update(&mut api);
                api.print_variables()
            }
        };
        print!("Tesseract parameters:\n{text}");
        return ExitCode::SUCCESS;
    }

    let lang = a.lang.clone().unwrap_or_else(|| "eng".into());

    if api
        .init(
            a.datapath.as_deref(),
            Some(&lang),
            a.oem,
            &a.configs,
            &a.vars,
        )
        .is_err()
    {
        eprintln!("Could not initialize tesseract.");
        return ExitCode::FAILURE;
    }
    for name in api.params().ignored(&a.vars) {
        api.log(&format!(
            "Warning: The parameter '{name}' is not implemented in tesseroxide and has no effect."
        ));
    }
    apply_simd_update(&mut api);
    if let Some(j) = a.jobs {
        api.set_jobs(j);
    }
    if let Some(t) = a.threads {
        crate::compat::adapter::set_page_threads(t);
    }

    // FixPageSegMode: if the config file did not change the PSM (API default 6), the command-line one.
    if api.page_seg_mode() == psm::SINGLE_BLOCK {
        api.set_page_seg_mode(a.psm);
    }
    if a.dpi != 0 {
        api.set_variable("user_defined_dpi", &a.dpi.to_string());
    }

    // tesseract.cpp: the command-line PSM (not the API's) selects the layout-only branch, which prints the
    // first block's orientation and returns before any renderer is set up.
    if a.psm == psm::AUTO_ONLY {
        return ExitCode::from(api.process_auto_only(&image));
    }
    let cur = api.page_seg_mode();
    if cur == psm::OSD_ONLY && !api.any_tess_lang() {
        eprintln!("Error, OSD requires a model for the legacy engine");
        return ExitCode::FAILURE;
    }

    // Training modes (box.train, lstm.train ...) — not present in tesseroxide.
    for p in [
        "tessedit_ambigs_training",
        "tessedit_resegment_from_boxes",
        "tessedit_make_boxes_from_boxes",
        "tessedit_train_line_recognizer",
    ] {
        if api.params().bool(p) {
            eprintln!("Error: training mode ({p}) is not supported by tesseroxide.");
            return ExitCode::FAILURE;
        }
    }

    let ob = outputbase.unwrap_or_else(|| "stdout".into());
    if cur == psm::OSD_ONLY {
        // PreloadRenderers: only TessOsdRenderer
        return match api.process_pages_osd(&image, &ob) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => {
                eprintln!("Error during processing.");
                ExitCode::FAILURE
            }
            Err(crate::Error::Panic(m)) => {
                // Tesseract main(): caught std::exception
                eprintln!("exception: {m}");
                ExitCode::FAILURE
            }
            Err(e) => {
                eprintln!("Error: {}", compat::err_msg(&e));
                ExitCode::FAILURE
            }
        };
    }
    crate::memprof::mark("init");
    let formats = api.requested_formats();
    let outputs: Vec<_> = formats.into_iter().map(|f| (f, ob.clone())).collect();
    if !api.process_pages(&image, &outputs) {
        eprintln!("Error during processing.");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parse() {
        let (a, noocr) = parse_args(&args(&[
            "t", "img.png", "out", "-l", "eng+tur", "--psm", "7", "-c", "a=b=c", "txt", "tsv",
        ]))
        .unwrap();
        assert!(!noocr);
        assert_eq!(a.image.as_deref(), Some("img.png"));
        assert_eq!(a.outputbase.as_deref(), Some("out"));
        assert_eq!(a.lang.as_deref(), Some("eng+tur"));
        assert_eq!(a.psm, 7);
        assert_eq!(a.vars, vec![("a".to_string(), "b=c".to_string())]);
        assert_eq!(a.configs, vec!["txt".to_string(), "tsv".to_string()]);
        // options before the image; '-' options coming after a config are not counted as config
        let (a, _) = parse_args(&args(&[
            "t",
            "--psm",
            "single_line",
            "img",
            "stdout",
            "--dpi",
            "300x",
        ]))
        .unwrap();
        assert_eq!((a.psm, a.dpi), (7, 300));
        // everything after outputbase that does not start with '-' is config
        let (a, _) = parse_args(&args(&["t", "img", "out", "b=1", "-l", "x"])).unwrap();
        assert_eq!(
            a.configs,
            vec!["b=1".to_string(), "-l".to_string(), "x".to_string()]
        );
        // --list-langs + unrecognized '--tessdata-dir=x' becomes an image name (like Tesseract)
        let (a, noocr) = parse_args(&args(&["t", "--list-langs", "--tessdata-dir=x/"])).unwrap();
        assert!(noocr && a.list_langs && a.datapath.is_none());
        assert!(parse_args(&args(&["t", "img", "out", "--psm", "14"])).is_err());
        assert!(parse_args(&args(&["t", "img"])).is_err());
        assert_eq!(string_to_psm("07"), -1);
        // --jobs (tesseroxide extension); an option, so it may also follow outputbase
        let (a, _) = parse_args(&args(&[
            "t", "img", "out", "--jobs", "4", "--psm", "6", "txt",
        ]))
        .unwrap();
        assert_eq!(
            (a.jobs, a.psm, a.configs.clone()),
            (Some(4), 6, vec!["txt".to_string()])
        );
        let (a, _) = parse_args(&args(&["t", "--jobs", "auto", "img", "out"])).unwrap();
        assert_eq!((a.jobs, a.image.as_deref()), (Some(0), Some("img")));
        assert!(parse_args(&args(&["t", "img", "out", "--jobs", "many"])).is_err());
        // without a value it is an unknown argument, as in Tesseract
        assert!(parse_args(&args(&["t", "img", "out", "--jobs"])).is_err());
        // --threads (tesseroxide extension)
        let (a, _) = parse_args(&args(&["t", "img", "out", "--threads", "3", "txt"])).unwrap();
        assert_eq!(
            (a.threads, a.configs.clone()),
            (Some(3), vec!["txt".to_string()])
        );
        assert!(parse_args(&args(&["t", "img", "out", "--threads", "0"])).is_err());
        assert!(parse_args(&args(&["t", "img", "out", "--threads", "x"])).is_err());
        assert_eq!(atoi(" 42abc"), 42);
    }
}
