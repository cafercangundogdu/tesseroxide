//! Images and pages that cannot be read: the messages on stderr and the pages that are still processed. No model is
//! needed (page segmentation mode 0 with a callback instead of a renderer); the files are made here.

use std::cell::RefCell;
use std::sync::atomic::{AtomicUsize, Ordering};
use tesseroxide::compat::{TessApi, set_stderr_writer};

thread_local!(static STDERR: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) });

/// Runs the page loop of the command line on a file with these bytes: its result (`false`: "Error during
/// processing."), the size of every page the renderer would get, and what is written to stderr.
fn process(file: &[u8], vars: &[(&str, &str)]) -> (bool, Vec<(usize, usize)>, String) {
    static N: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "tesseroxide-unreadable-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&path, file).unwrap();
    set_stderr_writer(|b| STDERR.with_borrow_mut(|s| s.extend_from_slice(b)));
    STDERR.take();
    let mut api = TessApi::new();
    assert!(api.set_variable("tessedit_pageseg_mode", "0"));
    for (name, value) in vars {
        assert!(api.set_variable(name, value), "{name}");
    }
    let mut pages = vec![];
    let ok = api.process_pages_with(path.to_str().unwrap(), &mut |api| {
        let p = api.image().unwrap();
        pages.push((p.w(), p.h()));
        true
    });
    std::fs::remove_file(&path).unwrap();
    (ok, pages, String::from_utf8(STDERR.take()).unwrap())
}

/// Tesseract does not threshold an image over 32767 pixels per side; PSM 0 has no other size limit.
#[test]
fn osd_size_limit() {
    let pbm = |w: usize| {
        let mut f = format!("P4\n{w} 1\n").into_bytes();
        f.resize(f.len() + w.div_ceil(8), 0);
        f
    };
    assert_eq!(
        process(&pbm(32767), &[]),
        (true, vec![(32767, 1)], String::new())
    );
    assert_eq!(
        process(&pbm(32768), &[]),
        (false, vec![], "Image too large: (32768, 1)\n".into())
    );
}
