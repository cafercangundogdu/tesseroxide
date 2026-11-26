//! Output renderer tests. Reference: the JSON result dumps produced by the `rdump` tool
//! (Tesseract 5.5.3 internal API) under `ref/io/render` + Tesseract's own output files. From the JSON
//! [`Page`] is built, our renderers are run, and the result is compared byte by byte.
//! If the reference directory is missing (CI) the tests are skipped. Directory: `TESSEROXIDE_RENDER_REF` or the default path.
use super::*;
use crate::result::iter::{Level, ResultIter};
use crate::result::*;
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(crate) fn ref_dir() -> Option<PathBuf> {
    let d = match std::env::var("TESSEROXIDE_RENDER_REF") {
        Ok(v) => PathBuf::from(v),
        Err(_) => crate::testutil::ref_dir()?.join("io/render/out"),
    };
    d.is_dir().then_some(d)
}

fn f(v: &Value) -> f32 {
    v.as_f64().unwrap_or(0.0) as f32
}
fn i(v: &Value) -> i32 {
    v.as_i64().unwrap_or(0) as i32
}
fn bx(v: &Value) -> BBox {
    if v.is_null() {
        return BBox::default();
    }
    BBox::new(i(&v[0]), i(&v[1]), i(&v[2]), i(&v[3]))
}
fn b4(v: &Value) -> Option<[i32; 4]> {
    if v.is_null() {
        None
    } else {
        Some([i(&v[0]), i(&v[1]), i(&v[2]), i(&v[3])])
    }
}
fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}
fn pairs(v: &Value) -> Vec<(String, f32)> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|p| (s(&p[0]), f(&p[1])))
        .collect()
}
fn arr(v: &Value) -> &Vec<Value> {
    v.as_array().unwrap()
}

