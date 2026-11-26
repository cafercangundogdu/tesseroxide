// Derived from Tesseract OCR 5.5.3, with its 5.5.4 changes (https://github.com/tesseract-ocr/tesseract),
// Apache License, Version 2.0: src/ccutil/ccutil.cpp, src/api/baseapi.cpp
//   Copyright 2008 Google Inc. All Rights Reserved.
//   (C) Copyright 2006, Google Inc.
// Translated to Rust and modified by the tesseroxide Authors. See NOTICE, section 1.

//! Tessdata discovery: bit-exact equivalent of Tesseract's `CCUtil::main_setup` rules + language list.
//!
//! Priority order (ccutil.cpp):
//! 1. Path from the command line / API (`--tessdata-dir`, `TessBaseAPI::Init(datapath, ...)`).
//! 2. `TESSDATA_PREFIX` environment variable — in the Tesseract 4+ sense: **the tessdata directory itself**
//!    (`tessdata` is NOT appended). If it does not exist on the filesystem, it is ignored with the
//!    "Warning: TESSDATA_PREFIX ... does not exist, ignore it" warning.
//! 3. Windows only: `tessdata/` in the executable's directory (if present).
//! 4. Build-time prefix: `TESSEROXIDE_TESSDATA_PREFIX` (in the environment at build time) — used like
//!    Tesseract's `-DTESSDATA_PREFIX` macro, as **prefix + "/tessdata/"**.
//! 5. tesseroxide extension (not in Tesseract; that one uses `./`): the first existing one of the known
//!    package directories: `/usr/share/tesseract-ocr/5/tessdata`, `/usr/share/tesseract-ocr/4.00/tessdata`, `/usr/share/tessdata`,
//!    `/usr/local/share/tessdata`, `/opt/homebrew/share/tessdata`, `/opt/local/share/tessdata`,
//!    on Windows `C:\Program Files\Tesseract-OCR\tessdata`. Because tesseroxide does not package its own models,
//!    the models of the system Tesseract installation are found.
//! 6. If none exists, `./`.
//!
//! The resulting path always ends with `/` (or `\`) (like Tesseract's `datadir`); the language file is
//! `datadir + lang + ".traineddata"`.
use std::path::{Path, PathBuf};

/// Resolved tessdata directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataDir {
    /// Path ending with a separator (Tesseract `GetDatapath()` form).
    pub path: String,
    /// Warnings produced during discovery (the ones Tesseract prints to stderr, with identical text).
    pub warnings: Vec<String>,
}

/// Build-time prefix (Tesseract `TESSDATA_PREFIX` macro equivalent).
pub const COMPILED_PREFIX: Option<&str> = option_env!("TESSEROXIDE_TESSDATA_PREFIX");

/// Common tessdata directories of Tesseract installations (step 5).
pub fn well_known_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(p) = std::env::var_os(var) {
                v.push(Path::new(&p).join("Tesseract-OCR").join("tessdata"));
            }
        }
        v.push(PathBuf::from(r"C:\Program Files\Tesseract-OCR\tessdata"));
    } else {
        for p in [
            "/usr/share/tesseract-ocr/5/tessdata",
            "/usr/share/tesseract-ocr/4.00/tessdata",
            "/usr/share/tessdata",
            "/usr/local/share/tessdata",
            "/opt/homebrew/share/tessdata",
            "/opt/local/share/tessdata",
        ] {
            v.push(PathBuf::from(p));
        }
    }
    v
}

fn with_sep(mut s: String) -> String {
    match s.chars().last() {
        Some('/') | Some('\\') => {}
        _ => s.push('/'),
    }
    s
}

/// Resolves the tessdata directory with Tesseract's rules (`argv0` = `--tessdata-dir` / Init datapath).
/// Uses the real environment for the environment variable and the existence check.
pub fn resolve(argv0: Option<&str>) -> DataDir {
    let env = std::env::var("TESSDATA_PREFIX").ok();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()));
    resolve_with(
        argv0,
        env.as_deref(),
        exe_dir.as_deref(),
        COMPILED_PREFIX,
        &well_known_dirs(),
    )
}

