//! imgdump load <png> <out>              : the image as Tesseract sees it (8 bpp gray or 32 bpp RGB)
//! imgdump prescale <png> <out> <h> [inv] : PreScale(h) (+pixInvert) + pixConvertTo8 output
//! Output format is identical to the Leptonica oracle tool ("<depth> <w> <h>\n" + raw bytes); for comparison.
use tesseroxide::Pix;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a: Vec<String> = std::env::args().collect();
    let img = Pix::open(&a[2])?;
    let (depth, w, h, data) = match (a[1].as_str(), &img) {
        ("load", Pix::Gray(g)) => (8, g.w, g.h, g.data.clone()),
        ("load", Pix::Rgb(c)) => (32, c.w, c.h, c.data.clone()),
        ("prescale", _) => {
            let th: usize = a[4].parse()?;
            let (mut s, _) = tesseroxide::netinput::pre_scale(&img, th);
            if a.len() > 5 {
                s = s.invert();
            }
            let g = s.to_gray();
            (8, g.w, g.h, g.data)
        }
        _ => return Err("mod: load | prescale".into()),
    };
    let mut out = format!("{depth} {w} {h}\n").into_bytes();
    out.extend_from_slice(&data);
    std::fs::write(&a[3], out)?;
    Ok(())
}
