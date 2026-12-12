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

const SHORT: u16 = 3;
const LONG: u16 = 4;

/// One directory of a TIFF: its tags, and the strips StripOffsets (273) and StripByteCounts (279) are made from.
#[derive(Clone)]
struct Dir {
    tags: Vec<(u16, u16, Vec<u32>)>,
    strips: Vec<Vec<u8>>,
}

impl Dir {
    /// An uncompressed 8x8 page in one strip.
    fn new(bps: u32, spp: u32, photometric: u32) -> Dir {
        let mut d = Dir {
            tags: vec![],
            strips: vec![vec![0x55; (8 * bps * spp).div_ceil(8) as usize * 8]],
        };
        for (tag, value) in [
            (256, 8),
            (257, 8),
            (258, bps),
            (259, 1),
            (262, photometric),
            (277, spp),
            (278, 8),
        ] {
            d = d.set(tag, &[value]);
        }
        d
    }

    /// Replaces or adds a tag (SHORT; LONG if a value needs it). Without values the tag is removed.
    fn set(mut self, tag: u16, values: &[u32]) -> Dir {
        self.tags.retain(|t| t.0 != tag);
        if let Some(max) = values.iter().max() {
            let typ = if *max < 65536 { SHORT } else { LONG };
            self.tags.push((tag, typ, values.to_vec()));
        }
        self
    }
}

/// A little-endian TIFF with these directories; the last one points to `next`.
fn tiff(dirs: &[Dir], next: u32) -> Vec<u8> {
    let mut f = b"II*\0\0\0\0\0".to_vec();
    let mut link = 4;
    for d in dirs {
        let mut tags = d.tags.clone();
        let offsets = d.strips.iter().map(|s| {
            let at = f.len() as u32;
            f.extend_from_slice(s);
            at
        });
        let offsets: Vec<u32> = offsets.collect();
        let counts = d.strips.iter().map(|s| s.len() as u32).collect();
        for (tag, values) in [(273, offsets), (279, counts)] {
            if !tags.iter().any(|t| t.0 == tag) {
                tags.push((tag, LONG, values));
            }
        }
        tags.sort_by_key(|t| t.0);
        let mut entries = vec![];
        for (tag, typ, values) in &tags {
            let mut bytes: Vec<u8> = if *typ == SHORT {
                values
                    .iter()
                    .flat_map(|v| (*v as u16).to_le_bytes())
                    .collect()
            } else {
                values.iter().flat_map(|v| v.to_le_bytes()).collect()
            };
            if bytes.len() > 4 {
                let at = f.len() as u32;
                f.extend_from_slice(&bytes);
                bytes = at.to_le_bytes().to_vec();
            }
            bytes.resize(4, 0);
            entries.extend_from_slice(&tag.to_le_bytes());
            entries.extend_from_slice(&typ.to_le_bytes());
            entries.extend_from_slice(&(values.len() as u32).to_le_bytes());
            entries.extend_from_slice(&bytes);
        }
        let at = f.len() as u32;
        f[link..link + 4].copy_from_slice(&at.to_le_bytes());
        f.extend_from_slice(&(tags.len() as u16).to_le_bytes());
        f.extend_from_slice(&entries);
        link = f.len();
        f.extend_from_slice(&next.to_le_bytes());
    }
    f
}

/// A CMYK page needs four samples; with fewer the reader went past the end of the last pixel.
#[test]
fn cmyk_needs_four_samples() {
    let page = tesseroxide::io::decode(&tiff(&[Dir::new(8, 4, 5)], 0)).unwrap();
    assert_eq!((page[0].w, page[0].h, page[0].depth), (8, 8, 32));
    let e = tesseroxide::io::decode(&tiff(&[Dir::new(8, 3, 5)], 0))
        .map(|_| ())
        .unwrap_err();
    assert!(e.to_string().contains("CMYK"), "{e}");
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
