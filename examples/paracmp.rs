//! paracmp <rec|margins> <dump> : runs page::paragraphs on the entries in the ref/layout/para output and
//! compares it with the Tesseract result. Output: "<block count> blocks, <matched> identical" and the differences.
use tesseroxide::page::geom::{ICoord, TBox};
use tesseroxide::page::paragraphs::*;

fn unhex(s: &str) -> String {
    if s == "-" {
        return String::new();
    }
    let b: Vec<u8> = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect();
    String::from_utf8_lossy(&b).into_owned()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let text = std::fs::read_to_string(&a[2]).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    let (mut nblocks, mut same) = (0, 0);
    let mut i = 0;
    if a[1] == "margins" {
        while i < lines.len() {
            if !lines[i].starts_with("BLOCK") {
                i += 1;
                continue;
            }
            let nrows: usize = lines[i].split_whitespace().nth(1).unwrap().parse().unwrap();
            let p: Vec<&str> = lines[i + 1].split_whitespace().collect();
            let npts: usize = p[1].parse().unwrap();
            let (poly, bb) = if npts > 0 {
                let pts: Vec<ICoord> = (0..npts)
                    .map(|k| {
                        ICoord::new(p[2 + 2 * k].parse().unwrap(), p[3 + 2 * k].parse().unwrap())
                    })
                    .collect();
                (Some(pts), TBox::NULL)
            } else {
                (
                    None,
                    TBox::new(
                        p[3].parse().unwrap(),
                        p[4].parse().unwrap(),
                        p[5].parse().unwrap(),
                        p[6].parse().unwrap(),
                    ),
                )
            };
            let mut rows = Vec::new();
            let mut want = Vec::new();
            for k in 0..nrows {
                let t: Vec<&str> = lines[i + 2 + k].split_whitespace().collect();
                let n = |j: usize| t[j].parse::<i32>().unwrap();
                let f = |j: usize| t[j].parse::<f32>().unwrap();
                let nb: usize = t[19].parse().unwrap();
                let blobs = (0..nb)
                    .map(|q| TBox::new(n(20 + 4 * q), n(21 + 4 * q), n(22 + 4 * q), n(23 + 4 * q)))
                    .collect();
                rows.push(MarginRow {
                    bbox: TBox::new(n(1), n(2), n(3), n(4)),
                    base_at_left: f(6),
                    base_at_right: f(7),
                    xheight: f(9),
                    space: n(11),
                    first_word_blobs: blobs,
                });
                want.push((n(13), n(15), n(17) != 0));
            }
            let got = compute_row_margins(bb, poly.as_deref(), &rows);
            nblocks += 1;
            // Tesseract does not compute for a 0/1-line block; the dump shows 0
            if got == want {
                same += 1;
            } else {
                println!("DIFF block {}: tess {:?} rust {:?}", nblocks, want, got);
            }
            i += 2 + nrows;
        }
    } else {
        while i < lines.len() {
            if !lines[i].starts_with("BLOCK") {
                i += 1;
                continue;
            }
            let h: Vec<&str> = lines[i].split_whitespace().collect();
            let nrows: usize = h[2].parse().unwrap();
            let image = h[4] == "1";
            let np: usize = h[6].parse().unwrap();
            i += 1;
            let mut want_paras = Vec::new();
            for _ in 0..np {
                let t: Vec<&str> = lines[i].split_whitespace().collect();
                let model = if t[8] == "-" {
                    None
                } else {
                    let n = |j: usize| t[j].parse::<i32>().unwrap();
                    Some(ParagraphModel {
                        justification: n(8),
                        margin: n(9),
                        first_indent: n(10),
                        body_indent: n(11),
                        tolerance: n(12),
                    })
                };
                want_paras.push(ParagraphOut {
                    model,
                    is_list_item: t[2] == "1",
                    is_very_first_or_continuation: t[4] == "1",
                    has_drop_cap: t[6] == "1",
                });
                i += 1;
            }
            let mut rows = Vec::new();
            let mut want_rows = Vec::new();
            for _ in 0..nrows {
                let t: Vec<&str> = lines[i].split_whitespace().collect();
                let nw: usize = t[14].parse().unwrap();
                let mut r = ParaRow {
                    lmargin: t[2].parse().unwrap(),
                    rmargin: t[4].parse().unwrap(),
                    space: t[6].parse().unwrap(),
                    xheight: t[8].parse().unwrap(),
                    has_drop_cap: t[10] == "1",
                    words: vec![],
                };
                want_rows.push(t[12].parse::<i64>().unwrap());
                i += 1;
                for _ in 0..nw {
                    let w: Vec<&str> = lines[i].split_whitespace().collect();
                    let n = |j: usize| w[j].parse::<i32>().unwrap();
                    let nc: usize = w[10].parse().unwrap();
                    let chars = (0..nc)
                        .map(|k| {
                            let c = w[11 + k];
                            if c == "X" {
                                return ParaChar {
                                    illegal: true,
                                    ..Default::default()
                                };
                            }
                            let (fu, rest) = c.split_once(':').unwrap();
                            let (fl, dir) = rest.split_once(':').unwrap();
                            let fb = fl.as_bytes();
                            ParaChar {
                                first_uni: i32::from_str_radix(fu, 16).unwrap(),
                                is_alpha: fb[0] == b'1',
                                is_digit: fb[1] == b'1',
                                is_punct: fb[2] == b'1',
                                is_upper: fb[3] == b'1',
                                direction: dir.parse().unwrap(),
                                illegal: false,
                            }
                        })
                        .collect();
                    r.words.push(ParaWord {
                        bbox: TBox::new(n(1), n(2), n(3), n(4)),
                        text: unhex(w[8]),
                        chars,
                        rep_char: w[6] == "1",
                    });
                    i += 1;
                }
                rows.push(r);
            }
            let (got_rows, got_paras) = detect_paragraphs_block(&rows, image);
            nblocks += 1;
            let gr: Vec<i64> = got_rows.iter().map(|&x| x as i64).collect();
            if gr == want_rows && got_paras == want_paras {
                same += 1;
            } else {
                println!(
                    "DIFF block {}: tess row {:?} rust {:?}",
                    nblocks, want_rows, gr
                );
                if got_paras != want_paras {
                    println!("  tess {:?}\n  rust {:?}", want_paras, got_paras);
                }
            }
        }
    }
    println!("{} blocks, {} same", nblocks, same);
}