/// Pure resolution (testable): every input is a parameter.
pub fn resolve_with(
    argv0: Option<&str>,
    env_prefix: Option<&str>,
    exe_dir: Option<&Path>,
    compiled_prefix: Option<&str>,
    known: &[PathBuf],
) -> DataDir {
    let mut warnings = vec![];
    let mut env_prefix = env_prefix;
    // "Ignore TESSDATA_PREFIX if there is no matching filesystem entry."
    if let Some(p) = env_prefix
        && !Path::new(p).exists()
    {
        warnings.push(format!(
            "Warning: TESSDATA_PREFIX {p} does not exist, ignore it"
        ));
        env_prefix = None;
    }
    let mut datadir = String::new();
    match argv0 {
        Some(a) if !a.is_empty() => datadir = a.to_string(),
        _ => {
            if let Some(p) = env_prefix {
                datadir = p.to_string();
            } else if cfg!(windows)
                && let Some(d) = exe_dir
                && d.join("tessdata").exists()
            {
                datadir = d.join("tessdata").to_string_lossy().into_owned();
            }
        }
    }
    if datadir.is_empty() {
        if let Some(pre) = compiled_prefix.filter(|p| !p.is_empty()) {
            datadir = format!("{pre}/tessdata/");
        } else if let Some(k) = known.iter().find(|k| k.is_dir()) {
            datadir = k.to_string_lossy().into_owned();
        } else {
            datadir = "./".to_string();
        }
    }
    DataDir {
        path: with_sep(datadir),
        warnings,
    }
}

/// Parses the Tesseract language string: `eng+tur+~fra` -> those to load `[eng, tur]`, those excluded `[fra]`.
/// (tessedit.cpp `ParseLanguageString`: split on `+`, `~`-prefixed ones are not loaded; empty parts are skipped;
/// duplicates count once.)
pub fn split_langs(s: &str) -> (Vec<String>, Vec<String>) {
    let (mut load, mut not) = (Vec::<String>::new(), Vec::<String>::new());
    for part in s.split('+') {
        if part.is_empty() {
            continue;
        }
        if let Some(n) = part.strip_prefix('~') {
            if !n.is_empty() && !not.iter().any(|x| x == n) {
                not.push(n.to_string());
            }
        } else if !load.iter().any(|x| x == part) {
            load.push(part.to_string());
        }
    }
    load.retain(|l| !not.contains(l));
    (load, not)
}

/// `datadir + lang + ".traineddata"` (the path Tesseract opens).
pub fn traineddata_path(datadir: &str, lang: &str) -> String {
    format!("{datadir}{lang}.traineddata")
}

/// `--list-langs`: relative names of all `*.traineddata` files under datadir (recursive, following
/// symlinks), in byte order (`std::sort`). If the directory cannot be read, the error text corresponding to
/// Tesseract's `filesystem_error` is returned.
pub fn list_langs(datadir: &str) -> Result<Vec<String>, String> {
    let root = Path::new(datadir);
    let mut out = vec![];
    walk(root, root, &mut out, 0).map_err(|e| {
        format!(
            "filesystem error: in recursive_directory_iterator: {} [\"{}\"]",
            io_msg(&e),
            datadir
        )
    })?;
    out.sort();
    Ok(out)
}