/// [`Page`] from an rdump JSON page (test helper; the same structure page recognition produces).
pub(crate) fn page_from_json(p: &Value) -> Page {
    let rect = &p["rect"];
    let (iw, ih) = (i(&p["image"][0]), i(&p["image"][1]));
    let r = BBox::new(
        i(&rect[0]),
        i(&rect[1]),
        i(&rect[0]) + i(&rect[2]),
        i(&rect[1]) + i(&rect[3]),
    );
    let mut page = Page {
        width: iw,
        height: ih,
        dpi: i(&p["yres"]),
        scaled_yres: i(&p["scaled_yres"]),
        rect: if r == BBox::new(0, 0, iw, ih) {
            None
        } else {
            Some(r)
        },
        ..Default::default()
    };
    for b in arr(&p["blocks"]) {
        let o = &b["orient"];
        let mut blk = Block {
            bbox: bx(&b["bbox"]),
            kind: BlockKind::from_poly_type(i(&b["type"])),
            orientation: [
                Orientation::PageUp,
                Orientation::PageRight,
                Orientation::PageDown,
                Orientation::PageLeft,
            ][i(&o[0]) as usize],
            writing_direction: [
                WritingDirection::LeftToRight,
                WritingDirection::RightToLeft,
                WritingDirection::TopToBottom,
            ][i(&o[1]) as usize],
            textline_order: [
                TextlineOrder::LeftToRight,
                TextlineOrder::RightToLeft,
                TextlineOrder::TopToBottom,
            ][i(&o[2]) as usize],
            deskew_angle: f(&o[3]),
            ..Default::default()
        };
        for pa in arr(&b["paras"]) {
            let inf = &pa["info"];
            let mut para = Paragraph {
                bbox: bx(&pa["bbox"]),
                justification: [
                    Justification::Unknown,
                    Justification::Left,
                    Justification::Center,
                    Justification::Right,
                ][i(&inf[0]) as usize],
                is_list_item: inf[1].as_bool().unwrap(),
                is_crown: inf[2].as_bool().unwrap(),
                first_line_indent: i(&inf[3]),
                ..Default::default()
            };
            for l in arr(&pa["lines"]) {
                let mut line = TextLine {
                    bbox: bx(&l["bbox"]),
                    baseline: b4(&l["baseline"]),
                    x_height: f(&l["xh"][0]),
                    ascender: f(&l["xh"][1]),
                    descender: f(&l["xh"][2]),
                    ..Default::default()
                };
                for w in arr(&l["words"]) {
                    let fo = &w["font"];
                    let mut word = WordResult {
                        bbox: bx(&w["bbox"]),
                        baseline: b4(&w["baseline"]),
                        text: s(&w["text"]),
                        certainty: f(&w["cert"]),
                        confidence: f(&w["conf"]),
                        blanks_before: i(&w["space"]),
                        lang: s(&w["lang"]),
                        permuter: i(&w["perm"]) as u8,
                        small_caps: fo[6].as_bool().unwrap(),
                        font: fo[0].as_str().map(|n| FontAttributes {
                            name: n.into(),
                            bold: fo[1].as_bool().unwrap(),
                            italic: fo[2].as_bool().unwrap(),
                            underlined: fo[3].as_bool().unwrap(),
                            monospace: fo[4].as_bool().unwrap(),
                            serif: fo[5].as_bool().unwrap(),
                            font_id: i(&fo[8]),
                        }),
                        lstm_choices: arr(&w["ctc"]).iter().map(pairs).collect(),
                        lstm_timesteps: arr(&w["ts"])
                            .iter()
                            .map(|sy| arr(sy).iter().map(pairs).collect())
                            .collect(),
                        ..Default::default()
                    };
                    for sy in arr(&w["syms"]) {
                        word.symbols.push(SymbolResult {
                            bbox: bx(&sy["bbox"]),
                            text: s(&sy["text"]),
                            certainty: f(&sy["cert"]),
                            confidence: f(&sy["conf"]),
                            direction: Some(i(&sy["dir"]) as u8),
                            script_pos: [
                                ScriptPos::Normal,
                                ScriptPos::Subscript,
                                ScriptPos::Superscript,
                                ScriptPos::Dropcap,
                            ][i(&sy["pos"]) as usize],
                            choices: pairs(&sy["choices"]),
                        });
                    }
                    line.words.push(word);
                }
                para.lines.push(line);
            }
            blk.paragraphs.push(para);
        }
        page.blocks.push(blk);
    }
    page
}

pub(crate) fn opts_from_json(p: &Value) -> RenderOptions {
    let v = &p["vars"];
    RenderOptions {
        preserve_interword_spaces: v["preserve_interword_spaces"].as_bool().unwrap(),
        page_separator: s(&v["page_separator"]),
        hocr_font_info: v["hocr_font_info"].as_bool().unwrap(),
        hocr_char_boxes: v["hocr_char_boxes"].as_bool().unwrap(),
        lstm_choice_mode: i(&v["lstm_choice_mode"]),
        lstm_rating_coefficient: v["lstm_rating_coefficient"].as_f64().unwrap(),
        page_xml_polygon: v["page_xml_polygon"].as_bool().unwrap(),
        page_xml_level: i(&v["page_xml_level"]),
        textonly_pdf: v["textonly_pdf"].as_bool().unwrap(),
        jpg_quality: i(&v["jpg_quality"]),
        timestamp: None,
    }
}

pub(crate) struct Case {
    pub name: String,
    pub dir: PathBuf,
    pub json: Vec<Value>,
    pub pages: Vec<Page>,
    pub opts: RenderOptions,
}

pub(crate) fn cases() -> Vec<Case> {
    let Some(dir) = ref_dir() else { return vec![] };
    let mut v = Vec::new();
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| {
            e.ok()?
                .file_name()
                .to_str()?
                .strip_suffix(".json")
                .map(String::from)
        })
        .collect();
    names.sort();
    for name in names {
        let txt = std::fs::read_to_string(dir.join(format!("{name}.json"))).unwrap();
        let json: Vec<Value> = serde_json::from_str(&txt).unwrap_or_else(|e| panic!("{name}: {e}"));
        let pages = json.iter().map(page_from_json).collect();
        let opts = opts_from_json(&json[0]);
        v.push(Case {
            name,
            dir: dir.clone(),
            json,
            pages,
            opts,
        });
    }
    v
}

