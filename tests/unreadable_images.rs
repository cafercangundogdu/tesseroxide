//! Images and pages that cannot be read: the messages on stderr and the pages that are still processed. The files are
//! made here. Only `jobs_and_stdin` needs a model (skipped without one); the other tests run the page loop in page
//! segmentation mode 0 with a callback instead of a renderer.

mod common;

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use tesseroxide::compat::{TessApi, set_stderr_writer};

thread_local!(static STDERR: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) });

/// Runs `f` and returns what it writes to stderr.
fn captured<T>(f: impl FnOnce() -> T) -> (T, String) {
    set_stderr_writer(|b| STDERR.with_borrow_mut(|s| s.extend_from_slice(b)));
    STDERR.take();
    let r = f();
    (r, String::from_utf8(STDERR.take()).unwrap())
}

/// A file with these bytes, deleted when it is dropped.
struct TempFile(PathBuf);

impl TempFile {
    fn new(bytes: &[u8]) -> TempFile {
        static N: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "tesseroxide-unreadable-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, bytes).unwrap();
        TempFile(path)
    }
    fn name(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Runs the page loop of the command line on a file with these bytes: its result (`false`: "Error during
/// processing."), the size of every page the renderer would get, and what is written to stderr.
fn process(file: &[u8], vars: &[(&str, &str)]) -> (bool, Vec<(usize, usize)>, String) {
    let file = TempFile::new(file);
    let mut api = TessApi::new();
    assert!(api.set_variable("tessedit_pageseg_mode", "0"));
    for (name, value) in vars {
        assert!(api.set_variable(name, value), "{name}");
    }
    let mut pages = vec![];
    let (ok, stderr) = captured(|| {
        api.process_pages_with(file.name(), &mut |api| {
            let p = api.image().unwrap();
            pages.push((p.w(), p.h()));
            true
        })
    });
    (ok, pages, stderr)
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
    /// An uncompressed 16x8 page in one strip.
    fn new(bps: u32, spp: u32, photometric: u32) -> Dir {
        let mut d = Dir {
            tags: vec![],
            strips: vec![vec![0x55; (16 * bps * spp).div_ceil(8) as usize * 8]],
        };
        for (tag, value) in [
            (256, 16),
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

    fn gray() -> Dir {
        Dir::new(8, 1, 1)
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
    assert_eq!((page[0].w, page[0].h, page[0].depth), (16, 8, 32));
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

/// The second of three pages cannot be read, for a reason Leptonica prints (the lines were compared with Tesseract
/// 5.5.4 on these files).
#[test]
fn tiff_stop_lines_of_leptonica() {
    let two_strips = Dir {
        strips: vec![vec![0; 64]; 2],
        ..Dir::gray().set(278, &[4])
    };
    let jpeg = |start: &[u8]| Dir {
        strips: vec![start.to_vec()],
        ..Dir::gray().set(259, &[7])
    };
    let read_fail = "spp = 1, read fail at line 0";
    for (dir, want) in [
        (
            Dir::gray().set(322, &[16]).set(323, &[16]),
            "tiled format is not supported",
        ),
        (Dir::gray().set(339, &[2]), "sample format = 2 is not uint"),
        (
            Dir::gray().set(259, &[6]),
            "old style jpeg format is not supported",
        ),
        (
            Dir::gray().set(259, &[50001]),
            "webp in tiff not generally supported yet",
        ),
        (Dir::new(12, 1, 1), "invalid bps = 12"),
        (
            Dir::new(16, 2, 1).set(338, &[0]),
            "for 2 spp, only handle 8 bps; this is 16 bps",
        ),
        (
            Dir::new(4, 3, 2),
            "for 3 and 4 spp, only handle 8 and 16 bps; this is 4 bps",
        ),
        (
            Dir::new(8, 5, 2).set(338, &[0, 0]),
            "spp = 5; not in {1,2,3,4}",
        ),
        (
            Dir::gray().set(256, &[1048577]),
            "width = 1048577 pixels; too large",
        ),
        (
            Dir::gray().set(257, &[1048577]).set(278, &[]),
            "height = 1048577 pixels; too large",
        ),
        (
            Dir {
                strips: vec![vec![0x55; 128]; 3],
                ..Dir::new(8, 3, 2).set(284, &[2])
            },
            "invalid tiffbpl: tiffbpl = 16, packedbpl = 48, bps = 8, spp = 3, w = 16",
        ),
        // compression without a codec, predictor and fax data that the codec refuses
        (Dir::gray().set(259, &[9]), read_fail),
        (Dir::gray().set(259, &[8]).set(317, &[3]), read_fail),
        (Dir::gray().set(259, &[4]), read_fail),
        // the second strip is outside the file
        (
            two_strips.clone().set(273, &[8, 0x7fff_0000]),
            "spp = 1, read fail at line 4",
        ),
        // no JPEG data; a header without an image
        (jpeg(b"no JPEG"), read_fail),
        (jpeg(b"\xff\xd8\xff\xd9"), read_fail),
        (Dir::new(8, 3, 9), "failed to read tiffdata"),
        (Dir::new(8, 3, 5), "failed to read tiffdata"),
        (
            Dir::new(8, 3, 2).set(273, &[0x7fff_0000]),
            "failed to read tiffdata",
        ),
    ] {
        assert_eq!(
            process(&tiff(&[Dir::gray(), dir, Dir::gray()], 0), &[]),
            (
                true,
                vec![(16, 8)],
                format!("Page 1\nError in pixReadFromTiffStream: {want}\n")
            )
        );
    }
    // a size Leptonica cannot allocate
    let huge = Dir::gray()
        .set(256, &[60000])
        .set(257, &[60000])
        .set(278, &[60000]);
    assert_eq!(
        process(&tiff(&[Dir::gray(), huge], 0), &[]).2,
        "Page 1\n\
         Error in pixCreateHeader: requested w = 60000, h = 60000, d = 8\n\
         Error in pixCreateHeader: requested bytes >= 2^31\n\
         Error in pixCreateNoInit: pixd not made\n\
         Error in pixCreate: pixd not made\n\
         Error in pixReadFromTiffStream: pix not made\n"
    );
}

/// The same for pages where Leptonica prints nothing (libtiff refuses the directory) or that only this reader cannot
/// read: a line with the page number.
#[test]
fn tiff_stop_lines_of_our_own() {
    let good = tiff(&[Dir::gray(), Dir::gray()], 0);
    let chain = |next: u32| {
        let mut f = good.clone();
        let at = f.len() - 4;
        f[at..].copy_from_slice(&next.to_le_bytes());
        f
    };
    let second = |dir: Dir| tiff(&[Dir::gray(), dir, Dir::gray()], 0);
    let first = u32::from_le_bytes(good[4..8].try_into().unwrap());
    for (file, pages, want) in [
        (
            second(Dir::gray().set(284, &[3])),
            1,
            "2 of the TIFF file, stopping there: invalid PlanarConfiguration",
        ),
        (
            second(Dir::gray().set(256, &[])),
            1,
            "2 of the TIFF file, stopping there: missing size tag",
        ),
        (
            second(Dir::gray().set(259, &[34661])),
            1,
            "2 of the TIFF file, stopping there: unsupported: compression 34661",
        ),
        (
            chain(0x7fff_0000),
            2,
            "3 of the TIFF file, stopping there: directory could not be read",
        ),
        (
            chain(first),
            2,
            "3 of the TIFF file, stopping there: the directory chain returns to an earlier page",
        ),
    ] {
        let mut stderr: String = (1..=pages).map(|i| format!("Page {i}\n")).collect();
        stderr += &format!("Error: cannot read page {want}\n");
        assert_eq!(
            process(&file, &[]),
            (true, vec![(16, 8); pages], stderr.clone())
        );
        let (images, stop) = tesseroxide::io::decode_pages(&file).unwrap();
        assert_eq!(images.len(), pages);
        assert!(stop.is_some(), "{want}");
        assert_eq!(tesseroxide::io::decode(&file).unwrap().len(), pages);
    }
}

/// Nothing is printed if all pages can be read.
#[test]
fn tiff_without_defect() {
    let one = tiff(&[Dir::gray()], 0);
    assert_eq!(process(&one, &[]), (true, vec![(16, 8)], String::new()));
    let two = tiff(&[Dir::gray(), Dir::new(8, 3, 2)], 0);
    let stderr = "Page 1\nPage 2\n".to_string();
    assert_eq!(process(&two, &[]), (true, vec![(16, 8); 2], stderr));
    assert!(tesseroxide::io::decode_pages(&two).unwrap().1.is_none());
}

/// The first page cannot be read: no page, and no error either (as in Tesseract). `--psm 2` and an image list read it
/// with `pixRead`, which adds its own lines.
#[test]
fn tiff_first_page() {
    let line = "Error in pixReadFromTiffStream: tiled format is not supported\n";
    let file = tiff(
        &[Dir::gray().set(322, &[16]).set(323, &[16]), Dir::gray()],
        0,
    );
    assert_eq!(process(&file, &[]), (true, vec![], line.into()));

    let file = TempFile::new(&file);
    let name = file.name();
    let lines = format!(
        "{line}Error in pixReadStream: tiff: no pix returned\n\
         Leptonica Error in pixRead: pix not read: {name}\n"
    );
    let (code, stderr) = captured(|| TessApi::new().process_auto_only(name));
    assert_eq!(code, 2);
    assert_eq!(
        stderr,
        format!("{lines}Leptonica can't process input file: {name}\n")
    );
    assert_eq!(
        process(name.as_bytes(), &[]),
        (
            false,
            vec![],
            format!("{lines}Image file {name} cannot be read!\n")
        )
    );
}

/// `tessedit_page_number`: nothing is read after the requested page; a page before it that cannot be read is named.
#[test]
fn tiff_requested_page() {
    let tiled = Dir::gray().set(322, &[16]).set(323, &[16]);
    let file = tiff(&[Dir::gray(), tiled, Dir::gray()], 0);
    let page = |n: &str| process(&file, &[("tessedit_page_number", n)]);
    assert_eq!(page("0"), (true, vec![(16, 8)], String::new()));
    assert_eq!(
        page("1"),
        (
            true,
            vec![],
            "Error in pixReadFromTiffStream: tiled format is not supported\n".into()
        )
    );
    let (ok, pages, stderr) = page("2");
    assert!(ok && pages.is_empty());
    assert!(
        stderr.starts_with("Error: cannot read page 2 of the TIFF file, stopping there: "),
        "{stderr}"
    );
}

/// The command line prints the same with `--jobs` and for stdin.
#[test]
fn jobs_and_stdin() {
    let Some(model) = common::system_tessdata("eng") else {
        eprintln!("[skipped] jobs_and_stdin: no eng.traineddata on the system");
        return;
    };
    let dir = model.parent().unwrap().to_str().unwrap();
    let run = |file: &TempFile, stdin: bool, jobs: &str| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_tesseroxide"));
        c.arg(if stdin { "stdin" } else { file.name() })
            .args(["stdout", "--psm", "6", "--tessdata-dir", dir])
            .args(["--jobs", jobs])
            .stdin(if stdin {
                Stdio::from(std::fs::File::open(&file.0).unwrap())
            } else {
                Stdio::null()
            });
        let o = c.output().unwrap();
        (
            o.status.code(),
            String::from_utf8(o.stdout).unwrap(),
            String::from_utf8(o.stderr).unwrap(),
        )
    };
    let tiled = Dir::gray().set(322, &[16]).set(323, &[16]);
    for (stop, want) in [
        (
            tiled,
            "Error in pixReadFromTiffStream: tiled format is not supported\n",
        ),
        (
            Dir::gray().set(284, &[3]),
            "Error: cannot read page 3 of the TIFF file, stopping there: invalid PlanarConfiguration\n",
        ),
    ] {
        let file = TempFile::new(&tiff(&[Dir::gray(), Dir::gray(), stop, Dir::gray()], 0));
        let one = run(&file, false, "1");
        assert_eq!(one.0, Some(0), "{}", one.2);
        assert!(one.2.contains("Page 1\n") && one.2.contains("Page 2\n"));
        assert!(
            !one.2.contains("Page 3\n") && one.2.ends_with(want),
            "{}",
            one.2
        );
        for (stdin, jobs) in [(false, "4"), (true, "1"), (true, "4")] {
            assert_eq!(run(&file, stdin, jobs), one, "stdin {stdin}, jobs {jobs}");
        }
    }
}