fn io_msg(e: &std::io::Error) -> String {
    // libc++ strerror texts (e.g. "No such file or directory", "Not a directory")
    let s = e.to_string();
    match s.find(" (os error") {
        Some(i) => s[..i].to_string(),
        None => s,
    }
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<String>, depth: usize) -> std::io::Result<()> {
    let rd = std::fs::read_dir(dir)?;
    for ent in rd {
        let ent = match ent {
            Ok(e) => e,
            Err(_) => continue, // skip_permission_denied
        };
        let p = ent.path();
        // follow_directory_symlink: metadata follows the symlink
        let md = match std::fs::metadata(&p) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if md.is_dir() {
            if depth < 32 {
                let _ = walk(root, &p, out, depth + 1);
            }
        } else if p.extension().is_some_and(|e| e == "traineddata")
            && let Ok(rel) = p.strip_prefix(root)
        {
            out.push(rel.with_extension("").to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("tesseroxide_td_{}_{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn order_and_separator() {
        let d = tmpdir("order");
        let ds = d.to_string_lossy().into_owned();
        // 1. the command line overrides everything; the separator is appended
        let r = resolve_with(Some("/x/y"), Some(&ds), None, Some("/pre"), &[]);
        assert_eq!(r.path, "/x/y/");
        // 2. TESSDATA_PREFIX is the directory itself (tessdata is not appended)
        let r = resolve_with(None, Some(&ds), None, Some("/pre"), &[]);
        assert_eq!(r.path, format!("{ds}/"));
        assert!(r.warnings.is_empty());
        // a non-existent TESSDATA_PREFIX is ignored + warning; build prefix + "/tessdata/"
        let r = resolve_with(None, Some("/nonexistent/dir/here"), None, Some("/pre"), &[]);
        assert_eq!(r.path, "/pre/tessdata/");
        assert_eq!(
            r.warnings,
            vec![
                "Warning: TESSDATA_PREFIX /nonexistent/dir/here does not exist, ignore it"
                    .to_string()
            ]
        );
        // first existing one of the known directories
        let r = resolve_with(None, None, None, None, &[PathBuf::from("/yok1"), d.clone()]);
        assert_eq!(r.path, format!("{ds}/"));
        // none of them: ./
        let r = resolve_with(None, None, None, None, &[PathBuf::from("/yok1")]);
        assert_eq!(r.path, "./");
        // an empty --tessdata-dir is ignored (Tesseract: argv0.empty())
        let r = resolve_with(Some(""), None, None, Some("/pre"), &[]);
        assert_eq!(r.path, "/pre/tessdata/");
    }

    #[test]
    fn langs() {
        assert_eq!(split_langs("eng"), (vec!["eng".to_string()], vec![]));
        assert_eq!(
            split_langs("eng+tur+eng"),
            (vec!["eng".into(), "tur".into()], vec![])
        );
        assert_eq!(
            split_langs("eng+~tur+tur"),
            (vec!["eng".into()], vec!["tur".into()])
        );
        assert_eq!(
            split_langs("script/Latin+"),
            (vec!["script/Latin".into()], vec![])
        );
        assert_eq!(traineddata_path("/a/", "eng"), "/a/eng.traineddata");
    }

    #[test]
    fn list() {
        let d = tmpdir("list");
        std::fs::create_dir_all(d.join("script")).unwrap();
        for f in [
            "tur.traineddata",
            "eng.traineddata",
            "script/Latin.traineddata",
            "notes.txt",
        ] {
            std::fs::write(d.join(f), b"").unwrap();
        }
        let ds = format!("{}/", d.to_string_lossy());
        assert_eq!(list_langs(&ds).unwrap(), vec!["eng", "script/Latin", "tur"]);
        // Non-existent directory: Tesseract's `filesystem_error` text. The `strerror` part is platform-dependent
        // (libc++ "No such file or directory", MSVC "The system cannot find the path specified."),
        // so the exact text is checked only on Unix; on Windows the text comes from the OS.
        let e = list_langs("/nonexistent/dir/").unwrap_err();
        assert!(
            e.starts_with("filesystem error: in recursive_directory_iterator:"),
            "{e}"
        );
        assert!(e.contains("/nonexistent/dir/"), "{e}");
        if !cfg!(windows) {
            assert!(e.contains("No such file or directory"), "{e}");
        }
    }
}