fn read(dir: &Path, f: &str) -> Vec<u8> {
    std::fs::read(dir.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"))
}

/// Shows the surroundings of the first different byte.
fn diff(name: &str, got: &[u8], want: &[u8]) -> Option<String> {
    if got == want {
        return None;
    }
    let p = got
        .iter()
        .zip(want)
        .position(|(a, b)| a != b)
        .unwrap_or(got.len().min(want.len()));
    let lo = p.saturating_sub(150);
    let ctx =
        |b: &[u8]| String::from_utf8_lossy(&b[lo.min(b.len())..(p + 150).min(b.len())]).to_string();
    Some(format!(
        "{name}: byte {p} differs (size {} / {})\n--- ours:\n{}\n--- tesseract:\n{}\n",
        got.len(),
        want.len(),
        ctx(got),
        ctx(want)
    ))
}

fn run_doc(c: &Case, r: &mut dyn Renderer) {
    let title = c.json[0]["vars"]["document_title"]
        .as_str()
        .unwrap_or("")
        .to_string();
    r.begin_document(&title).unwrap();
    for (k, p) in c.pages.iter().enumerate() {
        let name = c.json[k]["input"].as_str();
        r.add_page(&PageInput {
            page: p,
            input_name: name,
            image: None,
        })
        .unwrap();
    }
    r.end_document().unwrap();
}

/// The Tesseract PAGE renderer has undefined behavior with RTL words in polygon mode (see pagexml.rs):
/// these pages are not compared.
fn page_xml_ub(c: &Case) -> bool {
    (c.opts.page_xml_polygon || c.opts.page_xml_level > 0)
        && c.pages.iter().any(|p| {
            p.blocks
                .iter()
                .flat_map(|b| &b.paragraphs)
                .flat_map(|p| &p.lines)
                .flat_map(|l| &l.words)
                .any(|w| {
                    crate::result::iter::word_direction(w)
                        == crate::result::iter::StrongDirection::RightToLeft
                })
        })
}

fn check_all(which: &str, mk: &dyn Fn(&Case) -> (Vec<u8>, String)) {
    let cs = cases();
    if cs.is_empty() {
        eprintln!("no reference directory, skipped");
        return;
    }
    let mut fails = Vec::new();
    let mut skipped = 0;
    for c in &cs {
        if which == "page.xml" && page_xml_ub(c) {
            skipped += 1;
            continue;
        }
        let (got, file) = mk(c);
        let want = read(&c.dir, &file);
        if let Ok(d) = std::env::var("TESSEROXIDE_RENDER_DUMP") {
            std::fs::write(Path::new(&d).join(&file), &got).unwrap();
        }
        if let Some(d) = diff(&format!("{} {which}", c.name), &got, &want) {
            fails.push(d);
        }
    }
    assert!(
        fails.is_empty(),
        "{} / {} cases differ:\n{}",
        fails.len(),
        cs.len(),
        fails.join("\n")
    );
    eprintln!(
        "{which}: {} cases byte-identical ({skipped} undefined-behavior cases skipped)",
        cs.len() - skipped
    );
}

#[test]
fn txt_matches_tesseract() {
    check_all("txt", &|c| {
        let mut r = TextRenderer::new(Vec::new(), c.opts.clone());
        run_doc(c, &mut r);
        (r.into_inner(), format!("{}.txt", c.name))
    });
}

#[test]
fn tsv_matches_tesseract() {
    check_all("tsv", &|c| {
        let mut r = TsvRenderer::new(Vec::new());
        run_doc(c, &mut r);
        (r.into_inner(), format!("{}.tsv", c.name))
    });
}

#[test]
fn hocr_matches_tesseract() {
    check_all("hocr", &|c| {
        let mut r = HocrRenderer::new(Vec::new(), c.opts.clone());
        run_doc(c, &mut r);
        (r.into_inner(), format!("{}.hocr", c.name))
    });
}

#[test]
fn alto_matches_tesseract() {
    check_all("alto", &|c| {
        let mut r = AltoRenderer::new(Vec::new());
        run_doc(c, &mut r);
        (r.into_inner(), format!("{}.xml", c.name))
    });
}

#[test]
fn page_xml_matches_tesseract() {
    check_all("page.xml", &|c| {
        let want = String::from_utf8(read(&c.dir, &format!("{}.page.xml", c.name))).unwrap();
        let ts = want
            .split("<Created>")
            .nth(1)
            .and_then(|x| x.split("</Created>").next())
            .unwrap_or("")
            .to_string();
        let mut o = c.opts.clone();
        o.timestamp = Some(Timestamp {
            page_xml: ts,
            pdf: String::new(),
        });
        let mut r = PageXmlRenderer::new(Vec::new(), o);
        run_doc(c, &mut r);
        (r.into_inner(), format!("{}.page.xml", c.name))
    });
}

#[test]
fn box_matches_tesseract() {
    check_all("box", &|c| {
        let mut r = BoxRenderer::new(Vec::new());
        run_doc(c, &mut r);
        (r.into_inner(), format!("{}.box", c.name))
    });
}

#[test]
fn lstmbox_matches_tesseract() {
    check_all("lstmbox", &|c| {
        let mut r = LstmBoxRenderer::new(Vec::new());
        run_doc(c, &mut r);
        (r.into_inner(), format!("{}_lstm.box", c.name))
    });
}

#[test]
fn wordstrbox_matches_tesseract() {
    check_all("wordstrbox", &|c| {
        let mut r = WordStrBoxRenderer::new(Vec::new());
        run_doc(c, &mut r);
        (r.into_inner(), format!("{}_wordstr.box", c.name))
    });
}

/// ResultIterator trace: at every Next(RIL_SYMBOL) step the level start/end flags, boxes,
/// level texts (bidi + LRM/RLM), confidences, baselines.
#[test]
fn result_iterator_trace_matches_tesseract() {
    let cs = cases();
    let mut fails = Vec::new();
    let lv = [
        Level::Block,
        Level::Para,
        Level::TextLine,
        Level::Word,
        Level::Symbol,
    ];
    for c in &cs {
        for (k, page) in c.pages.iter().enumerate() {
            let trace = arr(&c.json[k]["trace"]);
            let mut it = ResultIter::new(page);
            it.set_preserve_interword_spaces(c.opts.preserve_interword_spaces);
            let mut step = 0;
            let mut ok = true;
            if !it.empty(Level::Block) {
                loop {
                    let Some(t) = trace.get(step) else {
                        fails.push(format!("{} s{k}: trace too long ({step})", c.name));
                        ok = false;
                        break;
                    };
                    let mut got = serde_json::Map::new();
                    got.insert(
                        "empty".into(),
                        lv.iter().map(|&l| it.empty(l)).collect::<Vec<_>>().into(),
                    );
                    got.insert("type".into(), it.block_kind().poly_type().into());
                    got.insert(
                        "begin".into(),
                        lv[..4]
                            .iter()
                            .map(|&l| it.is_at_beginning_of(l))
                            .collect::<Vec<_>>()
                            .into(),
                    );
                    got.insert(
                        "final".into(),
                        vec![
                            it.is_at_final_element(Level::Block, Level::Word),
                            it.is_at_final_element(Level::Para, Level::Word),
                            it.is_at_final_element(Level::TextLine, Level::Word),
                            it.is_at_final_element(Level::Word, Level::Symbol),
                            it.is_at_final_element(Level::TextLine, Level::Symbol),
                            it.is_at_final_element(Level::Block, Level::TextLine),
                        ]
                        .into(),
                    );
                    let bbv = |b: Option<BBox>| -> Value {
                        b.map(|b| Value::from(vec![b.left, b.top, b.right, b.bottom]))
                            .unwrap_or(Value::Null)
                    };
                    got.insert(
                        "bbox".into(),
                        lv.iter()
                            .map(|&l| bbv(it.bounding_box(l)))
                            .collect::<Vec<_>>()
                            .into(),
                    );
                    if !it.empty(Level::Word) {
                        got.insert(
                            "text".into(),
                            lv.iter()
                                .map(|&l| it.utf8_text(l).unwrap_or_default())
                                .collect::<Vec<_>>()
                                .into(),
                        );
                        got.insert(
                            "conf".into(),
                            lv.iter()
                                .map(|&l| {
                                    serde_json::from_str::<Value>(&format!("{}", it.confidence(l)))
                                        .unwrap()
                                })
                                .collect::<Vec<_>>()
                                .into(),
                        );
                        got.insert("ltr".into(), it.paragraph_is_ltr().into());
                        got.insert("blanks".into(), it.blanks_before_word().into());
                        got.insert("wdir".into(), (it.word_direction() as i32).into());
                        let bl = |b: Option<[i32; 4]>| {
                            b.map(|b| Value::from(b.to_vec())).unwrap_or(Value::Null)
                        };
                        got.insert(
                            "base".into(),
                            vec![
                                bl(it.baseline(Level::TextLine)),
                                bl(it.baseline(Level::Word)),
                            ]
                            .into(),
                        );
                    }
                    // compare the confidences as f32
                    let mut want = t.as_object().unwrap().clone();
                    if let Some(cv) = want.get_mut("conf") {
                        *cv = arr(cv)
                            .iter()
                            .map(|x| serde_json::from_str::<Value>(&format!("{}", f(x))).unwrap())
                            .collect::<Vec<_>>()
                            .into();
                    }
                    if Value::Object(got.clone()) != Value::Object(want.clone()) {
                        fails.push(format!(
                            "{} s{k} step {step}:\n ours: {}\n tess.: {}",
                            c.name,
                            Value::Object(got),
                            Value::Object(want)
                        ));
                        ok = false;
                        break;
                    }
                    step += 1;
                    if !it.next(Level::Symbol) {
                        break;
                    }
                }
            }
            if ok && step != trace.len() {
                fails.push(format!(
                    "{} s{k}: trace size {step} != {}",
                    c.name,
                    trace.len()
                ));
            }
            // word texts via Next(RIL_WORD)
            let tw = arr(&c.json[k]["trace_word"]);
            let mut it = ResultIter::new(page);
            let mut got = Vec::new();
            if !it.empty(Level::Block) {
                loop {
                    got.push(if it.empty(Level::Word) {
                        Value::Null
                    } else {
                        Value::from(it.utf8_text(Level::Word).unwrap())
                    });
                    if !it.next(Level::Word) {
                        break;
                    }
                }
            }
            if &got != tw {
                fails.push(format!(
                    "{} s{k}: word trace differs\n ours: {:?}\n tess.: {:?}",
                    c.name, got, tw
                ));
            }
            // GetUTF8Text
            let want = s(&c.json[k]["utf8"]);
            let got = utf8_text(page, &c.opts);
            if got != want {
                fails.push(format!(
                    "{} s{k}: GetUTF8Text differs\n ours: {got:?}\n tess.: {want:?}",
                    c.name
                ));
            }
        }
    }
    let n = fails.len();
    fails.truncate(6);
    assert!(n == 0, "{n} errors:\n{}", fails.join("\n"));
}

/// Splits the PDF into objects: (number, dictionary text, stream bytes).
fn pdf_objects(b: &[u8]) -> (Vec<u8>, Vec<(usize, String, Vec<u8>)>) {
    let find = |from: usize, pat: &[u8]| {
        b[from..]
            .windows(pat.len())
            .position(|w| w == pat)
            .map(|p| p + from)
    };
    let first = find(0, b"1 0 obj\n").unwrap();
    let header = b[..first].to_vec();
    let mut objs = Vec::new();
    let mut p = first;
    loop {
        // "N 0 obj\n"
        let Some(e) = find(p, b" 0 obj\n") else { break };
        let num: usize = match std::str::from_utf8(&b[p..e])
            .ok()
            .and_then(|s| s.trim().parse().ok())
        {
            Some(n) => n,
            None => break,
        };
        let body = e + 7;
        let endobj = find(body, b"endobj\n").unwrap();
        let st = find(body, b"stream\n").filter(|&s| s < endobj);
        match st {
            Some(s) => {
                let dict = String::from_utf8_lossy(&b[body..s]).to_string();
                let len: usize = dict
                    .split("/Length ")
                    .nth(1)
                    .unwrap()
                    .split(|c: char| !c.is_ascii_digit())
                    .next()
                    .unwrap()
                    .parse()
                    .unwrap();
                let data = b[s + 7..s + 7 + len].to_vec();
                let after = s + 7 + len;
                assert_eq!(&b[after..after + 17], b"endstream\nendobj\n");
                objs.push((num, dict, data));
                p = after + 17;
            }
            None => {
                objs.push((
                    num,
                    String::from_utf8_lossy(&b[body..endobj]).to_string(),
                    vec![],
                ));
                p = endobj + 7;
            }
        }
        if b[p..].starts_with(b"xref") {
            break;
        }
    }
    (header, objs)
}

/// Decompresses and compares the streams; /Length and the date are masked.
fn pdf_equivalent(got: &[u8], want: &[u8]) -> Result<(), String> {
    let (hg, og) = pdf_objects(got);
    let (hw, ow) = pdf_objects(want);
    if hg != hw {
        return Err("header differs".into());
    }
    if og.len() != ow.len() {
        return Err(format!("object count {} != {}", og.len(), ow.len()));
    }
    let mask = |d: &str| {
        let mut s = String::new();
        for (k, part) in d.split("/Length ").enumerate() {
            if k > 0 {
                s.push_str("/Length #");
                s.push_str(part.trim_start_matches(|c: char| c.is_ascii_digit()));
            } else {
                s.push_str(part);
            }
        }
        match s.find("/CreationDate (D:") {
            Some(i) => {
                let j = s[i..].find(')').unwrap() + i;
                format!("{}{}", &s[..i], &s[j..])
            }
            None => s,
        }
    };
    for ((ng, dg, sg), (nw, dw, sw)) in og.iter().zip(&ow) {
        if ng != nw || mask(dg) != mask(dw) {
            return Err(format!(
                "object {ng}/{nw} dictionary differs:\n{dg}\n---\n{dw}"
            ));
        }
        let flate = dw.contains("/FlateDecode") && !dw.contains("/Predictor 14");
        let (a, b) = if flate {
            (
                miniz_oxide::inflate::decompress_to_vec_zlib(sg)
                    .map_err(|e| format!("{ng}: {e:?}"))?,
                miniz_oxide::inflate::decompress_to_vec_zlib(sw)
                    .map_err(|e| format!("{nw}: {e:?}"))?,
            )
        } else {
            (sg.clone(), sw.clone())
        };
        if a != b {
            let p = a
                .iter()
                .zip(&b)
                .position(|(x, y)| x != y)
                .unwrap_or(a.len().min(b.len()));
            let ctx = |v: &[u8]| {
                String::from_utf8_lossy(&v[p.saturating_sub(100)..(p + 100).min(v.len())])
                    .to_string()
            };
            return Err(format!(
                "object {ng} stream differs (size {} / {}, byte {p}):\n{}\n---\n{}",
                a.len(),
                b.len(),
                ctx(&a),
                ctx(&b)
            ));
        }
    }
    Ok(())
}

#[test]
fn pdf_matches_tesseract() {
    let cs = cases();
    let mut fails = Vec::new();
    let mut n = 0;
    for c in &cs {
        let pdfpath = c.dir.join(format!("{}.pdf", c.name));
        let Ok(want) = std::fs::read(&pdfpath) else {
            continue;
        };
        let input = c.json[0]["input"].as_str().unwrap();
        let file = std::fs::read(input).unwrap();
        let imgs = crate::io::decode(&file).unwrap();
        let pimgs: Vec<pdf::PdfImage> = imgs
            .iter()
            .map(|im| pdf::PdfImage::new(im, Some(file.clone())))
            .collect();
        let mut o = c.opts.clone();
        let wd = String::from_utf8_lossy(&want).to_string();
        let date = wd
            .split("/CreationDate (D:")
            .nth(1)
            .and_then(|x| x.split(')').next())
            .unwrap_or("")
            .to_string();
        o.timestamp = Some(Timestamp {
            page_xml: String::new(),
            pdf: date,
        });
        let mut r = pdf::PdfRenderer::new(
            Vec::new(),
            o,
            Some(Path::new("/opt/homebrew/share/tessdata")),
        );
        let title = c.json[0]["vars"]["document_title"]
            .as_str()
            .unwrap_or("")
            .to_string();
        r.begin_document(&title).unwrap();
        let mut ok = true;
        for (k, p) in c.pages.iter().enumerate() {
            if r.add_page(&PageInput {
                page: p,
                input_name: Some(input),
                image: pimgs.get(k),
            })
            .is_err()
            {
                ok = false;
            }
        }
        r.end_document().unwrap();
        if !ok {
            fails.push(format!("{}: could not add page", c.name));
            continue;
        }
        let got = r.into_inner();
        if let Ok(d) = std::env::var("TESSEROXIDE_RENDER_DUMP") {
            std::fs::write(Path::new(&d).join(format!("{}.pdf", c.name)), &got).unwrap();
        }
        n += 1;
        if let Err(e) = pdf_equivalent(&got, &want) {
            fails.push(format!("{}: {e}", c.name));
        } else if let Some(d) = diff(&c.name, &got, &want) {
            fails.push(format!(
                "{}: decompressed streams identical but bytes differ: {}",
                c.name,
                &d[..d.len().min(300)]
            ));
        }
    }
    assert!(
        fails.is_empty(),
        "{} / {n} PDFs differ:\n{}",
        fails.len(),
        fails.join("\n")
    );
    eprintln!("pdf: {n} cases byte-identical");
}

/// `libstdcxx_hash` against GNU libstdc++ `std::hash<std::string>` (Ubuntu 24.04, GCC 13.3, aarch64):
/// the `hash` lines of `docker/cxxsort_vectors.cpp` (lengths 0..=64 and up to 65536, random bytes
/// 0..255 and lowercase text), summarized with FNV-1a.
#[test]
fn libstdcxx_hash_matches_real_output() {
    let mut st = 0x4a5bu64;
    let mut next = || {
        st = st.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = st;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    };
    let lens: Vec<usize> = (0..=64)
        .chain([100, 255, 256, 257, 1000, 4096, 65536])
        .collect();
    let mut sum = 0xcbf2_9ce4_8422_2325u64;
    for pass in 0..2 {
        for &l in &lens {
            let s: Vec<u8> = (0..l)
                .map(|i| {
                    if pass == 0 {
                        next() as u8
                    } else {
                        b'a' + ((i * 7 + l) % 26) as u8
                    }
                })
                .collect();
            let line = format!("hash {pass} {l}: {}\n", super::pagexml::libstdcxx_hash(&s));
            for b in line.bytes() {
                sum = (sum ^ b as u64).wrapping_mul(0x100_0000_01b3);
            }
        }
    }
    assert_eq!(sum, 0x050b_5e8b_6d91_f130, "{sum:016x}");
}
